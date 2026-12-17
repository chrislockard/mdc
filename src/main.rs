use std::fs::{self, Metadata};
use std::io::{self, BufWriter, Write};
use std::path::{Path, PathBuf};
use std::thread;
use std::time::{SystemTime, UNIX_EPOCH};

/// Entries are queued in output order and looked up/printed once this many are pending,
/// so output still streams and memory stays bounded on huge trees.
const BATCH_SIZE: usize = 4096;
/// Below this many pending entries, thread startup costs more than it saves.
const MIN_PARALLEL: usize = 64;
/// Benchmarked on a 16-core Mac (2026-12-17): 4–8 threads were fastest; more threads
/// were slower, presumably from contention in the file system.
const MAX_THREADS: usize = 8;

const HELP: &str = concat!(
    "mdc ",
    env!("CARGO_PKG_VERSION"),
    " - Metadata Checker

Prints the type, size and created/modified/accessed times of a file, or of
every entry in a directory.

Usage: mdc [OPTIONS] [PATH]

Arguments:
  [PATH]  File or directory to inspect [default: .]

Options:
  -r, --recursive  Also scan subdirectories. Symlinked directories are listed
                   but not entered.
      --depth <N>  With -r, scan at most N levels (1 = PATH's own entries only)
  -b, --bytes      Show sizes as exact byte counts instead of KB/MB/GB
  -h, --help       Show this help and exit

Examples:
  mdc                      Inspect the current directory
  mdc Cargo.toml           Inspect a single file
  mdc -r --depth 2 src     Scan src and one level of subdirectories
  mdc -r -b ~/Projects     Scan everything below ~/Projects, sizes in bytes
"
);

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();

    if args.iter().any(|a| a == "--help" || a == "-h") {
        print!("{HELP}");
        return;
    }

    let raw_bytes = args.iter().any(|a| a == "--bytes" || a == "-b");
    let recursive = args.iter().any(|a| a == "--recursive" || a == "-r");

    let max_depth: Option<usize> = args
        .iter()
        .position(|a| a == "--depth")
        .and_then(|i| args.get(i + 1))
        .and_then(|v| v.parse().ok());

    let dir_path = args
        .iter()
        .enumerate()
        .find(|(i, a)| {
            !a.starts_with('-') && args.get(i.wrapping_sub(1)).map(String::as_str) != Some("--depth")
        })
        .map(|(_, a)| a.as_str())
        .unwrap_or(".");

    let path = Path::new(dir_path);

    let metadata = match fs::metadata(path) {
        Ok(m) if m.is_file() || m.is_dir() => m,
        _ => {
            eprintln!("Error: '{}' is not a file or directory", dir_path);
            std::process::exit(1);
        }
    };

    // One buffered, locked handle for all output: avoids a lock and a write syscall per line.
    let mut out = BufWriter::new(io::stdout().lock());

    let threads = thread::available_parallelism()
        .map_or(1, |n| n.get())
        .min(MAX_THREADS);

    let result = if metadata.is_dir() {
        writeln!(out, "Scanning directory: {}", dir_path).and_then(|_| {
            let mut scanner = Scanner {
                out: &mut out,
                raw_bytes,
                recursive,
                max_depth,
                threads,
                pending: Vec::new(),
            };
            scanner.scan(path, 0)?;
            scanner.flush_pending()
        })
    } else {
        print_file_info(&mut out, path, &metadata, raw_bytes)
    }
    .and_then(|_| out.flush());

    if let Err(e) = result {
        // A closed pipe (e.g. `mdc -r | head`) is a normal way for output to end.
        if e.kind() != io::ErrorKind::BrokenPipe {
            eprintln!("Error writing output: {}", e);
            std::process::exit(1);
        }
    }
}

/// One line of output-to-be, queued in the order it must be printed.
enum Item {
    Entry(PathBuf),
    DirError(PathBuf, io::Error),
}

/// Walks the tree in output order without calling stat, then looks up metadata for each
/// batch of entries across several threads and prints the batch in its original order.
/// The process spends most of its time waiting on the file system, so overlapping those
/// waits is where the remaining speed is.
struct Scanner<'a, W: Write> {
    out: &'a mut W,
    raw_bytes: bool,
    recursive: bool,
    max_depth: Option<usize>,
    threads: usize,
    pending: Vec<Item>,
}

impl<W: Write> Scanner<'_, W> {
    fn scan(&mut self, dir: &Path, depth: usize) -> io::Result<()> {
        let entries = match fs::read_dir(dir) {
            Ok(entries) => entries,
            Err(e) => return self.push(Item::DirError(dir.to_path_buf(), e)),
        };

        for entry in entries.flatten() {
            let path = entry.path();
            // file_type() comes from the directory listing (no extra syscall on macOS/Linux)
            // and does not follow symlinks, so a link to an ancestor can't cause an endless loop.
            let is_dir = entry.file_type().map(|t| t.is_dir()).unwrap_or(false);
            let at_limit = self.max_depth.is_some_and(|d| depth + 1 >= d);
            if self.recursive && is_dir && !at_limit {
                self.push(Item::Entry(path.clone()))?;
                self.scan(&path, depth + 1)?;
            } else {
                self.push(Item::Entry(path))?;
            }
        }
        Ok(())
    }

    fn push(&mut self, item: Item) -> io::Result<()> {
        self.pending.push(item);
        if self.pending.len() >= BATCH_SIZE {
            self.flush_pending()?;
        }
        Ok(())
    }

    /// Looks up metadata for every pending entry, then prints them in queue order.
    fn flush_pending(&mut self) -> io::Result<()> {
        let metadata = stat_all(&self.pending, self.threads);
        for (item, meta) in self.pending.iter().zip(metadata) {
            match item {
                Item::Entry(path) => {
                    // Entries whose metadata can't be read are skipped, as before.
                    if let Some(meta) = meta {
                        print_file_info(self.out, path, &meta, self.raw_bytes)?;
                    }
                }
                Item::DirError(dir, e) => {
                    // Flush first so the error appears after the output that preceded it.
                    self.out.flush()?;
                    eprintln!("Error reading directory {}: {}", dir.display(), e);
                }
            }
        }
        self.pending.clear();
        Ok(())
    }
}

/// Looks up metadata for each entry, splitting the work into contiguous chunks across
/// threads. Results line up index-for-index with `items`.
fn stat_all(items: &[Item], threads: usize) -> Vec<Option<Metadata>> {
    // The only stat call per entry. Follows symlinks, so a link reports its target.
    let stat = |item: &Item| match item {
        Item::Entry(path) => fs::metadata(path).ok(),
        Item::DirError(..) => None,
    };

    if threads <= 1 || items.len() < MIN_PARALLEL {
        return items.iter().map(stat).collect();
    }

    let mut results = vec![None; items.len()];
    let chunk = items.len().div_ceil(threads);
    thread::scope(|s| {
        for (inputs, outputs) in items.chunks(chunk).zip(results.chunks_mut(chunk)) {
            s.spawn(move || {
                for (item, slot) in inputs.iter().zip(outputs) {
                    *slot = stat(item);
                }
            });
        }
    });
    results
}

fn print_file_info(
    out: &mut impl Write,
    path: &Path,
    metadata: &Metadata,
    raw_bytes: bool,
) -> io::Result<()> {
    let filename = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("unknown");

    let file_type = if metadata.is_dir() {
        "Directory"
    } else {
        path.extension()
            .and_then(|ext| ext.to_str())
            .unwrap_or("unknown")
    };

    writeln!(out, "\nFile: {}", filename)?;
    writeln!(out, "Type: {}", file_type)?;
    writeln!(out, "Size: {}", format_size(metadata.len(), raw_bytes))?;

    // Print timestamps if available
    if let Ok(created) = metadata.created() {
        writeln!(out, "Created:  {}", format_time(created))?;
    }
    if let Ok(modified) = metadata.modified() {
        writeln!(out, "Modified: {}", format_time(modified))?;
    }
    if let Ok(accessed) = metadata.accessed() {
        writeln!(out, "Accessed: {}", format_time(accessed))?;
    }
    Ok(())
}

/// Formats a byte count as a human-readable size (e.g. `1.2 MB`) or raw bytes when `raw` is true.
fn format_size(bytes: u64, raw: bool) -> String {
    if raw {
        return format!("{} bytes", bytes);
    }
    const UNITS: &[&str] = &["B", "KB", "MB", "GB", "TB"];
    let mut value = bytes as f64;
    let mut unit = UNITS[0];
    for &u in &UNITS[1..] {
        if value < 1024.0 {
            break;
        }
        value /= 1024.0;
        unit = u;
    }
    if unit == "B" {
        format!("{} B", bytes)
    } else {
        format!("{:.1} {}", value, unit)
    }
}

/// Formats a `SystemTime` as `YYYY-MM-DD HH:MM:SS UTC` using only the standard library.
fn format_time(time: SystemTime) -> String {
    let secs = match time.duration_since(UNIX_EPOCH) {
        Ok(d) => d.as_secs(),
        Err(_) => return "unavailable".to_string(),
    };

    // Days since 1970-01-01, accounting for leap years
    let mut days = secs / 86400;
    let time_of_day = secs % 86400;
    let hour = time_of_day / 3600;
    let minute = (time_of_day % 3600) / 60;
    let second = time_of_day % 60;

    let mut year = 1970u64;
    loop {
        let days_in_year = if is_leap(year) { 366 } else { 365 };
        if days < days_in_year {
            break;
        }
        days -= days_in_year;
        year += 1;
    }

    let months = if is_leap(year) {
        [31, 29, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31]
    } else {
        [31, 28, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31]
    };
    let mut month = 1u64;
    for &days_in_month in &months {
        if days < days_in_month {
            break;
        }
        days -= days_in_month;
        month += 1;
    }
    let day = days + 1;

    format!("{year}-{month:02}-{day:02} {hour:02}:{minute:02}:{second:02} UTC")
}

fn is_leap(year: u64) -> bool {
    (year % 4 == 0 && year % 100 != 0) || year % 400 == 0
}
