# HeritageWare Lotus 1-2-3

Independent tooling for historical Lotus 1-2-3 worksheet formats and workflows.

The executable inspects WK1 version `0x0406` and lists integer, floating-point number, and label cell records. It is a read-only slice for the DOS Release 2.x worksheet family, supported by public format evidence and synthetic tests. Validation against a chosen original release remains pending. [WK1 profile](specs/wk1.md)

## Quick start

Install [rustup](https://rustup.rs/), then run from the repository root. The toolchain is pinned to Rust 1.99.1.

```sh
cargo run --locked -- wk1 inspect fixtures/demo.wk1
cargo run --locked -- wk1 cells fixtures/demo.wk1
cargo test --locked
```

`inspect` gives the version and counts for framed records, unsupported records, and listed cells. `cells` prints tab-separated rows with one-based coordinates, original format and label prefix bytes in hexadecimal, and the stored value. Floating-point numbers use Rust's floating-point text representation. The Rust reader also exposes their original bits. Label output preserves printable ASCII, doubles backslashes, and escapes other bytes as `\xNN`.

Calculation, macros, historical keyboard workflows, and workbook editing remain separate milestones. This implementation has no dependency on the xBase runtime.

This project is independent of the original vendors. Product names identify historical compatibility targets. See the [Foundation roadmap](https://github.com/heritageware/foundation/blob/main/ROADMAP.md) and the [compatibility policy](https://github.com/heritageware/foundation/blob/main/COMPATIBILITY.md).

## License

Original source code, build configuration, and executable examples are licensed under [Apache-2.0](LICENSE). Original prose documentation is licensed under [CC BY 4.0](LICENSE-DOCS). Third-party material retains its own terms.
