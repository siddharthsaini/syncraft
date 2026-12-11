## Summary
<!-- Brief description of the change (keep the PR title formatted as SC-<N>: <summary>). -->

## Verification
- [ ] `cargo fmt --all -- --check`
- [ ] `cargo clippy --workspace --all-targets -- -D warnings`
- [ ] `cargo test --workspace`

## Release / Security Notes
- [ ] No secrets or local artifacts included (`scripts/secret-scan.sh` / CI `gitleaks`)
- [ ] Version in `Cargo.toml` updated if preparing a release
