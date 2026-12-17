# PLAN

See PROGRESS.md for what was done and measured; RESEARCH.md for the feature backlog.

## Done (2026-12-17)

1. [x] Buffer stdout: one `BufWriter<StdoutLock>` created in `main`, passed down;
       `println!` -> `writeln!`; single flush at end; broken pipe exits quietly.
2. [x] One metadata lookup per entry; recursion decided via `entry.file_type()`
       (from readdir, does not follow symlinks). Fixes looping on symlinked ancestors.
3. [x] Parallel metadata lookups (std only): `Scanner` walks the tree in output
       order using only `file_type()`, queues entries in batches of 4096, stats each
       batch across up to 8 threads (`thread::scope`, contiguous chunks), prints in
       order. ~30% faster on small trees, ~47% on a 9k-entry tree.
4. [x] `-h` / `--help`: prints usage (std only, `HELP` const in `src/main.rs`).
4b. [x] Local-time timestamps by default (`YYYY-MM-DD HH:MM:SS +HH:MM`), via direct
       FFI to the C library's `tzset` / `localtime_r` (`mod local`, 64-bit macOS and
       Linux only; UTC fallback elsewhere). `-u` / `--utc` keeps the old UTC output.

## Next (not yet requested)

5. [ ] Update project CLAUDE.md architecture section (still describes the original
       ~56-line version; now has `Scanner`, `stat_all`, `HELP`).
6. [ ] README.md: add usage (could mirror `mdc --help`).
7. [ ] Unknown options (anything starting with `-`) and a missing/invalid `--depth`
       value are silently ignored; consider erroring with a pointer to `--help`.
8. [ ] (Low value, see PROGRESS) `[profile.release]` lto / codegen-units / panic=abort;
       write sizes/timestamps directly to the writer instead of allocating `String`s.
9. [ ] Fix pre-existing clippy `manual_is_multiple_of` warnings in `is_leap`.
10. [x] Formatting (incl. local-time conversion) moved to worker threads
        (`render_all`). Helped small trees and `-u`; large trees still pay ~6 ms for
        local time because macOS `localtime_r` serializes.
11. [x] Per-hour UTC-offset cache (`thread_local!`, 4 slots / 32 bytes per thread,
        memory only, never shared or persisted). Local time now ~4–5% slower than `-u`
        instead of 15–52%. See PROGRESS.md for the residual risk and worst case.

## How to benchmark

`cargo build --release && hyperfine -N --warmup 5 './target/release/mdc -r'`
Never time `cargo run`: it adds ~54 ms of cargo overhead.
