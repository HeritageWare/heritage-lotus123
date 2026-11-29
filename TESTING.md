# Testing

Place `heritage-dos-console` alongside this checkout and run from the repository root with the pinned Rust 1.99.1 toolchain.

```sh
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

The WK1 tests exercise bounded record framing, version checks, binary64 bit preservation, RPN decoding and encoding, label prefixes, cache classification, and exact inspection output. The interactive tests cover 80×25 layout, byte-for-byte help, editing, POINT, range operations, sorting, file retrieval and saving, and quit. Replay uses the same session as the terminal. [Fixture provenance](fixtures/README.md)

Run individual Stage 1E workflows from the repository root.

| Workflow | Command |
| --- | --- |
| RPN decoding, encoding, and recalculation after WK1 import | `cargo test --workspace wk1_rpn_` |
| POINT entry using arrows and period | `cargo test --test interactive point_mode_builds_a_range_formula_with_arrows_and_period` |
| Ascending and descending Data Sort | `cargo test --test interactive data_sort_orders_rows_and_recalculates_formulas_in_both_directions` |
| File Save, Cancel and Replace, reopening, and error recovery | `cargo test --test interactive file_save` |

## Terminal check

```sh
cargo run --locked --
cargo run --locked -- run fixtures/demo.wk1
```

Type `8` in A1 and press Down to confirm, then type `-A1/2` and press Right. Enter `@SUM(A1..A2)` in B2. Use F2 to edit A1 and watch the dependent cells update. Choose `/File Save` and enter a new path under `target/`. Open Save again, accept the prefilled path, and check both confirmation choices. After `/Quit Yes`, reopen the saved path and use F2 on A2 to inspect the formula. [Full keyboard reference](README.md#keyboard-and-menus)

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

Stage 1E (B-P2) covers WK1 `0x0406` reading and writing, the documented RPN subset, POINT, rectangular range commands, and one-key `/Data Sort`. Unsupported formulas retain their raw tokens and cached values through save. Macros, text-valued formula results, later workbook formats, and execution of `/Print`, `/Graph`, and `/System` remain outside this scope. [WK1 record and opcode profile](specs/wk1.md)

The on-disk layout tests use synthetic inputs and public format references. Selected WK1 formula cache cases also have reference comparisons for the DOS Release 2.x profile. The Stage 1E terminal workflows have implementation-only evidence from replay. The published Release 3 reference documents integer truncation by `@INT` and nonblank range counting by `@COUNT`. [Lotus 1-2-3 Release 3 Reference Manual](https://archive.org/details/lotus-1-2-3-release-3-reference-manual-1989) · [Foundation conformance and CI plan](https://github.com/heritageware/foundation/blob/main/CONFORMANCE.md)
