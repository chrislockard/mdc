# PROGRESS

## 2026-12-17 — runtime improvements

- Found that `time cargo run` (~54–194 ms) is dominated by cargo overhead; the
  release binary runs in ~2 ms non-recursive. Benchmark the binary directly with
  hyperfine (installed via brew), never `cargo run`.
- `src/main.rs`: stdout now goes through one `BufWriter<StdoutLock>`; functions
  return `io::Result<()>`; broken pipe (`| head`) exits 0 instead of panicking.
- `src/main.rs`: one `fs::metadata` call per entry; recursion decided via
  `entry.file_type()`, which does not follow symlinks.
  - Behaviour change: `-r` no longer descends into symlinked directories (they are
    still listed). Previously a symlink to an ancestor recursed until macOS ELOOP.
- Verified: output identical to previous binary (excluding `Accessed:` lines,
  which change between runs) for `-r`, `-r --depth 2 -b`, a single file, and a
  missing path.
- Results (hyperfine, release): `mdc -r` in repo 19.7 → 9.7 ms;
  `mdc -r ~/Workspace/Rust` 22.6 → 11.2 ms; to a pty 26.7 → 14.0 ms.
- Found the process is mostly waiting on the file system (~0.3 ms CPU of ~10 ms
  wall; startup floor 1.2 ms), so CPU-side tweaks (string allocs, LTO) are low value.
- `src/main.rs`: replaced `scan_dir` with `Scanner` + `stat_all`: walk without stat,
  queue `Item`s (entries and directory errors) in output order, batches of 4096
  (`BATCH_SIZE`), parallel `fs::metadata` across `min(cores, 8)` threads
  (`MAX_THREADS`), sequential below 64 entries (`MIN_PARALLEL`), then print in order.
  - Thread sweep (1/2/4/8/12/16/32): 4–8 fastest on all trees; 16+ slower.
  - Verified identical output vs the buffered sequential binary for `-r`,
    `-r --depth 2 -b`, a 9,005-entry tree spanning 3 batches with an unreadable
    dir (error line position unchanged), a looping symlink, a broken symlink, a
    single file and a missing path, at 1, 4 and 16 threads.
  - Results vs buffered sequential: repo 9.5 → 6.7 ms; `~/Workspace/Rust`
    10.9 → 7.7 ms; 9k-entry tree 27.9 → 14.8 ms.
  - Benchmarks ran inside a nono sandbox; absolute numbers may differ outside it.
- Known: `cargo clippy` warns 3× `manual_is_multiple_of` in `is_leap` (pre-existing).
- Added `-h` / `--help` (checked before any other parsing; prints the `HELP` const,
  which includes the crate version via `env!("CARGO_PKG_VERSION")`, exits 0).
  Verified the `--depth` wording against a 3-level tree: `--depth 1` lists PATH's
  own entries only, `--depth 2` adds one level, etc.
- Updated RESEARCH.md: limitations table and feature status reflect the current
  code; added a Performance section with the findings above.
- Committed and pushed as d780e65 ("Speed up scanning and add --help").

## 2026-12-17 — local-time timestamps

- Default timestamp format is now local time with numeric offset:
  `2025-01-10 16:26:13 -05:00`. `-u` / `--utc` gives the previous
  `2025-01-10 21:26:13 UTC` output (same code path, `format_utc`).
- Decision (user): stay stdlib-only via direct FFI rather than `chrono` or the
  `libc` crate; show offset only, no zone abbreviation (abbreviations are ambiguous).
- `mod local` declares C `struct tm` and calls `tzset` (once in `main`, before any
  threads) and `localtime_r` (main thread only, during printing). Compiled only for
  64-bit macOS/Linux, where that layout and a 64-bit `time_t` hold; elsewhere, and
  if a conversion fails, timestamps fall back to UTC and are labelled `UTC`.
- Verified: `-u` output identical to the previous binary (`-r`, `-r --depth 2 -b`,
  9k-entry tree, single file). Local output matched `/bin/date` for January and
  July timestamps in 9 zones (system default, New York, Los Angeles, London,
  Kolkata +05:30, St John's −02:30/−03:30, Lord Howe 30-min DST, Tokyo, UTC):
  18/18. Each timestamp gets the offset in force at its own date.
- Cost: local conversion adds ~0.5 ms on the repo (6.7 → 7.2 ms) and ~2.4 ms on the
  9k-entry tree (14.6 → 17.0 ms), ~90 ns per timestamp. `-u` unchanged.
- Moved formatting onto the worker threads: `stat_all` became `render_all`, which
  stats each entry *and* formats its whole output block into a `Vec<u8>`; the main
  thread only writes the buffers in order. Output verified identical (local, `-u`,
  `-b`, `TZ=Asia/Kolkata`, 9k tree, unreadable-dir error position).
  | `mdc -r` on | `-u` | local, main thread | local, workers |
  |---|---|---|---|
  | repo (1,312) | 6.4 ms | 7.2 ms | 6.7 ms |
  | 9k-entry tree | 11.4 ms (was 14.6) | 17.2 ms | 17.8 ms |
  - Finding: on macOS, `localtime_r` effectively serializes (internal lock), so
    parallel calls don't speed up local time on large trees. Formatting in parallel
    did speed up `-u` and small trees.

## 2026-12-17 — per-hour UTC-offset cache

- Decision (user): build it; as small as possible; per thread; nothing on disk.
- `mod local`: `thread_local!` `CACHE` = 4 slots of `(u32 hour, i32 offset)` + next
  index (round-robin). 32 bytes of slots per thread, dropped when the thread exits.
  4 slots because a file's created/modified/accessed times can be in 3 different hours.
- Filling a slot (`hour_offset`): `localtime_r` at the hour's first and last second;
  cached only if the offsets match AND `civil(start + offset)` equals
  `localtime_r`'s own fields. The second check makes leap-second `right/` zones never
  use the cache (macOS ships no `right/` zones, so this path is untested here).
  Uncacheable hours fall back to `localtime_r` per timestamp.
- `format_utc` split into `format_utc` + `civil(secs) -> [y, mo, d, h, mi, s]`, shared
  by the UTC and cached-local paths.
- Residual risk (accepted by user): an offset that changes and changes back within
  one UTC hour would be shown wrong for the minutes between. The tz database has no
  such case.
- Verified identical to the exact (per-timestamp `localtime_r`) binary:
  - 8,968 files at −30 min, −1 s, 0, +1 s, +30 min around every offset change
    1970–2037 (from `zdump -v`) in 14 zones: New York, Los Angeles, London, Moscow,
    Kolkata, St John's, Lord Howe (switches at :30 UTC), Casablanca, Apia (skipped
    a day), São Paulo, Tehran, Chatham (+12:45), Troll (2-hour jump), Kathmandu.
    Local and `-u`.
  - Repo, `~/Workspace/Rust`, 9k tree, `--depth 2 -b`, single file, random-hour trees.
- Benchmarks (`mdc -r`, hyperfine):
  | Tree | `-u` | local exact | local cached |
  |---|---|---|---|
  | repo (1,312) | 6.3 ms | 7.3 ms | 6.6 ms |
  | 9k tree | 11.3 ms | 17.3 ms | 11.8 ms |
  | 3,000 files, random mtime hours | 5.0 ms | 7.0 ms | 5.8 ms |
  | 3,000 files, random mtime AND atime hours (worst case) | 5.0 ms | 7.1 ms | 8.1 ms |
  Worst case is slower than exact: each never-seen hour costs 2 `localtime_r` calls
  instead of 1. Real trees cluster in time, so this is unusual.
- Not committed yet.
