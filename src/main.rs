use std::fs;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();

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

    if path.is_file() {
        print_file_info(path, raw_bytes);
    } else if path.is_dir() {
        println!("Scanning directory: {}", dir_path);
        scan_dir(path, raw_bytes, recursive, max_depth, 0);
    } else {
        eprintln!("Error: '{}' is not a file or directory", dir_path);
        std::process::exit(1);
    }
}

fn scan_dir(dir: &Path, raw_bytes: bool, recursive: bool, max_depth: Option<usize>, depth: usize) {
    match fs::read_dir(dir) {
        Ok(entries) => {
            for entry in entries {
                if let Ok(entry) = entry {
                    let path = entry.path();
                    print_file_info(&path, raw_bytes);
                    if recursive && path.is_dir() {
                        let at_limit = max_depth.map(|d| depth + 1 >= d).unwrap_or(false);
                        if !at_limit {
                            scan_dir(&path, raw_bytes, recursive, max_depth, depth + 1);
                        }
                    }
                }
            }
        }
        Err(e) => eprintln!("Error reading directory {}: {}", dir.display(), e),
    }
}

fn print_file_info(path: &Path, raw_bytes: bool) {
    if let Ok(metadata) = fs::metadata(path) {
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

        println!("\nFile: {}", filename);
        println!("Type: {}", file_type);
        println!("Size: {}", format_size(metadata.len(), raw_bytes));

        // Print timestamps if available
        if let Ok(created) = metadata.created() {
            println!("Created:  {}", format_time(created));
        }
        if let Ok(modified) = metadata.modified() {
            println!("Modified: {}", format_time(modified));
        }
        if let Ok(accessed) = metadata.accessed() {
            println!("Accessed: {}", format_time(accessed));
        }
    }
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
