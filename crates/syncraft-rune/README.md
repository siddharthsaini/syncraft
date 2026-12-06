# syncraft-rune

Experimental Syncraft frontend built with [Rune](https://github.com/anomalyco/rune).

The primary client is `crates/syncraft-app` (GPUI Fast). This crate is kept for comparison and as a
fallback while the GPUI client is evaluated. It has its own Cargo workspace because Rune requires
specific `[patch.crates-io]` entries that must not affect the primary UI.

```sh
cargo run --manifest-path crates/syncraft-rune/Cargo.toml
```

Headless screenshots:

```sh
scripts/render-rune-screens.sh
```
