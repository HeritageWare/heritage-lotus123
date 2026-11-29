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
| Named ranges, formula recalculation, and WK1 NAME records | `cargo test --workspace name` |
| Macro execution, prompting, branching, and the step bound | `cargo test --test interactive worksheet_macro` |
| Data Fill across rows and columns | `cargo test --test interactive data_fill` |
| Data Query Extract and Find with AND and OR criteria | `cargo test --workspace data_query` |
| Stage 4F functions, WK1 opcodes and settings, pinned titles, and F9 | `cargo test --workspace stage_4f` |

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

## Stage 3E terminal checks

- Enter 2, 3, and 4 in A1 through A3. Type `/RNC`, enter `SALES`, and enter `A1..A3`. Enter `@SUM(SALES)` in B1. Check for 9, then save with `/FS` and reopen with `/FR`. Press F2 on B1 to check the restored name and change A1 to check recalculation.
- Enter `'{HOME}{LET A1,7}{RIGHT}+A1*2~{CALC}{QUIT}` in C1. Use `/RNC` to name C1 `\A`. Press Alt+A in READY. The cursor lands on B1 and the values in A1 and B1 are 7 and 14. A loop such as `'{BRANCH C1}` stops on the step limit. Press Esc to dismiss the error. Use `ALT+A` for replay through the shared console parser.
- Type `/DF`, enter `A1..B3`, and press Enter at each numerical prompt. Check for values 0 through 5 in row order. Repeat with Start 8, Step -2, and Stop 2 to check the inclusive descending limit.
- Put `Zone` and `Total` in A1 and B1, with records `East` and 125 in row 2, `East` and 30 in row 3, and `West` and 140 in row 4. Repeat the headers in D1 and E1, then enter `East` and `>100` in row 2 and `West` and `>=140` in row 3 of those columns. Enter `Total` in G1. In `/DQ`, set Input to `A1..B4`, Criterion to `D1..E3`, and Output to `G1`. Press `E` to extract 125 and 140 below G1. Press `F` to find row 2, Down to visit row 4, and Enter to return to Query.


## Stage 4F terminal checks

- Enter `Corner` in A1, move to B2, and type `/WTB`. Press PgDn and Tab. Row 1 and column A stay visible as the rest of the grid scrolls. Type `/WTC` to release the titles, or save and retrieve the workbook to verify that the titles persist.
- Enter `9` in A1 and `@SQRT(A1)` in B1. Type `/WGRM` and replace A1 with `49`. B1 still displays 3 and the status line displays `CALC`. Press F9 to display 7 and clear the indicator. Type `/WGRA` to resume automatic calculation.

## Scope and evidence

Stage 2E (B-P3) covers WK1 `0x0406` calculation and import, string formulas and their stored results, and formatted `/Print File` output. Unsupported formulas retain their raw tokens and cached values through save. Print replay covers CP437 and CRLF output, alignment, pagination, print settings, existing-file handling, filename scope, and preservation of an existing report when rendering fails. Stage 3E adds sheet names, label macros, Data Fill, and Data Query for the DOS Release 2.3 target. Unit tests and headless replays cover these workflows using synthetic inputs. Hardware output, later workbook formats, and execution of `/Graph` and `/System` remain outside scope. [WK1 record and opcode profile](specs/wk1.md) · [Print File limits](README.md#compatibility-and-limits)

Stage 4F adds the documented formula families, pinned titles, and manual recalculation for the DOS Release 2.3 target. Tests use synthetic inputs and the shared terminal replay. Formula and menu behavior has comparison evidence from the published Release 3 manual. WK1 opcodes and worksheet settings have comparison evidence from public format references and reader code. Native DOS Release 2.3 execution and interchange for Stage 4F remain unverified. [WK1 profile](specs/wk1.md) · [Lotus 1-2-3 Release 3 Reference Manual](https://archive.org/details/lotus-1-2-3-release-3-reference-manual-1989)

The on-disk layout tests use synthetic inputs and public format references. Selected numeric WK1 formula cache cases have reference comparisons for the DOS Release 2.x profile. Stage 2E and Stage 3E workflows have implementation-only evidence from replay. The Stage 3E NAME payload and absolute RPN coordinates have public reader comparison evidence. Native Release 2.3 execution and round-trip interchange for these workflows remain unverified. The published Release 3 reference describes the string functions, string concatenation, and formatted print settings used for comparison. [Lotus 1-2-3 Release 3 Reference Manual](https://archive.org/details/lotus-1-2-3-release-3-reference-manual-1989) · [Foundation conformance and CI plan](https://github.com/heritageware/foundation/blob/main/CONFORMANCE.md)
