# AGENTS.md

Repository: `conao3/rust-mcp-touchstone` (crate `mcp-touchstone`).

## Checks

- Run `make check` (`cargo fmt --all -- --check`, `cargo clippy --locked --all-targets --all-features -- -D warnings`, `cargo test --locked`).
- Keep `.github/workflows/actions.lock` synchronized whenever `.github/workflows/*.yml` changes.
- Write only the current valid specification in docs and code (no change history or narrative).
