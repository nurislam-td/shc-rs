.PHONY: run build install test lint fmt

run:
	cargo run -q

build:
	cargo build

install:
	cargo install --path . --locked

test:
	cargo test

lint:
	cargo clippy --all-targets -- -D warnings

fmt:
	cargo fmt
