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
- Not committed yet.
