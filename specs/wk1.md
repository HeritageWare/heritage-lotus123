# Lotus WK1 cell records

The target is the DOS Lotus 1-2-3 Release 2.x WK1 layout with version word `0x0406`. Record inspection uses public format identification, import implementations, and independently authored fixtures.

| Record | Accepted payload |
| --- | --- |
| BOF (`0x0000`) | Exactly two bytes containing the little-endian version word `0x0406`. |
| DIMENSIONS (`0x0006`) | First column, first row, last column, last row as inclusive, zero-based little-endian 16-bit integers. An empty sheet uses `0xFFFF` in all four fields. |
| COLW1 (`0x0008`) | Zero-based column as a little-endian 16-bit integer, followed by the width in characters as one byte. |
| BLANK (`0x000C`) | Format byte, column, and row. Saves formatting for a cell with no content. |
| INTEGER (`0x000D`) | Format byte, zero-based column and row as little-endian 16-bit integers, and a signed little-endian 16-bit value. |
| NUMBER (`0x000E`) | Format byte, column, row, and eight little-endian IEEE 754 binary64 bytes. The payload is exactly 13 bytes. |
| LABEL (`0x000F`) | Format byte, column, row, one original label prefix byte, and label bytes ending in a zero byte. |
| FORMULA (`0x0010`) | Format byte, column, row, eight little-endian cached-result bytes, a little-endian 16-bit token length, and exactly that many token bytes. |
| EOF (`0x0001`) | Empty final record. |

Every record is framed by a little-endian 16-bit opcode and 16-bit payload length. The supported grid bounds are 256 columns and 8,192 rows. The parser checks every framing boundary and accepts up to 16 MiB and 100,000 records per input.

The inspection commands list INTEGER, NUMBER, LABEL, and FORMULA records in physical file order, and count other records as skipped. NUMBER records and FORMULA caches retain their complete binary64 bit pattern, including signed zero and NaN payloads. In a FORMULA cache, `7FF0000000000000` and `FFF0000000000000` represent `ERR` and `NA`. The `formulas` command reports the original token bytes.

Interactive import uses the last cell record at an address, CP437 text, and column widths and blank formats. Save writes the worksheet records in the table. Numeric formats include Fixed (`0x00`–`0x0F`), Currency (`0x20`–`0x2F`), Percent (`0x30`–`0x3F`), and General (`0x71`). New general-format labels use `0x75`. Save preserves unchanged format and label prefix bytes. Other metadata and later worksheet versions are outside this profile. [LibreOffice format and record comparison](https://github.com/LibreOffice/core/tree/master/sc/source/filter/lotus)

## Formula tokens

The interactive RPN codec uses `0x00` for binary64 constants, `0x05` for signed 16-bit integers, and `0x06` for zero-terminated CP437 strings. `0x01` encodes a cell address and `0x02` encodes consecutive range endpoints. Each address is a column word followed by a row word. Bit 15 selects signed offsets from the formula cell, while a clear bit 15 selects absolute zero-based coordinates. `0x03` terminates the formula and `0x04` groups an expression. [SheetJS WK1 comparison](https://github.com/SheetJS/sheetjs/blob/master/bits/41_lotus.js)

Unary minus uses `0x08` and unary plus uses `0x17`. The contiguous opcodes `0x09` through `0x13` encode `+`, `-`, `*`, `/`, `^`, `=`, `<>`, `<=`, `>=`, `<`, and `>` in that order. The codec handles `@NA`, `@ERR`, `@ABS`, `@INT`, `@IF`, `@ROUND`, and `@SUM` through `@MAX`. The five aggregate opcodes carry an argument-count byte. [LibreOffice opcode table](https://github.com/LibreOffice/core/blob/master/sc/source/filter/lotus/lotform.cxx)

The worksheet recalculates decoded formulas. An unsupported or malformed token stream retains its original bytes and cached value. If a copy shifts a reference outside the grid, the editor shows `#REF!` and the writer encodes the invalid operand as `@ERR`.

The version signature and format family are documented in the [file format identification rules](https://github.com/file/file/blob/master/magic/Magdir/msdos). The [Gnumeric Lotus record identifiers](https://github.com/GNOME/gnumeric/blob/master/plugins/lotus-123/lotus-types.h) and [import layout](https://github.com/GNOME/gnumeric/blob/master/plugins/lotus-123/lotus.c) provide comparison evidence for typed payload fields and label prefixes. The signature is shared by related worksheet variants, so use documented provenance to identify the generating product.
