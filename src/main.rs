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
every entry in a directory. Times are shown in local time (honouring TZ)
unless --utc is given.

Usage: mdc [OPTIONS] [PATH]

Arguments:
  [PATH]  File or directory to inspect [default: .]

Options:
  -r, --recursive  Also scan subdirectories. Symlinked directories are listed
                   but not entered.
      --depth <N>  With -r, scan at most N levels (1 = PATH's own entries only)
  -b, --bytes      Show sizes as exact byte counts instead of KB/MB/GB
  -u, --utc        Show times in UTC instead of local time
  -h, --help      Show this help and exit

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
    let utc = args.iter().any(|a| a == "--utc" || a == "-u");

    if !utc {
        // Load the time zone once, before any threads start.
        local::init();
    }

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
                utc,
                recursive,
                max_depth,
                threads,
                pending: Vec::new(),
            };
            scanner.scan(path, 0)?;
            scanner.flush_pending()
        })
    } else {
        print_file_info(&mut out, path, &metadata, raw_bytes, utc)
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

/// Walks the tree in output order without calling stat, then looks up metadata for and
/// formats each batch of entries across several threads, and prints the batch in its
/// original order.
/// The process spends most of its time waiting on the file system, so overlapping those
/// waits is where the remaining speed is.
struct Scanner<'a, W: Write> {
    out: &'a mut W,
    raw_bytes: bool,
    utc: bool,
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
        let rendered = render_all(&self.pending, self.threads, self.raw_bytes, self.utc);
        for (item, text) in self.pending.iter().zip(rendered) {
            match item {
                Item::Entry(_) => {
                    // Entries whose metadata can't be read are skipped, as before.
                    if let Some(text) = text {
                        self.out.write_all(&text)?;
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

/// Looks up metadata for each entry and formats its output block, splitting the work
/// into contiguous chunks across threads. Both the stat call (file system wait) and the
/// formatting (mostly local-time conversion) run on the workers; the caller only writes
/// the results out in order. Results line up index-for-index with `items`; `None` means
/// there is nothing to print for that item.
fn render_all(
    items: &[Item],
    threads: usize,
    raw_bytes: bool,
    utc: bool,
) -> Vec<Option<Vec<u8>>> {
    let render = move |item: &Item| -> Option<Vec<u8>> {
        match item {
            Item::Entry(path) => {
                // The only stat call per entry. Follows symlinks, so a link reports its target.
                let metadata = fs::metadata(path).ok()?;
                let mut text = Vec::with_capacity(256);
                // Writing to a Vec can't fail.
                print_file_info(&mut text, path, &metadata, raw_bytes, utc).ok()?;
                Some(text)
            }
            Item::DirError(..) => None,
        }
    };

    if threads <= 1 || items.len() < MIN_PARALLEL {
        return items.iter().map(render).collect();
    }

    let mut results = vec![None; items.len()];
    let chunk = items.len().div_ceil(threads);
    thread::scope(|s| {
        for (inputs, outputs) in items.chunks(chunk).zip(results.chunks_mut(chunk)) {
            s.spawn(move || {
                for (item, slot) in inputs.iter().zip(outputs) {
                    *slot = render(item);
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
    utc: bool,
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
        writeln!(out, "Created:  {}", format_time(created, utc))?;
    }
    if let Ok(modified) = metadata.modified() {
        writeln!(out, "Modified: {}", format_time(modified, utc))?;
    }
    if let Ok(accessed) = metadata.accessed() {
        writeln!(out, "Accessed: {}", format_time(accessed, utc))?;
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

/// Formats a `SystemTime` as local time (`YYYY-MM-DD HH:MM:SS +HH:MM`), or as
/// `YYYY-MM-DD HH:MM:SS UTC` when `utc` is true or local time isn't available.
fn format_time(time: SystemTime, utc: bool) -> String {
    let secs = match time.duration_since(UNIX_EPOCH) {
        Ok(d) => d.as_secs(),
        Err(_) => return "unavailable".to_string(),
    };
    if !utc {
        if let Some(local) = local::format(secs) {
            return local;
        }
    }
    format_utc(secs)
}

/// Formats seconds since the Unix epoch as `YYYY-MM-DD HH:MM:SS UTC`.
fn format_utc(secs: u64) -> String {
    let [year, month, day, hour, minute, second] = civil(secs);
    format!("{year}-{month:02}-{day:02} {hour:02}:{minute:02}:{second:02} UTC")
}

/// Splits seconds since the Unix epoch into `[year, month, day, hour, minute, second]`
/// using only the standard library.
fn civil(secs: u64) -> [u64; 6] {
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

    [year, month, day, hour, minute, second]
}

fn is_leap(year: u64) -> bool {
    (year % 4 == 0 && year % 100 != 0) || year % 400 == 0
}

/// Local time via the C library's `localtime_r`, which reads the system time zone
/// database (and `TZ`) and applies the daylight-saving rules in force at each instant.
/// Limited to 64-bit macOS and Linux, where `struct tm` has the layout below and
/// `time_t` is 64 bits.
#[cfg(all(any(target_os = "macos", target_os = "linux"), target_pointer_width = "64"))]
///
/// `localtime_r` is slow and, on macOS, runs one call at a time across threads. Only the
/// UTC offset is displayed, and local time is just UTC + offset, so each thread caches
/// the offset per hour and asks the C library only when it meets an hour it hasn't seen.
mod local {
    use std::cell::RefCell;
    use std::ffi::{c_char, c_int, c_long};
    use std::mem::MaybeUninit;

    /// Recent hours each thread remembers. A file's three timestamps can fall in three
    /// different hours; fewer slots would evict entries the next timestamp needs.
    const SLOTS: usize = 4;
    /// Marks a remembered hour that can't use the cache (see `hour_offset`).
    const UNCACHEABLE: i32 = i32::MIN;

    thread_local! {
        /// Per thread, in memory only, 32 bytes of slots: (hours since the epoch, UTC
        /// offset in seconds), plus the next slot to overwrite. Each thread has its own,
        /// so there is no locking; it is dropped when the thread exits. `u32::MAX` marks
        /// an empty slot.
        static CACHE: RefCell<([(u32, i32); SLOTS], usize)> =
            const { RefCell::new(([(u32::MAX, 0); SLOTS], 0)) };
    }

    /// C's `struct tm`. Every field must be present to match the C layout,
    /// even the ones never read.
    #[repr(C)]
    #[allow(dead_code)]
    struct Tm {
        tm_sec: c_int,
        tm_min: c_int,
        tm_hour: c_int,
        tm_mday: c_int,
        tm_mon: c_int,
        tm_year: c_int,
        tm_wday: c_int,
        tm_yday: c_int,
        tm_isdst: c_int,
        tm_gmtoff: c_long,
        tm_zone: *const c_char,
    }

    extern "C" {
        fn tzset();
        fn localtime_r(time: *const i64, result: *mut Tm) -> *mut Tm;
    }

    /// Loads the time zone. Call once from `main` before any other thread starts:
    /// `tzset` modifies global C library state. After that, worker threads call
    /// `format` concurrently; `localtime_r` is the thread-safe variant.
    pub fn init() {
        // SAFETY: no arguments; called before other threads exist.
        unsafe { tzset() }
    }

    /// Returns `YYYY-MM-DD HH:MM:SS +HH:MM`, or `None` if the conversion fails.
    pub fn format(secs: u64) -> Option<String> {
        if let Some(offset) = cached_offset(secs) {
            if let Some(local) = secs.checked_add_signed(offset.into()) {
                return Some(with_offset(super::civil(local), offset.into()));
            }
        }
        // Slow path: ask the C library about this exact second.
        let tm = localtime(secs)?;
        Some(with_offset(fields(&tm), tm.tm_gmtoff))
    }

    /// The UTC offset for the hour containing `secs`, or `None` if that hour can't use
    /// the cache.
    fn cached_offset(secs: u64) -> Option<i32> {
        let hour = u32::try_from(secs / 3600).ok().filter(|&h| h != u32::MAX)?;
        let offset = CACHE.with_borrow_mut(|(slots, next)| {
            if let Some(&(_, offset)) = slots.iter().find(|(h, _)| *h == hour) {
                return offset;
            }
            let offset = hour_offset(hour).unwrap_or(UNCACHEABLE);
            slots[*next] = (hour, offset);
            *next = (*next + 1) % SLOTS;
            offset
        });
        (offset != UNCACHEABLE).then_some(offset)
    }

    /// Asks the C library for the offset at the first and last second of `hour` and
    /// returns it if both agree and UTC + offset reproduces the library's own local time.
    /// That check fails in leap-second ("right/") zones, so they never use the cache.
    /// Assumes an offset never changes and changes back within one hour; the tz database
    /// has no such case.
    fn hour_offset(hour: u32) -> Option<i32> {
        let start = u64::from(hour) * 3600;
        let first = localtime(start)?;
        let last = localtime(start + 3599)?;
        let local = start.checked_add_signed(first.tm_gmtoff)?;
        let matches = first.tm_gmtoff == last.tm_gmtoff && super::civil(local) == fields(&first);
        matches.then_some(i32::try_from(first.tm_gmtoff).ok()?)
    }

    fn localtime(secs: u64) -> Option<Tm> {
        let time = i64::try_from(secs).ok()?;
        let mut tm = MaybeUninit::<Tm>::uninit();
        // SAFETY: both pointers are valid for the duration of the call, and
        // localtime_r (the reentrant variant) writes only into `tm`.
        let result = unsafe { localtime_r(&time, tm.as_mut_ptr()) };
        if result.is_null() {
            return None;
        }
        // SAFETY: a non-null result means localtime_r filled in `tm`.
        Some(unsafe { tm.assume_init() })
    }

    /// `[year, month, day, hour, minute, second]`, matching `super::civil`.
    fn fields(tm: &Tm) -> [u64; 6] {
        [tm.tm_year + 1900, tm.tm_mon + 1, tm.tm_mday, tm.tm_hour, tm.tm_min, tm.tm_sec]
            .map(|v| v as u64)
    }

    fn with_offset([year, month, day, hour, minute, second]: [u64; 6], offset: i64) -> String {
        let sign = if offset < 0 { '-' } else { '+' };
        let offset = offset.unsigned_abs();
        format!(
            "{year}-{month:02}-{day:02} {hour:02}:{minute:02}:{second:02} {sign}{:02}:{:02}",
            offset / 3600,
            offset % 3600 / 60,
        )
    }
}

/// Elsewhere, local time isn't supported and every timestamp is shown in UTC.
#[cfg(not(all(any(target_os = "macos", target_os = "linux"), target_pointer_width = "64")))]
mod local {
    pub fn init() {}

    pub fn format(_secs: u64) -> Option<String> {
        None
    }
}
