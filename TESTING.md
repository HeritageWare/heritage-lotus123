# Testing

Place `heritage-dos-console` alongside this checkout and run from the repository root with the pinned Rust 1.99.1 toolchain.

```sh
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

The WK1 tests exercise bounded record framing, version checks, binary64 bit preservation, label prefixes, cache classification, and exact inspection output. The interactive tests assert 80×25 screen geometry, color attributes, cursor state, byte-for-byte help output, keyboard entry and editing, page navigation, formula propagation and circular references, copy and move, menu formatting, file listing and retrieval, worksheet erase, and quit. Replay uses the same session as the terminal. [Fixture provenance](fixtures/README.md)

## Terminal check

```sh
cargo run --locked --
cargo run --locked -- run fixtures/demo.wk1
```

Use the arrows, PgUp, PgDn, Tab, and Shift+Tab to scroll, and Home to return to A1. Type `8` and press Down to confirm, then type `-A1/2` and press Right. Enter `@SUM(A1..A2)` in B2. Use F2 to edit A1 and F9 to recalculate. Choose `/Range Format Fixed` to set decimal places, then `/Worksheet Erase` to check both confirmation choices. Press Delete to clear a single cell or Esc to cancel the current action. Exit with `/Quit Yes` and inspect the restored terminal. [Full keyboard reference](README.md#keyboard-and-menus)

```sh
cargo build --locked
cd fixtures
../target/debug/heritage-lotus123 run
```

Choose `/File Retrieve`, select `demo.wk1`, and press Enter. The status line shows the filename and row 1 includes the imported numeric cache, `ERR`, and `NA`. The label in B2 decodes as `CAFEé`. To reproduce retrieval with the same keys in headless mode, return to the repository root and run the following.

```sh
mkdir -p target
printf '%s\n' 'TEXT:/fr' ENTER > target/retrieve.keys
cd fixtures
../target/debug/heritage-lotus123 --headless-keys ../target/retrieve.keys
```

## Scope and evidence

v0.1 covers in-memory editing and read-only WK1 input. WK1 writing and `/File Save`, macros, and execution of `/Print`, `/Graph`, `/Data`, and `/System` commands are outside this scope. Imported WK1 formulas retain cached results. The evaluator runs formulas entered as text, including replacements.

The on-disk layout tests are specification-derived. Selected WK1 formula cache cases also have reference comparisons for the DOS Release 2.x profile. Tests of the Release 2.3 terminal and calculator baseline provide implementation-only evidence. For comparison, the published Release 3 reference documents integer truncation by `@INT` and nonblank range counting by `@COUNT`. [Lotus 1-2-3 Release 3 Reference Manual](https://archive.org/details/lotus-1-2-3-release-3-reference-manual-1989) · [Foundation conformance and CI plan](https://github.com/heritageware/foundation/blob/main/CONFORMANCE.md)
