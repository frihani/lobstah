.PHONY: acceptance acceptance-stage1 acceptance-stage2 acceptance-stage3 fmt fmt-check lint test layers no-mut check vuln ci build install

fmt:
	cargo fmt --all

fmt-check:
	cargo fmt --all -- --check

lint:
	cargo clippy --locked --workspace --all-targets -- -D warnings

test:
	cargo test --locked --workspace

layers:
	./scripts/domain-rules.sh

no-mut:
	./scripts/no-mut.sh

check: fmt-check lint test layers no-mut

vuln:
	@if command -v cargo-deny >/dev/null 2>&1; then cargo deny check; \
	else echo "vuln skipped: cargo-deny not installed (cargo install --locked cargo-deny)"; fi

ci: check vuln

build:
	cargo build --release --locked --workspace

install:
	cargo install --locked --path crates/lobstah

# Set LOBSTAH_ACC_ORIGINAL=1 when LOBSTAH_BIN is the Go original. Case s07 expects the original behavior then.
acceptance:
	@test -n "$(LOBSTAH_BIN)" || { echo "acceptance: set LOBSTAH_BIN to the binary under test"; exit 1; }
	cargo test --locked -p lobstah-acceptance -- --test-threads=1

acceptance-stage1:
	@test -n "$(LOBSTAH_BIN)" || { echo "acceptance-stage1: set LOBSTAH_BIN to the binary under test"; exit 1; }
	cargo test --locked -p lobstah-acceptance --test guards --test acceptance -- --test-threads=1

acceptance-stage2:
	@test -n "$(LOBSTAH_BIN)" || { echo "acceptance-stage2: set LOBSTAH_BIN to the binary under test"; exit 1; }
	cargo test --locked -p lobstah-acceptance --test guards --test acceptance --test tasks -- --test-threads=1

acceptance-stage3:
	@test -n "$(LOBSTAH_BIN)" || { echo "acceptance-stage3: set LOBSTAH_BIN to the binary under test"; exit 1; }
	cargo test --locked -p lobstah-acceptance --test guards --test acceptance --test tasks --test settings -- --test-threads=1
