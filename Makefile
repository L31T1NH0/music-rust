PREFIX ?= $(HOME)/.local

.PHONY: build test check install
build:
	cargo build --release --locked --bin music
test:
	cargo test --locked --workspace
check:
	cargo fmt --all -- --check
	cargo clippy --locked --workspace --all-targets -- -D warnings
install: build
	install -Dm755 target/release/music "$(DESTDIR)$(PREFIX)/bin/music"
