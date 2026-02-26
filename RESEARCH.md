# RESEARCH.md — mdc Feature Planning

Analysis of the current implementation and potential enhancements.

---

## Current Limitations

| Area | Issue |
|---|---|
| Timestamps | `modified()` is printed as raw `SystemTime` debug output (e.g. `SystemTime { tv_sec: 1736..., tv_nsec: ... }`). `created()` is never called. |
| Single file | Passing a single file path hits the directory-read path and errors out. |
| Size | Always shown as raw bytes with no unit conversion. |
| File type | Uses the extension string or "Directory"; ignores symlinks, sockets, FIFOs, block/char devices. |
| Depth | Flat scan only — subdirectories are listed as entries but not descended into. |
| Order | Entries arrive in filesystem order (effectively random on most OSes). |
| Filtering | No way to narrow output by type, extension, size range, etc. |
| Permissions | Not shown at all. |
| Hidden files | Dotfiles are shown with no opt-in/opt-out. |
| Output format | Plain `println!` blocks — no alignment, color, or machine-readable output. |

---

## Proposed Features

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

1. Human-readable sizes (pure math, no deps, high impact)
2. Human-readable timestamps (low deps or no deps, fixes the most glaring UX issue)
3. Single-file mode (simple branch, obvious expected behavior)
4. Columnar output + summary line (big UX improvement, no deps)
5. Hidden file filter (`--all` flag)
6. Sorting (`--sort`)
7. CLI library + remaining flags
8. Color output
9. Permissions
10. Recursive mode
11. JSON/CSV output
