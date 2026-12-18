.PHONY: e2e acceptance fmt fmt-check lint test check vuln ci build install install-restart

fmt:
	cargo fmt --all

fmt-check:
	cargo fmt --all -- --check

lint:
	cargo clippy --locked --workspace --all-targets -- -D warnings

test:
	cargo test --locked --workspace

check: fmt-check lint test

vuln:
	@if command -v cargo-deny >/dev/null 2>&1; then cargo deny check; \
	else echo "vuln skipped: cargo-deny not installed (cargo install --locked cargo-deny)"; fi

ci: check vuln

build:
	cargo build --release --locked --workspace

install:
	cargo install --locked --force --path crates/lobstah

# Installs, then restarts the running daemon with the binary just installed.
install-restart: install
	"$${CARGO_HOME:-$$HOME/.cargo}/bin/lobstah" restart

# Black-box suite. `make e2e` runs every file, `make e2e T=<test file name>` runs one.
# LOBSTAH_BIN defaults to the debug build in the target directory.
e2e: export LOBSTAH_BIN ?= $(or $(CARGO_TARGET_DIR),$(CURDIR)/target)/debug/lobstah
e2e:
	cargo build --locked -p lobstah
	cargo test --locked --no-fail-fast -p lobstah-e2e $(if $(T),--test $(T),) -- --test-threads=1

acceptance: e2e
