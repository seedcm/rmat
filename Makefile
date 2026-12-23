.PHONY: build release test fmt lint check install uninstall clean demo

BIN := mt
PREFIX ?= $(HOME)/.local
BINDIR ?= $(PREFIX)/bin

build:
	cargo build

release:
	cargo build --release

test:
	cargo test

fmt:
	cargo fmt

lint:
	cargo clippy --all-targets -- -D warnings

check: fmt lint test

install: release
	install -Dm755 target/release/$(BIN) $(BINDIR)/$(BIN)
	@echo "installed: $(BINDIR)/$(BIN)"

uninstall:
	rm -f $(BINDIR)/$(BIN)

demo:
	python3 scripts/demo-mock.py --port 18082

clean:
	cargo clean
