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
| Arrows, Home | Move one cell or return to the first scrolling cell |
| PgUp, PgDn, Tab, Shift+Tab | Move one screen vertically or horizontally |
| Digit, `+`, `-`, `.`, `(`, `@` | Start a value or formula |
| Letter, `<`, `>`, `=`, `'`, `"`, `^` | Start a label. Explicit prefixes align it left, right, or center respectively |
| Enter, arrow key | Accept a new entry. An arrow also moves the selection |
| Arrow after a formula operator, `(`, `,`, or `..` | Enter POINT and insert the highlighted cell address |
| Period in POINT | Anchor the first endpoint of a formula range |
| Shift+arrow | Extend the worksheet selection for a range command |
| F2 | Edit the current cell. Left, Right, Home, End, Backspace, and Delete edit the buffer |
| Esc | Cancel input or back up one menu level |
| F6 | Switch the cell pointer between split worksheet windows |
| F9 | Recalculate the worksheet |
| F10 | Preview the current graph. Press any key to return |
| Alt+A through Alt+Z | Run the corresponding worksheet macro in READY mode |
| Delete | Clear the active cell |
| `/` | Open the ring menu. Use Left and Right with Enter, or type an item's first letter |
| Ctrl+C | Exit the terminal session |

- `/Worksheet Column Set-Width` sets the active column width. `/Worksheet Global Column-Width` sets all widths. `/Worksheet Erase Yes` starts a blank worksheet.
- `/Worksheet Titles` pins the visible rows above the cell pointer with Horizontal, the visible columns to its left with Vertical, or both with Both. Clear releases the titles. WK1 Save and Retrieve carry the title settings.
- `/Worksheet Window` splits the grid at the cell pointer. Horizontal starts the lower pane at the current row, and Vertical starts the right pane at the current column. F6 switches panes. Sync shares column scrolling for a horizontal split and row scrolling for a vertical split. Unsync gives each pane independent scrolling. Clear returns to one window at the active cell. The split lives in the session.
- `/Worksheet Global Recalculation` defaults to Automatic. In Manual, edits show `CALC` and formulas keep their cached results. F9 or the macro command `{CALC}` refreshes the results and clears the indicator. Selecting Automatic also refreshes the results. Manual mode and the last saved results are restored from WK1.
- `/Range Erase`, `/Range Format`, and `/Range Label` apply to the selected rectangle or the active cell. To select by address, open `/Range`, press period, type a range such as `A1..C4`, and press Enter before choosing the command. Formats are General, Fixed, Currency, and Percent. Label alignment offers Left, Right, and Center.
- `/Range Value` and `/Range Transpose` prompt for a source range and the top-left destination cell. Both copy labels, formats, and current formula results. Transpose swaps rows and columns. In Manual mode, press F9 before copying to use the latest results. To freeze formulas in place with Value, accept the source's top-left cell as the destination.
- `/Copy` and `/Move` take the top-left destination cell. Select the source beforehand or enter a source range such as `A1..C4` at the first prompt, then enter the destination. Copy shifts relative references and preserves absolute coordinates such as `$A$1`. Move retains formula text.
- `/File Retrieve` and `/File List` show `.wk1` files in the current directory. In Retrieve, choose a file with the arrows and Enter to replace the current worksheet. Press Esc to go back.
- `/File Save` pre-fills the current filename. Press Enter to accept it or type another name. Save adds `.wk1` when you omit the extension. If the destination exists, choose Cancel to keep it or Replace to save over it.
- `/File Combine` offers Copy, Add, and Subtract. Choose Entire-File or enter a name or range from the source workbook, then enter its filename. The top-left of the source area goes at the cell pointer. Copy overlays populated cells and shifts relative formula references. Add and Subtract apply incoming numbers and numeric formula results to destination numbers and blanks, preserving destination labels and formulas.
- `/File Xtract` offers Formulas and Values. Enter a filename and a cell, rectangle, or range name. The new workbook starts the selection at A1 and carries names wholly within the selection. Formulas shifts relative references. Values stores current numeric and text results as numbers and labels. Press F9 first in Manual recalculation mode to refresh those results. Choose Cancel or Replace if the file exists. Combine and Xtract use `.wk1` files in the current directory and add the extension when omitted.
- `/Print File` accepts a filename in the working directory and adds `.prn` when you omit the extension. Choose Cancel or Replace if that file exists. Set Range, configure Options, and select Go to write the report. Select Quit to return to READY. `/Print Printer` reports that hardware output is outside the supported scope.
- `/Data Sort` takes a Data-Range, a Primary-Key, and an optional Secondary-Key for ties. For each key, enter a column or a cell in that column and choose Ascending or Descending. A suffix such as `B D` sets the direction directly. Go sorts the rows, and Reset clears the settings. Rows tied on both keys keep their order. Blank keys sort last and formulas in the sorted rows shift their relative references.
- `/Data Table 1` takes a rectangle with scenario inputs down the first column and formulas across the first row. Leave the top-left corner for an optional label. Enter Input Cell 1 outside the rectangle. Lotus substitutes each scenario into that cell, evaluates all the formulas for that row, and writes static results without replacing the input cell or the formulas.
- `/Data Distribution` takes a Values-Range and a Bin-Range containing one column of strictly ascending numeric thresholds. It counts numeric values up to and including each threshold, excluding values at or below the preceding threshold. Counts go in the column to the right, with the overflow count one row below the last bin.
- `/Graph Type` selects Line, Bar, XY, Stacked-Bar, or Pie. Set X to the category labels or numeric XY coordinates, and set A through F to numeric series. Each range occupies one row or column. Pie uses the positive values in A. Use `/Graph Options Titles` to set two title lines and the X and Y axis titles. Open the 80×25 CP437 preview with `/Graph View` or F10. `/Graph Reset` clears the settings and restores Line.
- `/Quit` offers No to resume work and Yes to exit. It warns when Yes would discard unsaved changes.

## Formulas

The sparse worksheet spans A1 through IV8192. Formulas support signed arithmetic, comparisons, and mixed and absolute references. Division by zero returns `ERR`. The status line shows `CIRC` when calculation encounters a circular reference.

| Family | Functions |
| --- | --- |
| Arithmetic and statistics | `@ABS`, `@INT`, `@ROUND`, `@MOD`, `@SQRT`, `@EXP`, `@LN`, `@LOG`, `@SIN`, `@COS`, `@TAN`, `@PI`, `@RAND`, `@SUM`, `@AVG`, `@MIN`, `@MAX`, `@COUNT`, `@STD`, `@VAR` |
| Financial | `@NPV`, `@IRR`, `@PMT`, `@PV`, `@FV`, `@SLN`, `@DDB`, `@SYD` |
| Dates and times | `@DATE`, `@DATEVALUE`, `@YEAR`, `@MONTH`, `@DAY`, `@TIME`, `@HOUR`, `@MINUTE`, `@SECOND`, `@NOW` |
| Lookup and reference | `@VLOOKUP`, `@HLOOKUP`, `@INDEX`, `@CHOOSE`, `@COLS`, `@ROWS` |
| Logical and special | `@IF`, `@ISERR`, `@ISNA`, `@ISNUMBER`, `@ISSTRING`, `@TRUE`, `@FALSE`, `@ERR`, `@NA` |

- Enter ranges as `A1..A5` or use a defined name. To enter `@SUM(A1..A3)` in B1, type `@SUM(`, press Left, press period, then press Down twice. Type `)` to return to VALUE and press Enter.
- Lookup functions search an ascending numeric key row or column and use the largest key at or below the requested value. Offsets in `@HLOOKUP`, `@VLOOKUP`, and `@INDEX` and the selector in `@CHOOSE` start at zero.
- `@DATE` and `@YEAR` use years counted from 1900. January 1, 1900 is serial 1 and the Lotus leap day February 29, 1900 is serial 60. Time is the fractional part of a day, and `@NOW` uses the local clock.
- `@STD` and `@VAR` use the population formulas. `@NPV` discounts the first cash flow by one period, and `@IRR` uses a guess to converge on a rate.


## String formulas

Enter `Café` in A1 and `+"Item: "&A1` in B1. The grid left-aligns the result and the control panel shows the formula. Use `/Worksheet Column Set-Width` to widen the column if the result is clipped. Edit A1 to update B1. Start a string literal formula with `+` or `(` to distinguish it from a right-aligned label. Inside a formula, double a quotation mark to include it in a string literal.

- `@LEFT`, `@RIGHT`, and `@MID` take parts of a string. `@MID(A1,0,2)` returns the first two characters.
- `@UPPER`, `@LOWER`, `@PROPER`, `@TRIM`, and `@REPEAT` transform text. `@LENGTH` counts characters.
- `@FIND(sub,s,start)` uses a zero-based offset and matches case. It returns `ERR` when it finds no match. `@EXACT` compares two strings with case sensitivity and returns 1 or 0.
- `@STRING(B2,2)` formats a number with two decimal places for use with `&`. `@VALUE` parses numeric text. `@IF` returns the selected branch as text or a number.

## Print a report

After selecting `/Print File` and entering a filename, select Range and enter a cell or rectangle such as `A1..D10`. Use Options → Header or Footer to edit the line that appears on each page. For example, `Inventory|@|Page #` prints a left-aligned title, the centered local date, and a right-aligned page number starting at 1.

- Options → Margins sets Left, Right, Top, and Bottom. Left and Right are character positions from the left edge and default to 4 and 76. Top and Bottom default to two lines each. None sets Left, Top, and Bottom to 0 and Right to 1000. Options → Pg-Length sets page length and defaults to 66 lines.
- Options → Borders repeats Columns on the left and Rows at the top of each page. For example, select `B2..D20` as the print range and enter `A` for Columns and `1` for Rows to repeat its headings.
- Options → Other has two independent settings. As-Displayed uses worksheet widths, numeric formats, and label alignments. Cell-Formulas lists cell addresses, format and protection indicators, and source entries, skipping borders. Formatted adds page spacing, headers, footers, and vertical margins. Unformatted keeps the horizontal margins and writes continuous text.
- Clear → Range clears the rectangle, Clear → Borders clears both repeating axes, and Clear → Format restores margins and page length. Clear → All restores all print defaults.

Go publishes a CP437 report with DOS line endings and reports the filename on the status line. In As-Displayed mode, each data column must fit between the horizontal margins alongside any repeating columns. Another Go writes a new report to the selected filename.

## Named ranges and worksheet macros

Use `/Range Name Create` to enter a name and a cell or range. Names are case-insensitive and take up to 16 ASCII letters, digits, or underscores, starting with a letter or underscore. Cell-address spellings are reserved. Create updates an existing name. Delete removes one name, and Reset removes all names. With Labels, select Right, Down, Left, or Up and enter the range containing the labels. Each valid label names the cell one position in that direction. Labels outside the name syntax and neighbors outside the grid are skipped.

Define `SALES` as `A1..A3` and enter `@SUM(SALES)` in B1. For a one-cell name such as `TAX_RATE`, enter `+TAX_RATE*A1`. Copying a formula keeps the named range fixed. Save and Retrieve carry the name definitions with the WK1 worksheet. [WK1 name and formula encoding](specs/wk1.md#named-ranges)

To record a macro, type `'{HOME}{LET A1,7}{RIGHT}+A1*2~{CALC}{QUIT}` into C1 as a label. Create the name `\A` for C1 and press Alt+A in READY. The macro sets A1 to 7 and enters a formula in B1 that evaluates to 14. The same keystroke is `ALT+A` in a headless script.

- The macro reads consecutive nonempty labels down the starting column. A blank, a non-label cell, or `{QUIT}` ends it. `{BRANCH target}` starts reading at another cell or at the top-left cell of a name.
- Use `~` for Enter. Commands `{HOME}`, `{UP}`, `{DOWN}`, `{LEFT}`, `{RIGHT}`, `{PGUP}`, `{PGDN}`, `{EDIT}`, `{CALC}`, `{ESC}`, `{BS}`, and `{DEL}` act as keys. Literal text and slash menu sequences use the same input as the keyboard.
- `{LET target, expr}` evaluates an expression and writes its value. `{IF cond}` continues within the current label for a nonzero numeric result and otherwise advances to the next row. Calculation errors stop the macro. `{BLANK range}` clears a cell or range.
- `{GETNUMBER prompt, target}` and `{GETLABEL prompt, target}` wait for a response and continue after Enter. Esc cancels the macro at the prompt. LET and the input commands take one-cell targets. Each run has a 10,000-step limit across keystrokes, commands, and advances to the next row.

## Data Fill and Data Query

Choose `/Data Fill` and enter a cell range such as `A1..B3`. Press Enter at Start, Step, and Stop to use 0, 1, and 8191. The values are written left to right and then down, giving rows `0 1`, `2 3`, and `4 5`. Enter a negative step for a descending sequence. Filling stops at the range boundary or when the next value would exceed the inclusive limit in the step direction. Cells after the last generated value keep their contents.

Choose `/Data Query` and set Input to the database rectangle with field headers in its first row. Set Criterion to another rectangle with input field names in its first row. Enter an exact match such as `East`, a number, or a comparison such as `>100` beneath the appropriate header. A row matches when all its populated criteria match, and any matching row qualifies the record. Blank criteria cells are ignored. A missing criterion range or one with no populated criteria selects all records.

Set Output to a single row containing the field headers in the order you want to extract. Extract copies the values of matching records, in Input order, below the Output headers and clears previous cell contents and formatting in the Output columns below those headers. Use a separate area for Output to keep the Input and Criterion cells. Formulas depending on the results recalculate. Find selects the first matching record at the left edge of Input. Use Up and Down to step through the matches and Enter or Esc to return to Query. Reset clears the three range settings, and Quit returns to READY.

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

`inspect` reports the version and record counts. `cells` prints tab-separated rows with one-based coordinates, original format and label prefix bytes in hexadecimal, and stored values, including text, `ERR`, and `NA` formula caches. It doubles backslashes and escapes nonprintable or high text bytes as `\xNN`. `formulas` prints the original cache bits and token bytes. [WK1 profile](specs/wk1.md)

## Compatibility and limits

Interactive import and save cover WK1 `0x0406`, CP437 text, the cell types and formats above, and column widths within the terminal grid. Supported RPN formulas open as editable Lotus text and recalculate when inputs change. Formulas with unsupported bytecode retain their stored cache and original tokens. This writer uses the Stage 2E string record and concatenation opcodes. Their interoperability with Lotus DOS remains unverified. [WK1 opcode evidence](specs/wk1.md)

Print File supports one rectangular range per report, filenames directly in the working directory, and the `#`, `@`, and `|` fields. Printer control, report append, named or multiple print ranges, headers linked to cells, and custom starting page numbers remain outside scope. Macro support covers the listed commands, with no automatic startup macros or nested macro calls. Query uses exact text and typed comparisons with literal operands, including criteria cells that return a number or text from a formula. General per-record criterion formulas and persistence of Query settings remain outside scope. The graph preview uses character cells and keeps graph settings for the open session. Other graph types, automatic graph selection, graph export and WK1 graph settings, WYSIWYG, later workbook formats, and `/System` remain outside scope. [Testing](TESTING.md) · [EPA PC TAP report, December 1991](https://archive.org/details/bitsavers_usepapctap14Lotus123forDOS2.3finalissue199112_1031153)

This project is independent of the original vendors. Product names identify historical compatibility targets. [Foundation roadmap](https://github.com/heritageware/foundation/blob/main/ROADMAP.md) · [Compatibility policy](https://github.com/heritageware/foundation/blob/main/COMPATIBILITY.md)

## License

Original source code, build configuration, and executable examples are licensed under [Apache-2.0](LICENSE). Original prose documentation is licensed under [CC BY 4.0](LICENSE-DOCS). Third-party material retains its own terms.
