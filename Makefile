.PHONY: check fmt build test

check:
	cargo fmt --all -- --check
	cargo clippy --locked --all-targets --all-features -- -D warnings
	cargo test --locked

fmt:
	cargo fmt --all

build:
	cargo build --locked --release

test:
	cargo test --locked
