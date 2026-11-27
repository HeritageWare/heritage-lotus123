# Testing

Run from the repository root with the pinned Rust toolchain.

```sh
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
```

The tests exercise bounded record parsing, unsupported versions, integer signs, floating-point bit preservation and invalid NUMBER lengths, label prefix and byte preservation, and CLI output. [Fixture provenance](fixtures/README.md)

The evidence is specification-derived for the on-disk layout and implementation-only for CLI and malformed-input behavior. An original Lotus executable is still needed for reference verification. Follow the [Foundation conformance and CI plan](https://github.com/heritageware/foundation/blob/main/CONFORMANCE.md) when adding reference runs.
