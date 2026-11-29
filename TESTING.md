# Testing

Place `heritage-dos-console` alongside this checkout and run from the repository root with the pinned Rust 1.99.1 toolchain.

```sh
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

The WK1 tests exercise bounded record framing, version checks, binary64 bit preservation, RPN decoding and encoding, label prefixes, cache classification, and exact inspection output. The interactive tests cover 80×25 layout, byte-for-byte help, editing, POINT, range operations, sorting, file retrieval and saving, and quit. Replay uses the same session as the terminal. [Fixture provenance](fixtures/README.md)

Run individual workflows from the repository root.

| Workflow | Command |
| --- | --- |
| RPN decoding, encoding, and recalculation after WK1 import | `cargo test --workspace wk1_rpn_` |
| POINT entry using arrows and period | `cargo test --test interactive point_mode_builds_a_range_formula_with_arrows_and_period` |
| Ascending and descending Data Sort | `cargo test --test interactive data_sort_orders_rows_and_recalculates_formulas_in_both_directions` |
| File Save, Cancel and Replace, reopening, and error recovery | `cargo test --test interactive file_save` |
| String formulas, recalculation, and CP437 WK1 caches | `cargo test --workspace string_` |
| Print File range, settings, pagination, overwrite, and errors | `cargo test --workspace print` |

## Terminal check

```sh
cargo run --locked --
cargo run --locked -- run fixtures/demo.wk1
```

Type `8` in A1 and press Down to confirm, then type `-A1/2` and press Right. Enter `@SUM(A1..A2)` in B2. Use F2 to edit A1 and watch the dependent cells update. Choose `/File Save` and enter a new path under `target/`. Open Save again, accept the prefilled path, and check both confirmation choices. After `/Quit Yes`, reopen the saved path and use F2 on A2 to inspect the formula. [Full keyboard reference](README.md#keyboard-and-menus)

To check string results, enter `plum` in A1 and `12.5` in B1. Enter `+"Item: "&A1` in A2, `@UPPER(A1)&"!"` in A3, `@MID(A1,0,2)` in A4, `@STRING(B1,2)` in A5, `@VALUE(A5)` in A6, and `@IF(B1>1,A3,"low")` in A7. Widen column A to 12 with `/Worksheet Column Set-Width`. Replace A1 with `café` and B1 with `0.5`. The displayed results in A2 through A7 are `Item: café`, `CAFÉ!`, `ca`, `0.50`, `0.5`, and `low`. Save with `/File Save`, reopen the file, and change A1 again to check that the recovered formula recalculates.

To check print export with that sheet, type `/PF`, enter `items`, press Enter, select Range with `R`, and enter `A1..B7`. Open Options and Header with `OH`, enter `Items|@|Page #`, and press Enter. Press `Q` to return to Print File, `G` to generate `items.prn`, and `Q` to return to READY. Check the status after Go and inspect the report with a CP437-capable viewer. Reopen Print File with the same filename to check that Cancel preserves the existing report and Replace defers the write until Go.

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

Stage 2E (B-P3) covers WK1 `0x0406` calculation and import, string formulas and their stored results, and formatted `/Print File` output. Unsupported formulas retain their raw tokens and cached values through save. Print replay covers CP437 and CRLF output, alignment, pagination, print settings, existing-file handling, filename scope, and preservation of an existing report when rendering fails. Hardware printer output, macros, later workbook formats, and execution of `/Graph` and `/System` remain outside scope. [WK1 record and opcode profile](specs/wk1.md) · [Print File limits](README.md#stage-2e-b-p3-limits)

The on-disk layout tests use synthetic inputs and public format references. Selected numeric WK1 formula cache cases have reference comparisons for the DOS Release 2.x profile. The Stage 2E workflows have implementation-only evidence from replay. The published Release 3 reference describes the string functions, string concatenation, and formatted print settings used for comparison. [Lotus 1-2-3 Release 3 Reference Manual](https://archive.org/details/lotus-1-2-3-release-3-reference-manual-1989) · [Foundation conformance and CI plan](https://github.com/heritageware/foundation/blob/main/CONFORMANCE.md)
