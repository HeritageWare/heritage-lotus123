# Testing

Run from the repository root with the pinned Rust toolchain.

```sh
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
```

The tests exercise bounded record parsing, unsupported versions, integer signs, floating-point bit preservation and invalid NUMBER lengths, formula cache bits and token framing, exact `ERR` and `NA` cache classification, label prefix and byte preservation, and CLI output. [Fixture provenance](fixtures/README.md)

The automated evidence is specification-derived for the on-disk layout and implementation-only for CLI and malformed-input behavior. Selected formula cache cases, including exact `ERR` and `NA` classification, also have reference comparisons for the DOS Release 2.x WK1 profile. Follow the [Foundation conformance and CI plan](https://github.com/heritageware/foundation/blob/main/CONFORMANCE.md) when adding reference runs.
