# Lotus WK1 cell records

The target is the DOS Lotus 1-2-3 Release 2.x WK1 layout with version word `0x0406`. Record inspection uses public format identification, import implementations, and independently authored fixtures.

| Record | Accepted payload |
| --- | --- |
| BOF (`0x0000`) | Exactly two bytes containing the little-endian version word `0x0406`. |
| DIMENSIONS (`0x0006`) | First column, first row, last column, last row as inclusive, zero-based little-endian 16-bit integers. An empty sheet uses `0xFFFF` in all four fields. |
| COLW1 (`0x0008`) | Zero-based column as a little-endian 16-bit integer, followed by the width in characters as one byte. |
| NAME (`0x000B`) | A 16-byte name field followed by first column, first row, last column, and last row as inclusive, zero-based little-endian 16-bit integers. |
| BLANK (`0x000C`) | Format byte, column, and row. Saves formatting for a cell with no content. |
| INTEGER (`0x000D`) | Format byte, zero-based column and row as little-endian 16-bit integers, and a signed little-endian 16-bit value. |
| NUMBER (`0x000E`) | Format byte, column, row, and eight little-endian IEEE 754 binary64 bytes. The payload is exactly 13 bytes. |
| LABEL (`0x000F`) | Format byte, column, row, one original label prefix byte, and label bytes ending in a zero byte. |
| FORMULA (`0x0010`) | Format byte, column, row, eight little-endian cached-result bytes, a little-endian 16-bit token length, and exactly that many token bytes. |
| STRING (`0x0021` for Stage 2E output, `0x0033` also accepted on input) | Format byte, column, row, and the CP437 string terminated by one zero byte. An empty string has only the terminator after the location. |
| EOF (`0x0001`) | Empty final record. |

Every record is framed by a little-endian 16-bit opcode and 16-bit payload length. The supported grid bounds are 256 columns and 8,192 rows. The parser checks every framing boundary and accepts up to 16 MiB and 100,000 records per input.

The inspection commands list INTEGER, NUMBER, LABEL, and FORMULA records in physical file order, and count other records as skipped. NUMBER records and FORMULA caches retain their complete binary64 bit pattern, including signed zero and NaN payloads. In a FORMULA cache, `7FF0000000000000` and `FFF0000000000000` represent `ERR` and `NA` when no STRING record supplies the result. The `formulas` command reports the raw cache bits and original token bytes. The `cells` command shows a paired STRING value on the formula row with the same escaping as labels.

The Stage 2E writer stores a text formula cache with sentinel bits `7FF0000000000000` and writes its STRING record immediately after the FORMULA record. The reader pairs only an immediately adjacent STRING at the same column and row with exactly one final zero byte. It counts the STRING as a companion record in the skipped-record total. The stored text is visible when the worksheet opens, and supported formulas recalculate on edits or F9. Public WK1 readers identify `0x0033` as the string record, and Gnumeric checks a nonnumeric binary64 pattern before reading it. The `0x0021` writer profile is covered by synthetic tests and has no Lotus DOS reference verification. [Gnumeric record identifiers](https://github.com/GNOME/gnumeric/blob/master/plugins/lotus-123/lotus-types.h) · [Gnumeric formula cache reader](https://github.com/GNOME/gnumeric/blob/master/plugins/lotus-123/lotus.c)

Interactive import uses the last cell record at an address, CP437 text, and column widths and blank formats. Save writes the worksheet records in the table. Numeric formats include Fixed (`0x00`–`0x0F`), Currency (`0x20`–`0x2F`), Percent (`0x30`–`0x3F`), and General (`0x71`). New general-format labels use `0x75`. Save preserves unchanged format and label prefix bytes. Other metadata and later worksheet versions are outside this profile. [LibreOffice format and record comparison](https://github.com/LibreOffice/core/tree/master/sc/source/filter/lotus)

## Worksheet settings

`CALCMODE` (`0x0002`) has a one-byte payload. `0x00` selects Manual and `0xFF` selects Automatic. With Manual, import uses saved formula caches until explicit recalculation. The writer emits `CALCMODE` when Manual is selected. Automatic is the default when the record is absent.

`WINDOW1` (`0x0007`) has a 31-byte payload. Little-endian words at byte offsets 16 and 18 give the number of title columns and rows, and offsets 20 and 22 give their zero-based starting coordinates. The worksheet uses these title fields and skips out-of-grid settings. The writer emits `WINDOW1` when worksheet titles are set. Inspection counts both settings records as skipped. The 1984 format publication describes these layouts for the earlier WKS profile. Stage 4F applies them to WK1 and checks them with synthetic inputs. [Lotus worksheet file format, summary of record types](https://web.archive.org/web/20180130195323/http://www.schnarff.com:80/file-formats/lotus-1-2-3/WSFF2.TXT) · [WK1 record identifiers](https://github.com/SheetJS/sheetjs/blob/master/bits/41_lotus.js)

## Named ranges

The Stage 3E reader accepts the 24-byte NAME payload. It reads up to the first zero byte of the name field and normalizes accepted names to uppercase. The writer pads shorter names with zero bytes. Names use the ASCII identifier and macro forms documented for the editor. The last valid definition wins. Framed NAME records with an unsupported name, invalid length, or out-of-grid coordinates are ignored by the worksheet. Inspection continues to count NAME records among skipped records. [SheetJS WK1 record identifiers](https://github.com/SheetJS/sheetjs/blob/master/bits/41_lotus.js) · [LibreOffice NAME payload reader](https://github.com/LibreOffice/core/blob/master/sc/source/filter/lotus/op.cxx)

Named operands use ordinary absolute RPN cell or range tokens. An absolute token recovers a symbolic name when exactly one definition matches its endpoints and the token shape agrees with that definition. WK1 carries the coordinates in the token instead of the original spelling, so explicit absolute references may reopen as names and two aliases for the same range reopen as coordinates. Relative and mixed references keep their coordinates. A name deleted before save becomes an error operand in the file. [LibreOffice WK1 formula reader](https://github.com/LibreOffice/core/blob/master/sc/source/filter/lotus/lotform.cxx)

A worksheet macro persists as a NAME such as `\A` pointing at ordinary LABEL records. The workbook format has no Stage 3E record for an in-progress macro or for Query and Fill session settings. Interchange with the original DOS Release 2.3 application remains unverified. [Stage 3E replay coverage and limits](../TESTING.md#stage-3e-terminal-checks)

## Formula tokens

The interactive RPN codec uses `0x00` for binary64 constants, `0x05` for signed 16-bit integers, and `0x06` for zero-terminated CP437 strings. `0x01` encodes a cell address and `0x02` encodes consecutive range endpoints. Each address is a column word followed by a row word. Bit 15 selects signed offsets from the formula cell, while a clear bit 15 selects absolute zero-based coordinates. `0x03` terminates the formula and `0x04` groups an expression. [SheetJS WK1 comparison](https://github.com/SheetJS/sheetjs/blob/master/bits/41_lotus.js)

Unary minus uses `0x08` and unary plus uses `0x17`. The contiguous opcodes `0x09` through `0x13` encode `+`, `-`, `*`, `/`, `^`, `=`, `<>`, `<=`, `>=`, `<`, and `>` in that order. The codec handles `@NA`, `@ERR`, `@ABS`, `@INT`, `@IF`, `@ROUND`, and `@SUM` through `@MAX`. Aggregate opcodes carry an argument-count byte. [LibreOffice opcode table](https://github.com/LibreOffice/core/blob/master/sc/source/filter/lotus/lotform.cxx)

Stage 4F adds the following WK1 opcodes. Variable-arity functions carry one argument-count byte immediately after the opcode. `@INDEX` uses the three-argument WK1 encoding. The codec uses the clock opcode `0x37` for `@NOW`. The 1984 file format publication labels that opcode `@TODAY`, and the runtime follows the published description of `@NOW` with a fractional time. Native Release 2.3 interoperability for this mapping remains unverified. [Lotus worksheet file format, formula compiler opcode table](https://web.archive.org/web/20180130195323/http://www.schnarff.com:80/file-formats/lotus-1-2-3/WSFF2.TXT) · [LibreOffice WK1 opcode table](https://github.com/LibreOffice/core/blob/master/sc/source/filter/lotus/lotform.cxx) · [Lotus 1-2-3 Release 3 Reference Manual](https://archive.org/details/lotus-1-2-3-release-3-reference-manual-1989)

| Opcode | Function, in opcode order | Arity |
| --- | --- | --- |
| `0x23`–`0x25`, `0x27`–`0x29`, `0x2E` | `@SQRT`, `@LOG`, `@LN`, `@SIN`, `@COS`, `@TAN`, `@EXP` | 1 |
| `0x26`, `0x33`–`0x35`, `0x37` | `@PI`, `@FALSE`, `@TRUE`, `@RAND`, `@NOW` | 0 |
| `0x2F` | `@MOD` | 2 |
| `0x30`, `0x57`–`0x58` | `@CHOOSE`, `@VAR`, `@STD` | Variable |
| `0x31`–`0x32`, `0x44`–`0x45` | `@ISNA`, `@ISERR`, `@ISNUMBER`, `@ISSTRING` | 1 |
| `0x36`, `0x40` | `@DATE`, `@TIME` | 3 |
| `0x38`–`0x3A`, `0x77` | `@PMT`, `@PV`, `@FV`, `@SLN` | 3 |
| `0x3C`–`0x3E`, `0x41`–`0x43`, `0x4D` | `@DAY`, `@MONTH`, `@YEAR`, `@HOUR`, `@MINUTE`, `@SECOND`, `@DATEVALUE` | 1 |
| `0x55`, `0x5A`, `0x62` | `@VLOOKUP`, `@HLOOKUP`, `@INDEX` | 3 |
| `0x56`, `0x59` | `@NPV`, `@IRR` | 2 |
| `0x63`–`0x64` | `@COLS`, `@ROWS` | 1 |
| `0x78`–`0x79` | `@SYD`, `@DDB` | 4 |

Stage 2E encodes binary `&` as `0x16`. The public LibreOffice and Gnumeric WK1 tables assign that byte to logical NOT. Interoperability of this concatenation encoding with Lotus DOS remains unverified. String function opcodes are fixed-arity and follow the public tables below. `@IF` uses its existing opcode `0x3B` for numeric and text results. [LibreOffice opcode table](https://github.com/LibreOffice/core/blob/master/sc/source/filter/lotus/lotform.cxx) · [Gnumeric function table](https://github.com/GNOME/gnumeric/blob/master/plugins/lotus-123/lotus-formula.c)

| Opcode | Function | Arguments |
| --- | --- | ---: |
| `0x46` | `@LENGTH` | 1 |
| `0x47` | `@VALUE` | 1 |
| `0x48` | `@STRING` | 2 |
| `0x49` | `@MID` | 3 |
| `0x4C` | `@FIND` | 3 |
| `0x65` | `@REPEAT` | 2 |
| `0x66` | `@UPPER` | 1 |
| `0x67` | `@LOWER` | 1 |
| `0x68` | `@LEFT` | 2 |
| `0x69` | `@RIGHT` | 2 |
| `0x6B` | `@PROPER` | 1 |
| `0x6D` | `@TRIM` | 1 |
| `0x71` | `@EXACT` | 2 |

The worksheet recalculates decoded formulas in Automatic mode. An unsupported or malformed token stream retains its original bytes and cached value. If a copy shifts a reference outside the grid, the editor shows `#REF!` and the writer encodes the invalid operand as `@ERR`. Concatenation, repetition, and case transformations limit expanded results to 4,096 UTF-8 bytes in memory. Writing WK1 requires strings representable in CP437.

The version signature and format family are documented in the [file format identification rules](https://github.com/file/file/blob/master/magic/Magdir/msdos). The [Gnumeric Lotus record identifiers](https://github.com/GNOME/gnumeric/blob/master/plugins/lotus-123/lotus-types.h) and [import layout](https://github.com/GNOME/gnumeric/blob/master/plugins/lotus-123/lotus.c) provide comparison evidence for typed payload fields and label prefixes. The signature is shared by related worksheet variants, so use documented provenance to identify the generating product.
