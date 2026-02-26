# CLAUDE.md

This file provides guidance to Claude Code (claude.ai/code) when working with code in this repository.

## Project Overview

`mdc` (Metadata Checker) is a minimal Rust CLI tool that scans a directory and prints metadata (name, type, size, modification time) for each entry. It uses only the Rust standard library.

## Commands

```bash
cargo build              # Debug build
cargo build --release    # Release build
cargo run                # Run against current directory
cargo run -- /some/path  # Run against a specific directory
cargo clippy             # Lint
cargo fmt                # Format
```

No tests exist yet.

## Architecture

Single binary crate with all logic in `src/main.rs` (~56 lines):

- `main()` — parses the optional path argument (defaults to `"."`), reads the directory, iterates entries
- `print_file_info(&Path)` — fetches metadata for one path and prints filename, type (extension or "Directory"), size in bytes, and modification time

No external dependencies; only `std::fs` and `std::path::Path` are used.
