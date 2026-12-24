.PHONY: build release test fmt lint check install uninstall clean demo

BIN := rmat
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
	install -Dm755 target/release/rmat-demo $(BINDIR)/rmat-demo
	@echo "installed: $(BINDIR)/$(BIN) (+ rmat-demo)"

uninstall:
	rm -f $(BINDIR)/$(BIN) $(BINDIR)/rmat-demo

demo:
	cargo run --bin rmat-demo -- --port 18082

clean:
	cargo clean
