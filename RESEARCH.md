# RESEARCH.md — mdc Feature Planning

Analysis of the current implementation and potential enhancements.

---

## Current Limitations

_Last reviewed 2026-12-17._

| Area | Issue |
|---|---|
| File type | Uses the extension string or "Directory"; ignores symlinks, sockets, FIFOs, block/char devices. |
| Symlinks | Metadata follows symlinks (a link shows its target's size/times). With `-r`, symlinked directories are listed but not entered, so a link cycle can't loop. |
| Order | Entries arrive in filesystem order (effectively random on most OSes). |
| Argument errors | Unknown options and a missing/invalid `--depth` value are silently ignored. |
| Filtering | No way to narrow output by type, extension, size range, etc. |
| Permissions | Not shown at all. |
| Hidden files | Dotfiles are shown with no opt-in/opt-out. |
| Output format | Plain `println!` blocks — no alignment, color, or machine-readable output. |

---

## Proposed Features

**Status:** 1–4 are implemented (stdlib only). `-h` / `--help` exists via manual
parsing (see 14). The rest are open.

| # | Feature | Status |
|---|---|---|
| 1 | Human-readable timestamps | Done: local time `YYYY-MM-DD HH:MM:SS +HH:MM` by default (C `localtime_r` via FFI, no deps; 64-bit macOS/Linux), `-u` / `--utc` for `... UTC`; created, modified, accessed. Relative times ("3 hours ago") not done. |
| 2 | Human-readable sizes | Done: B/KB/MB/GB/TB; `-b` / `--bytes` for exact counts |
| 3 | Single-file mode | Done |
| 4 | Recursive mode | Done: `-r` / `--recursive`, `--depth N` |
| 5–13 | Type classification … summary line | Open |
| 14 | CLI parsing | Partial: manual parsing with `-h` / `--help`; no library |

### 1. Human-Readable Timestamps

**What:** Format `modified()` and `created()` as e.g. `2025-01-10 14:32:05` or relative times like `3 hours ago`.

**Why:** The current `{:?}` debug output is unreadable for users.

**How:**
- Convert `SystemTime` → `Duration` since `UNIX_EPOCH` using `duration_since`.
- Format with `chrono` crate (`chrono::DateTime<Local>`) for local-time display, or keep stdlib-only by computing the components manually.
- Relative time ("2 days ago") requires comparing against `SystemTime::now()`.

**Notes:**
- `created()` is not available on all platforms (returns `Err` on some Linux filesystems); handle gracefully.
- `accessed()` (last-read time) is also available and free to add.

---

### 2. Human-Readable File Sizes

**What:** Display `1.2 MB` instead of `1258291 bytes`.

**Why:** Byte counts beyond a few KB are hard to interpret at a glance.

**How:**
- Simple integer arithmetic: divide by 1024 repeatedly, pick the largest unit where value ≥ 1.
- Units to support: B, KB, MB, GB, TB.
- Can be done with zero external dependencies.

---

### 3. Single-File Mode

**What:** When the argument is a file (not a directory), print that one file's metadata directly instead of erroring.

**Why:** The tool name is "Metadata Checker" — it should work on individual files.

**How:**
- After getting the path, call `path.is_dir()` / `path.is_file()` to branch between directory-scan and single-file display.

---

### 4. Recursive Mode (`-r` / `--recursive`)

**What:** Optionally descend into subdirectories.

**Why:** Useful for auditing nested project structures.

**How:**
- Add a flag (see CLI section below).
- Recurse by pushing discovered directories back onto a work queue (breadth-first) or via a recursive call (depth-first).
- Add an optional `--depth N` limit to prevent runaway traversal.

---

### 5. Better File Type Classification

**What:** Show the semantic type of an entry beyond its extension.

**Why:** Extensions are a convention, not a guarantee. Symlinks, sockets, and FIFOs need distinct labels.

**How (platform-specific via `std::os::unix::fs::FileTypeExt`):**

| Kind | Label |
|---|---|
| Regular file | extension or "file" |
| Directory | `dir` |
| Symbolic link | `symlink → <target>` |
| Named pipe | `fifo` |
| Unix socket | `socket` |
| Block device | `block device` |
| Char device | `char device` |

Use `fs::symlink_metadata()` instead of `fs::metadata()` to avoid following symlinks when detecting them.

---

### 6. Permissions Display

**What:** Show Unix permission bits (e.g. `rwxr-xr-x`) and/or a read-only flag on Windows.

**Why:** Critical metadata for system administration and debugging.

**How:**
- `std::os::unix::fs::PermissionsExt::mode()` gives the raw mode bits.
- Format the 9 bits (owner/group/other × r/w/x) into the traditional string.
- On Windows, `Permissions::readonly()` is the only portable flag.

---

### 7. Sorting Options

**What:** Sort directory entries by name, size, or modification time; with ascending/descending control.

**Why:** Filesystem order is arbitrary; sorted output is much easier to scan.

**How:**
- Collect entries into a `Vec` before printing.
- Sort with `.sort_by_key()` using the chosen field.
- A `--sort <field>` flag and `--reverse` flag (see CLI section).

---

### 8. Filtering

**What:** Narrow output to specific entry types or patterns.

**Options to consider:**
- `--files-only` / `--dirs-only`
- `--ext <ext>` (e.g. `--ext rs`)
- `--min-size` / `--max-size`
- `--newer-than` / `--older-than` (date comparison)

---

### 9. Hidden File Handling

**What:** By default hide dotfiles (`.git`, `.DS_Store`, etc.); add `--all` / `-a` to show them.

**Why:** Mirrors the behavior of `ls`, which users already understand.

**How:** Check whether the filename starts with `.` before printing.

---

### 10. Columnar / Aligned Output

**What:** Print results in aligned columns rather than multi-line blocks per file.

**Why:** A single line per entry (like `ls -l`) is far easier to scan in a terminal.

**Example:**
```
NAME              TYPE   SIZE      MODIFIED
main.rs           rs     1.2 KB    2025-01-10 14:32
Cargo.toml        toml   312 B     2025-01-09 09:11
target/           dir    —         2025-01-10 15:00
```

**How:** Collect all rows first, compute column widths, then print with padding.

---

### 11. Color Output

**What:** Colorize output by entry type (directories in blue, executables in green, etc.).

**Why:** Dramatically improves scannability; matches user expectations from `ls` and `eza`.

**How:** The `colored` crate (lightweight) or ANSI escape codes directly. Add a `--no-color` flag or respect the `NO_COLOR` environment variable.

---

### 12. JSON / CSV Output Mode

**What:** `--output json` or `--output csv` to emit machine-readable results.

**Why:** Enables piping into other tools (`jq`, spreadsheets, scripts).

---

### 13. Summary Line

**What:** Print a total at the end: file count, directory count, total size.

**Example:** `4 files, 2 directories — 18.3 KB total`

---

### 14. Proper CLI Argument Parsing

**What:** Replace the current manual `args().collect()` with a proper CLI library.

**Why:** Enables flags, subcommands, `--help`, and `--version` with minimal code.

**Options:**
- `clap` (most popular, derive-macro API is ergonomic) — adds ~300 KB to binary.
- `argh` (Google, lightweight, derive-based).
- `lexopt` (zero-dependency, no derive, very small).

---

## Performance (measured 2026-12-17)

Benchmarked with `hyperfine -N` on a 16-core Mac, release build, inside a nono
sandbox (absolute numbers may differ outside it).

- **Measure the binary, not `cargo run`.** `cargo run` adds ~54 ms of overhead on every
  run; the program itself starts in ~1.2 ms (empty directory).
- **The program waits on the file system; it barely uses the CPU.** ~0.3 ms CPU out of ~10 ms wall time for a
  1,300-entry recursive scan. CPU-side tweaks (avoiding `String` allocations, LTO,
  faster date math) can save at most a few percent.
- **What worked**, cumulative, `mdc -r` on this repo (1,312 entries):
  | Change | Time |
  |---|---|
  | Original (unbuffered `println!`, two stats per entry) | 19.7 ms |
  | One `BufWriter` for stdout + one stat per entry | 9.5 ms |
  | Parallel stat across up to 8 threads, output order preserved | 6.7 ms |

  On a 9,005-entry tree the parallel step alone took 27.9 → 14.8 ms.
- **Thread count:** 4–8 threads were fastest on every tree; 12, 16 and 32 were
  slower. `MAX_THREADS = 8`.
- **Not worth it on macOS:** `DirEntry::metadata()` instead of `fs::metadata()`. On
  macOS std still does a path-based `lstat`, so nothing is saved.
- **Local time:** macOS `localtime_r` costs ~90 ns per call and effectively runs one
  call at a time across threads, so calling it per timestamp made local output 15–52%
  slower than `-u`, even on worker threads. A per-thread, per-hour cache of the UTC
  offset (local = UTC + offset; `localtime_r` only for unseen hours, and per timestamp
  in hours where the offset changes) brought that to ~4–5%. Worst case (timestamps in
  thousands of distinct hours) is ~14% slower than calling `localtime_r` per timestamp.
- **Bigger win, rejected for now:** macOS `getattrlistbulk` returns metadata for many
  entries per syscall. Needs `unsafe` FFI (breaks the stdlib-only rule), a
  non-macOS fallback, and an extra `stat` per symlink to keep current output.

---

## Dependency Considerations

| Feature | Crate | Alternative (stdlib only) |
|---|---|---|
| Human timestamps | `chrono` | Manual UNIX epoch math |
| Color output | `colored` or `owo-colors` | Raw ANSI escape strings |
| CLI parsing | `clap` / `argh` / `lexopt` | Manual `args()` parsing |
| JSON output | `serde` + `serde_json` | Manual string formatting |

Everything except JSON output can be done with zero external dependencies if binary size or build simplicity is a priority.

---

## Suggested Implementation Order

1. ~~Human-readable sizes~~ (done)
2. ~~Human-readable timestamps~~ (done)
3. ~~Single-file mode~~ (done)
4. Columnar output + summary line (big UX improvement, no deps)
5. Hidden file filter (`--all` flag)
6. Sorting (`--sort`). Note: the parallel scanner already collects entries in
   batches, but sorting needs a whole directory at a time, not a 4,096-entry batch.
7. CLI library + remaining flags (`--help` already done manually)
8. Color output
9. Permissions
10. ~~Recursive mode~~ (done, with `--depth`)
11. JSON/CSV output
