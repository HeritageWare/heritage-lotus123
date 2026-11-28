# Lotus WK1 cell records

The target is the DOS Lotus 1-2-3 Release 2.x WK1 layout with version word `0x0406`. Record inspection uses public format identification, import implementations, and independently authored fixtures.

| Record | Accepted payload |
| --- | --- |
| BOF (`0x0000`) | Exactly two bytes containing the little-endian version word `0x0406`. |
| INTEGER (`0x000D`) | Format byte, zero-based column and row as little-endian 16-bit integers, and a signed little-endian 16-bit value. |
| NUMBER (`0x000E`) | Format byte, column, row, and eight little-endian IEEE 754 binary64 bytes. The payload is exactly 13 bytes. |
| LABEL (`0x000F`) | Format byte, column, row, one original label prefix byte, and label bytes ending in a zero byte. |
| FORMULA (`0x0010`) | Format byte, column, row, eight little-endian cached-result bytes, a little-endian 16-bit token length, and exactly that many token bytes. |
| EOF (`0x0001`) | Empty final record. |

Every record is framed by a little-endian 16-bit opcode and 16-bit payload length. The supported grid bounds are 256 columns and 8,192 rows. The parser checks every framing boundary and accepts up to 16 MiB and 100,000 records per input.

The reader preserves format and prefix bytes, then lists supported records in physical file order. NUMBER records and FORMULA caches retain their complete binary64 bit pattern, including signed zero and NaN payloads. In a FORMULA cache, the exact bit patterns `7FF0000000000000` and `FFF0000000000000` represent `ERR` and `NA`, respectively. The token stream is exposed as opaque bytes. Token interpretation and formula evaluation require separate work.

Unknown records are counted in `skipped-records`. This includes ordinary metadata and cell families that require further implementation. Code-page decoding, style interpretation, duplicate-cell resolution, writes, and later worksheet versions remain open.

The version signature and format family are documented in the [file format identification rules](https://github.com/file/file/blob/master/magic/Magdir/msdos). The [Gnumeric Lotus record identifiers](https://github.com/GNOME/gnumeric/blob/master/plugins/lotus-123/lotus-types.h) and [import layout](https://github.com/GNOME/gnumeric/blob/master/plugins/lotus-123/lotus.c) provide comparison evidence for typed payload fields and label prefixes. The signature is shared by related worksheet variants, so use documented provenance to identify the generating product.
