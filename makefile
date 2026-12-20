.PHONY: run build test lint fmt

run:
	cargo run -q

build:
	cargo build

test:
	cargo test

lint:
	cargo clippy --all-targets -- -D warnings

fmt:
	cargo fmt
