# HeritageWare Lotus 1-2-3

An interactive spreadsheet targeting the conventional 80×25 DOS interface of Lotus 1-2-3 Release 2.3, with WK1 inspection, editing, and saving.

## Quick start

Install [rustup](https://rustup.rs/) and place `heritage-dos-console` beside this checkout. Run these commands from the repository root with the pinned Rust 1.99.1 toolchain and a terminal at least 80 columns wide and 25 rows high.

```sh
cargo run --locked --
cargo run --locked -- run
cargo run --locked -- fixtures/demo.wk1
cargo run --locked -- run fixtures/demo.wk1
```

The worksheet starts at A1. Enter `8` in A1 and press Down to confirm and select A2. Enter `-A1/2` and press Right, then enter `@SUM(A1..A2)` in B2. Editing A1 updates both formulas. Press `/`, `Q`, `Y` to exit.

## Keyboard and menus

| Keys | Action |
| --- | --- |
| Arrows, Home | Move one cell or return to A1 |
| PgUp, PgDn, Tab, Shift+Tab | Go up or down 20 rows or move one screen horizontally |
| Digit, `+`, `-`, `.`, `(`, `@` | Start a value or formula |
| Letter, `'`, `"`, `^` | Start a label. Explicit prefixes align it left, right, or center respectively |
| Enter, arrow key | Accept a new entry. An arrow also moves the selection |
| Arrow after a formula operator, `(`, `,`, or `..` | Enter POINT and insert the highlighted cell address |
| Period in POINT | Anchor the first endpoint of a formula range |
| Shift+arrow | Extend the worksheet selection for a range command |
| F2 | Edit the current cell. Left, Right, Home, End, Backspace, and Delete edit the buffer |
| Esc | Cancel input or back up one menu level |
| F9 | Recalculate the worksheet |
| Delete | Clear the active cell |
| `/` | Open the ring menu. Use Left and Right with Enter, or type an item's first letter |
| Ctrl+C | Exit the terminal session |

- `/Worksheet Column Set-Width` sets the active column width. `/Worksheet Global Column-Width` sets all widths. `/Worksheet Erase Yes` starts a blank worksheet.
- `/Range Erase`, `/Range Format`, and `/Range Label` apply to the selected rectangle or the active cell. To select by address, open `/Range`, press period, type a range such as `A1..C4`, and press Enter before choosing the command. Formats are General, Fixed, Currency, and Percent. Label alignment offers Left, Right, and Center.
- `/Copy` and `/Move` take the top-left destination cell. Select the source beforehand or enter a source range such as `A1..C4` at the first prompt, then enter the destination. Copy shifts relative references and preserves absolute coordinates such as `$A$1`. Move retains formula text.
- `/File Retrieve` and `/File List` show `.wk1` files in the current directory. In Retrieve, choose a file with the arrows and Enter to replace the current worksheet. Press Esc to go back.
- `/File Save` pre-fills the current filename. Press Enter to accept it or type another name. Save adds `.wk1` when you omit the extension. If the destination exists, choose Cancel to keep it or Replace to save over it.
- `/Data Sort` asks for a Data-Range and a Primary-Key. Enter a column such as `B` and pick Ascending or Descending, or enter `B D` directly. Choose Go to reorder the rows in the rectangle, Reset to clear the settings, or Quit to return to the worksheet. Tied keys keep their order and blank keys sort last. Formulas in the sorted rows shift relative references with the row, and dependent cells recalculate.
- `/Quit` offers No to resume work and Yes to exit. It warns when Yes would discard unsaved changes.

The sparse worksheet spans A1 through IV8192. Formulas support signed arithmetic, comparisons, mixed and absolute references, `@SUM`, `@AVG`, `@MIN`, `@MAX`, `@COUNT`, `@ABS`, `@INT`, `@ROUND`, `@IF`, `@ERR`, and `@NA`. Ranges use the `A1..A5` syntax. Division by zero returns `ERR`. The status line shows `CIRC` when calculation encounters a circular reference.

To enter `@SUM(A1..A3)` in B1, type `@SUM(`, press Left to point at A1, press period, then press Down twice. Type `)` to return to VALUE and press Enter to save the formula in B1.

## Headless replay

Use one key name, single character, or literal `TEXT:` entry per line. The same session renders a final 25-row snapshot with a cursor-state line.

```sh
mkdir -p target
printf '%s\n' 'TEXT:8' DOWN 'TEXT:-A1/2' RIGHT 'TEXT:@SUM(A1..A2)' ENTER > target/keys.txt
cargo run --locked -- --headless-keys target/keys.txt
cargo run --locked -- --headless-keys target/keys.txt fixtures/demo.wk1
```

## WK1 inspection

```sh
cargo run --locked -- wk1 inspect fixtures/demo.wk1
cargo run --locked -- wk1 cells fixtures/demo.wk1
cargo run --locked -- wk1 formulas fixtures/demo.wk1
```

`inspect` reports the version and record counts. `cells` prints tab-separated rows with one-based coordinates, original format and label prefix bytes in hexadecimal, and stored values, including the `ERR` and `NA` formula caches. It doubles backslashes and escapes nonprintable or high label bytes as `\xNN`. `formulas` prints the original cache bits and token bytes. [WK1 profile](specs/wk1.md)

## Stage 1E (B-P2) limits

Interactive import and save cover WK1 `0x0406`, CP437 text, the cell types and formats above, and column widths within the terminal grid. Supported RPN formulas open as editable Lotus text and recalculate when inputs change. Formulas with unsupported bytecode retain their stored cache and original tokens. Other WK1 metadata, later workbook formats, text-valued formula results, macros, WYSIWYG, and execution of `/Print`, `/Graph`, and `/System` are outside Stage 1E. Data commands are limited to Sort. Terminal workflows have implementation-only replay evidence. The slash menu and its keyboard navigation are documented for the conventional DOS Release 2.3 interface. [Testing](TESTING.md) · [EPA PC TAP report, December 1991](https://archive.org/details/bitsavers_usepapctap14Lotus123forDOS2.3finalissue199112_1031153)

This project is independent of the original vendors. Product names identify historical compatibility targets. [Foundation roadmap](https://github.com/heritageware/foundation/blob/main/ROADMAP.md) · [Compatibility policy](https://github.com/heritageware/foundation/blob/main/COMPATIBILITY.md)

## License

Original source code, build configuration, and executable examples are licensed under [Apache-2.0](LICENSE). Original prose documentation is licensed under [CC BY 4.0](LICENSE-DOCS). Third-party material retains its own terms.
