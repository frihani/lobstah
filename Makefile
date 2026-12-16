.PHONY: acceptance acceptance-stage1 acceptance-stage2 acceptance-stage3 acceptance-stage4 acceptance-stage5 acceptance-stage6 acceptance-stage7 acceptance-stage8 acceptance-stage9 acceptance-stage10 acceptance-stage11 acceptance-stage12 acceptance-stage13 acceptance-stage14 acceptance-stage15 acceptance-stage16 acceptance-stage17 acceptance-stage18 acceptance-stage19 acceptance-stage20 acceptance-stage21 acceptance-stage22 acceptance-stage23 acceptance-stage24 acceptance-stage25 acceptance-stage26 acceptance-stage27 acceptance-stage28 acceptance-stage29 acceptance-stage30 acceptance-stage31 acceptance-stage32 acceptance-stage33 acceptance-stage34 acceptance-stage35 acceptance-stage36 acceptance-stage37 acceptance-stage38 acceptance-stage39 acceptance-stage40 acceptance-stage41 acceptance-stage42 acceptance-stage43 acceptance-stage44 acceptance-stage45 acceptance-stage46 acceptance-stage47 fmt fmt-check lint test layers no-mut tx-guard check vuln ci build install install-restart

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

tx-guard:
	@! grep -rnE 'unchecked_transaction\(|\.transaction\(\)' crates/*/src tools/*/src --include='*.rs' --exclude='tests*.rs' || { echo 'Write transactions must start IMMEDIATE: use write_tx in lobstah-database.' >&2; exit 1; }

check: fmt-check lint test layers no-mut tx-guard

vuln:
	@if command -v cargo-deny >/dev/null 2>&1; then cargo deny check; \
	else echo "vuln skipped: cargo-deny not installed (cargo install --locked cargo-deny)"; fi

ci: check vuln

build:
	cargo build --release --locked --workspace

install:
	cargo install --locked --force --path tools/lobstah

# Installs, then restarts the running daemon with the binary just installed.
install-restart: install
	"$${CARGO_HOME:-$$HOME/.cargo}/bin/lobstah" restart

# Set LOBSTAH_ACC_ORIGINAL=1 when LOBSTAH_BIN is the Go original. Case s07 expects the original behavior then.
acceptance:
	@test -n "$(LOBSTAH_BIN)" || { echo "acceptance: set LOBSTAH_BIN to the binary under test"; exit 1; }
	cargo test --locked --no-fail-fast -p lobstah-e2e -- --test-threads=1

acceptance-stage1:
	@test -n "$(LOBSTAH_BIN)" || { echo "acceptance-stage1: set LOBSTAH_BIN to the binary under test"; exit 1; }
	cargo test --locked -p lobstah-e2e --test guards --test acceptance -- --test-threads=1

acceptance-stage2:
	@test -n "$(LOBSTAH_BIN)" || { echo "acceptance-stage2: set LOBSTAH_BIN to the binary under test"; exit 1; }
	cargo test --locked -p lobstah-e2e --test guards --test acceptance --test tasks -- --test-threads=1

acceptance-stage3:
	@test -n "$(LOBSTAH_BIN)" || { echo "acceptance-stage3: set LOBSTAH_BIN to the binary under test"; exit 1; }
	cargo test --locked -p lobstah-e2e --test guards --test acceptance --test tasks --test settings -- --test-threads=1

acceptance-stage4:
	@test -n "$(LOBSTAH_BIN)" || { echo "acceptance-stage4: set LOBSTAH_BIN to the binary under test"; exit 1; }
	cargo test --locked -p lobstah-e2e --test guards --test acceptance --test tasks --test settings --test resume -- --test-threads=1

acceptance-stage5:
	@test -n "$(LOBSTAH_BIN)" || { echo "acceptance-stage5: set LOBSTAH_BIN to the binary under test"; exit 1; }
	cargo test --locked -p lobstah-e2e --test guards --test acceptance --test tasks --test settings --test resume --test recover -- --test-threads=1

acceptance-stage6:
	@test -n "$(LOBSTAH_BIN)" || { echo "acceptance-stage6: set LOBSTAH_BIN to the binary under test"; exit 1; }
	@test -n "$(LOBSTAH_ACC_GO_BIN)" || { echo "acceptance-stage6: set LOBSTAH_ACC_GO_BIN to the original binary"; exit 1; }
	cargo test --locked -p lobstah-e2e --test guards --test acceptance --test tasks --test settings --test resume --test recover -- --test-threads=1

# Stage 7 runs the stage 6 suites too, so it needs the original binary. The setup cases skip when LOBSTAH_ACC_ORIGINAL=1.
acceptance-stage7:
	@test -n "$(LOBSTAH_BIN)" || { echo "acceptance-stage7: set LOBSTAH_BIN to the binary under test"; exit 1; }
	@test -n "$(LOBSTAH_ACC_GO_BIN)" || { echo "acceptance-stage7: set LOBSTAH_ACC_GO_BIN to the original binary"; exit 1; }
	cargo test --locked -p lobstah-e2e --test guards --test acceptance --test tasks --test settings --test resume --test recover --test setup -- --test-threads=1

# Stage 8 runs the stage 7 suites too. The create cases skip when LOBSTAH_ACC_ORIGINAL=1, because the original has no --no-attach, --cwd or --json.
acceptance-stage8:
	@test -n "$(LOBSTAH_BIN)" || { echo "acceptance-stage8: set LOBSTAH_BIN to the binary under test"; exit 1; }
	@test -n "$(LOBSTAH_ACC_GO_BIN)" || { echo "acceptance-stage8: set LOBSTAH_ACC_GO_BIN to the original binary"; exit 1; }
	cargo test --locked -p lobstah-e2e --test guards --test acceptance --test tasks --test settings --test resume --test recover --test setup --test create -- --test-threads=1

# Stage 9 runs the stage 8 suites too. The tmuxconf cases skip when LOBSTAH_ACC_ORIGINAL=1, because the original has no such file or `--current` behavior to compare.
acceptance-stage9:
	@test -n "$(LOBSTAH_BIN)" || { echo "acceptance-stage9: set LOBSTAH_BIN to the binary under test"; exit 1; }
	@test -n "$(LOBSTAH_ACC_GO_BIN)" || { echo "acceptance-stage9: set LOBSTAH_ACC_GO_BIN to the original binary"; exit 1; }
	cargo test --locked -p lobstah-e2e --test guards --test acceptance --test tasks --test settings --test resume --test recover --test setup --test create --test tmuxconf -- --test-threads=1

# Stage 10 runs the stage 9 suites too. The doctor cases skip when LOBSTAH_ACC_ORIGINAL=1, because the original has no `doctor` like this one.
acceptance-stage10:
	@test -n "$(LOBSTAH_BIN)" || { echo "acceptance-stage10: set LOBSTAH_BIN to the binary under test"; exit 1; }
	@test -n "$(LOBSTAH_ACC_GO_BIN)" || { echo "acceptance-stage10: set LOBSTAH_ACC_GO_BIN to the original binary"; exit 1; }
	cargo test --locked -p lobstah-e2e --test guards --test acceptance --test tasks --test settings --test resume --test recover --test setup --test create --test tmuxconf --test doctor -- --test-threads=1

# Stage 11 runs the stage 10 suites too. The title cases skip when LOBSTAH_ACC_ORIGINAL=1, because the original titles tasks another way.
acceptance-stage11:
	@test -n "$(LOBSTAH_BIN)" || { echo "acceptance-stage11: set LOBSTAH_BIN to the binary under test"; exit 1; }
	@test -n "$(LOBSTAH_ACC_GO_BIN)" || { echo "acceptance-stage11: set LOBSTAH_ACC_GO_BIN to the original binary"; exit 1; }
	cargo test --locked -p lobstah-e2e --test guards --test acceptance --test tasks --test settings --test resume --test recover --test setup --test create --test tmuxconf --test doctor --test title -- --test-threads=1

# Stage 12 runs the stage 11 suites too. The folder cases skip when LOBSTAH_ACC_ORIGINAL=1, because the original plans folders another way.
acceptance-stage12:
	@test -n "$(LOBSTAH_BIN)" || { echo "acceptance-stage12: set LOBSTAH_BIN to the binary under test"; exit 1; }
	@test -n "$(LOBSTAH_ACC_GO_BIN)" || { echo "acceptance-stage12: set LOBSTAH_ACC_GO_BIN to the original binary"; exit 1; }
	cargo test --locked -p lobstah-e2e --test guards --test acceptance --test tasks --test settings --test resume --test recover --test setup --test create --test tmuxconf --test doctor --test title --test folders -- --test-threads=1

# Stage 13 runs the stage 12 suites too. The run cases skip when LOBSTAH_ACC_ORIGINAL=1, because the original has no `run --list`.
acceptance-stage13:
	@test -n "$(LOBSTAH_BIN)" || { echo "acceptance-stage13: set LOBSTAH_BIN to the binary under test"; exit 1; }
	@test -n "$(LOBSTAH_ACC_GO_BIN)" || { echo "acceptance-stage13: set LOBSTAH_ACC_GO_BIN to the original binary"; exit 1; }
	cargo test --locked -p lobstah-e2e --test guards --test acceptance --test tasks --test settings --test resume --test recover --test setup --test create --test tmuxconf --test doctor --test title --test folders --test run -- --test-threads=1

# Stage 14 runs the stage 13 suites too. The keep cases skip when LOBSTAH_ACC_ORIGINAL=1, because the original makes task folders another way.
acceptance-stage14:
	@test -n "$(LOBSTAH_BIN)" || { echo "acceptance-stage14: set LOBSTAH_BIN to the binary under test"; exit 1; }
	@test -n "$(LOBSTAH_ACC_GO_BIN)" || { echo "acceptance-stage14: set LOBSTAH_ACC_GO_BIN to the original binary"; exit 1; }
	cargo test --locked -p lobstah-e2e --test guards --test acceptance --test tasks --test settings --test resume --test recover --test setup --test create --test tmuxconf --test doctor --test title --test folders --test run --test keep -- --test-threads=1

# Stage 15 runs the stage 14 suites too. The send cases skip when LOBSTAH_ACC_ORIGINAL=1, because the original has no `run --pick` and its `run` executes a shell command.
acceptance-stage15:
	@test -n "$(LOBSTAH_BIN)" || { echo "acceptance-stage15: set LOBSTAH_BIN to the binary under test"; exit 1; }
	@test -n "$(LOBSTAH_ACC_GO_BIN)" || { echo "acceptance-stage15: set LOBSTAH_ACC_GO_BIN to the original binary"; exit 1; }
	cargo test --locked -p lobstah-e2e --test guards --test acceptance --test tasks --test settings --test resume --test recover --test setup --test create --test tmuxconf --test doctor --test title --test folders --test run --test keep --test runsend -- --test-threads=1

# Stage 16 runs the stage 15 suites too. The move cases skip when LOBSTAH_ACC_ORIGINAL=1, because the original moves folders by its own rules.
acceptance-stage16:
	@test -n "$(LOBSTAH_BIN)" || { echo "acceptance-stage16: set LOBSTAH_BIN to the binary under test"; exit 1; }
	@test -n "$(LOBSTAH_ACC_GO_BIN)" || { echo "acceptance-stage16: set LOBSTAH_ACC_GO_BIN to the original binary"; exit 1; }
	cargo test --locked -p lobstah-e2e --test guards --test acceptance --test tasks --test settings --test resume --test recover --test setup --test create --test tmuxconf --test doctor --test title --test folders --test run --test keep --test runsend --test moves -- --test-threads=1

# Stage 17 runs the stage 16 suites too. The stop and esc cases skip when LOBSTAH_ACC_ORIGINAL=1, because the original has other rules for both.
acceptance-stage17:
	@test -n "$(LOBSTAH_BIN)" || { echo "acceptance-stage17: set LOBSTAH_BIN to the binary under test"; exit 1; }
	@test -n "$(LOBSTAH_ACC_GO_BIN)" || { echo "acceptance-stage17: set LOBSTAH_ACC_GO_BIN to the original binary"; exit 1; }
	cargo test --locked -p lobstah-e2e --test guards --test acceptance --test tasks --test settings --test resume --test recover --test setup --test create --test tmuxconf --test doctor --test title --test folders --test run --test keep --test runsend --test moves --test stopesc -- --test-threads=1

# Stage 18 runs the stage 17 suites too. The sync cases skip when LOBSTAH_ACC_ORIGINAL=1, because the original has other texts and fields.
acceptance-stage18:
	@test -n "$(LOBSTAH_BIN)" || { echo "acceptance-stage18: set LOBSTAH_BIN to the binary under test"; exit 1; }
	@test -n "$(LOBSTAH_ACC_GO_BIN)" || { echo "acceptance-stage18: set LOBSTAH_ACC_GO_BIN to the original binary"; exit 1; }
	cargo test --locked -p lobstah-e2e --test guards --test acceptance --test tasks --test settings --test resume --test recover --test setup --test create --test tmuxconf --test doctor --test title --test folders --test run --test keep --test runsend --test moves --test stopesc --test sync -- --test-threads=1

# Stage 19 adds the delete cases. They skip when LOBSTAH_ACC_ORIGINAL=1: the original also deletes the folder.
acceptance-stage19:
	@test -n "$(LOBSTAH_BIN)" || { echo "acceptance-stage19: set LOBSTAH_BIN to the binary under test"; exit 1; }
	@test -n "$(LOBSTAH_ACC_GO_BIN)" || { echo "acceptance-stage19: set LOBSTAH_ACC_GO_BIN to the original binary"; exit 1; }
	cargo test --locked -p lobstah-e2e --test guards --test acceptance --test tasks --test settings --test resume --test recover --test setup --test create --test tmuxconf --test doctor --test title --test folders --test run --test keep --test runsend --test moves --test stopesc --test sync --test delete -- --test-threads=1

# Stage 20 adds the purge cases. They skip when LOBSTAH_ACC_ORIGINAL=1: the original also handles topics and removes folders.
acceptance-stage20:
	@test -n "$(LOBSTAH_BIN)" || { echo "acceptance-stage20: set LOBSTAH_BIN to the binary under test"; exit 1; }
	@test -n "$(LOBSTAH_ACC_GO_BIN)" || { echo "acceptance-stage20: set LOBSTAH_ACC_GO_BIN to the original binary"; exit 1; }
	cargo test --locked -p lobstah-e2e --test guards --test acceptance --test tasks --test settings --test resume --test recover --test setup --test create --test tmuxconf --test doctor --test title --test folders --test run --test keep --test runsend --test moves --test stopesc --test sync --test delete --test purge -- --test-threads=1

acceptance-stage21:
	@test -n "$(LOBSTAH_BIN)" || { echo "acceptance-stage21: set LOBSTAH_BIN to the binary under test"; exit 1; }
	@test -n "$(LOBSTAH_ACC_GO_BIN)" || { echo "acceptance-stage21: set LOBSTAH_ACC_GO_BIN to the original binary"; exit 1; }
	cargo test --locked -p lobstah-e2e --test guards --test acceptance --test tasks --test settings --test resume --test recover --test setup --test create --test tmuxconf --test doctor --test title --test folders --test run --test keep --test runsend --test moves --test stopesc --test sync --test delete --test purge --test turns -- --test-threads=1

acceptance-stage22:
	@test -n "$(LOBSTAH_BIN)" || { echo "acceptance-stage22: set LOBSTAH_BIN to the binary under test"; exit 1; }
	@test -n "$(LOBSTAH_ACC_GO_BIN)" || { echo "acceptance-stage22: set LOBSTAH_ACC_GO_BIN to the original binary"; exit 1; }
	cargo test --locked -p lobstah-e2e --test guards --test acceptance --test tasks --test settings --test resume --test recover --test setup --test create --test tmuxconf --test doctor --test title --test folders --test run --test keep --test runsend --test moves --test stopesc --test sync --test delete --test purge --test turns --test search --test search2 --test find -- --test-threads=1

acceptance-stage23:
	@test -n "$(LOBSTAH_BIN)" || { echo "acceptance-stage23: set LOBSTAH_BIN to the binary under test"; exit 1; }
	@test -n "$(LOBSTAH_ACC_GO_BIN)" || { echo "acceptance-stage23: set LOBSTAH_ACC_GO_BIN to the original binary"; exit 1; }
	cargo test --locked -p lobstah-e2e --test guards --test acceptance --test tasks --test settings --test resume --test recover --test setup --test create --test tmuxconf --test doctor --test title --test folders --test run --test keep --test runsend --test moves --test stopesc --test sync --test delete --test purge --test turns --test search --test search2 --test find --test reminders --test reminders2 -- --test-threads=1

acceptance-stage24:
	@test -n "$(LOBSTAH_BIN)" || { echo "acceptance-stage24: set LOBSTAH_BIN to the binary under test"; exit 1; }
	@test -n "$(LOBSTAH_ACC_GO_BIN)" || { echo "acceptance-stage24: set LOBSTAH_ACC_GO_BIN to the original binary"; exit 1; }
	cargo test --locked -p lobstah-e2e --test guards --test acceptance --test tasks --test settings --test resume --test recover --test setup --test create --test tmuxconf --test doctor --test title --test folders --test run --test keep --test runsend --test moves --test stopesc --test sync --test delete --test purge --test turns --test search --test search2 --test find --test reminders --test reminders2 --test input -- --test-threads=1

acceptance-stage25:
	@test -n "$(LOBSTAH_BIN)" || { echo "acceptance-stage25: set LOBSTAH_BIN to the binary under test"; exit 1; }
	@test -n "$(LOBSTAH_ACC_GO_BIN)" || { echo "acceptance-stage25: set LOBSTAH_ACC_GO_BIN to the original binary"; exit 1; }
	cargo test --locked -p lobstah-e2e --test guards --test acceptance --test tasks --test settings --test resume --test recover --test setup --test create --test tmuxconf --test doctor --test title --test folders --test run --test keep --test runsend --test moves --test stopesc --test sync --test delete --test purge --test turns --test search --test search2 --test find --test reminders --test reminders2 --test input --test firing -- --test-threads=1

acceptance-stage26:
	@test -n "$(LOBSTAH_BIN)" || { echo "acceptance-stage26: set LOBSTAH_BIN to the binary under test"; exit 1; }
	@test -n "$(LOBSTAH_ACC_GO_BIN)" || { echo "acceptance-stage26: set LOBSTAH_ACC_GO_BIN to the original binary"; exit 1; }
	cargo test --locked -p lobstah-e2e --test guards --test acceptance --test tasks --test settings --test resume --test recover --test setup --test create --test tmuxconf --test doctor --test title --test folders --test run --test keep --test runsend --test moves --test stopesc --test sync --test delete --test purge --test turns --test search --test search2 --test find --test reminders --test reminders2 --test input --test firing --test idle -- --test-threads=1

acceptance-stage27:
	@test -n "$(LOBSTAH_BIN)" || { echo "acceptance-stage27: set LOBSTAH_BIN to the binary under test"; exit 1; }
	@test -n "$(LOBSTAH_ACC_GO_BIN)" || { echo "acceptance-stage27: set LOBSTAH_ACC_GO_BIN to the original binary"; exit 1; }
	cargo test --locked -p lobstah-e2e --test guards --test acceptance --test tasks --test settings --test resume --test recover --test setup --test create --test tmuxconf --test doctor --test title --test folders --test run --test keep --test runsend --test moves --test stopesc --test sync --test delete --test purge --test turns --test search --test search2 --test find --test reminders --test reminders2 --test input --test firing --test idle --test telegram -- --test-threads=1

acceptance-stage28:
	@test -n "$(LOBSTAH_BIN)" || { echo "acceptance-stage28: set LOBSTAH_BIN to the binary under test"; exit 1; }
	@test -n "$(LOBSTAH_ACC_GO_BIN)" || { echo "acceptance-stage28: set LOBSTAH_ACC_GO_BIN to the original binary"; exit 1; }
	cargo test --locked -p lobstah-e2e --test guards --test acceptance --test tasks --test settings --test resume --test recover --test setup --test create --test tmuxconf --test doctor --test title --test folders --test run --test keep --test runsend --test moves --test stopesc --test sync --test delete --test purge --test turns --test search --test search2 --test find --test reminders --test reminders2 --test input --test firing --test idle --test telegram --test telegram2 -- --test-threads=1

acceptance-stage29:
	@test -n "$(LOBSTAH_BIN)" || { echo "acceptance-stage29: set LOBSTAH_BIN to the binary under test"; exit 1; }
	@test -n "$(LOBSTAH_ACC_GO_BIN)" || { echo "acceptance-stage29: set LOBSTAH_ACC_GO_BIN to the original binary"; exit 1; }
	cargo test --locked -p lobstah-e2e --test guards --test acceptance --test tasks --test settings --test resume --test recover --test setup --test create --test tmuxconf --test doctor --test title --test folders --test run --test keep --test runsend --test moves --test stopesc --test sync --test delete --test purge --test turns --test search --test search2 --test find --test reminders --test reminders2 --test input --test firing --test idle --test telegram --test telegram2 --test telegram3 --test telegram3b --test telegram4 --test telegram4b --test telegram5 --test telegram6 --test telegram6b --test telegram7 -- --test-threads=1

acceptance-stage30:
	@test -n "$(LOBSTAH_BIN)" || { echo "acceptance-stage30: set LOBSTAH_BIN to the binary under test"; exit 1; }
	cargo test --locked -p lobstah-e2e --test telegram4 --test telegram4b -- --test-threads=1

acceptance-stage31:
	@test -n "$(LOBSTAH_BIN)" || { echo "acceptance-stage31: set LOBSTAH_BIN to the binary under test"; exit 1; }
	cargo test --locked -p lobstah-e2e --test telegram5 -- --test-threads=1

acceptance-stage32:
	@test -n "$(LOBSTAH_BIN)" || { echo "acceptance-stage32: set LOBSTAH_BIN to the binary under test"; exit 1; }
	cargo test --locked -p lobstah-e2e --test telegram6 --test telegram6b --test telegram7 -- --test-threads=1

acceptance-stage33:
	@test -n "$(LOBSTAH_BIN)" || { echo "acceptance-stage33: set LOBSTAH_BIN to the binary under test"; exit 1; }
	cargo test --locked -p lobstah-e2e --test telegram8 --test telegram8b --test telegram8c -- --test-threads=1

acceptance-stage34:
	@test -n "$(LOBSTAH_BIN)" || { echo "acceptance-stage34: set LOBSTAH_BIN to the binary under test"; exit 1; }
	cargo test --locked -p lobstah-e2e --test telegram9 -- --test-threads=1

acceptance-stage35:
	@test -n "$(LOBSTAH_BIN)" || { echo "acceptance-stage35: set LOBSTAH_BIN to the binary under test"; exit 1; }
	cargo test --locked -p lobstah-e2e --test telegram10 -- --test-threads=1

acceptance-stage36:
	@test -n "$(LOBSTAH_BIN)" || { echo "acceptance-stage36: set LOBSTAH_BIN to the binary under test"; exit 1; }
	cargo test --locked -p lobstah-e2e --test telegram11 --test telegram11b -- --test-threads=1

acceptance-stage37:
	@test -n "$(LOBSTAH_BIN)" || { echo "acceptance-stage37: set LOBSTAH_BIN to the binary under test"; exit 1; }
	cargo test --locked -p lobstah-e2e --test telegram12 --test telegram12b -- --test-threads=1

acceptance-stage38:
	@test -n "$(LOBSTAH_BIN)" || { echo "acceptance-stage38: set LOBSTAH_BIN to the binary under test"; exit 1; }
	cargo test --locked -p lobstah-e2e --test telegram13 -- --test-threads=1

acceptance-stage39:
	@test -n "$(LOBSTAH_BIN)" || { echo "acceptance-stage39: set LOBSTAH_BIN to the binary under test"; exit 1; }
	cargo test --locked -p lobstah-e2e --test telegram14 -- --test-threads=1

acceptance-stage40:
	@test -n "$(LOBSTAH_BIN)" || { echo "acceptance-stage40: set LOBSTAH_BIN to the binary under test"; exit 1; }
	cargo test --locked -p lobstah-e2e --test telegram15 -- --test-threads=1

acceptance-stage41:
	@test -n "$(LOBSTAH_BIN)" || { echo "acceptance-stage41: set LOBSTAH_BIN to the binary under test"; exit 1; }
	cargo test --locked -p lobstah-e2e --test telegram16 -- --test-threads=1

acceptance-stage42:
	@test -n "$(LOBSTAH_BIN)" || { echo "acceptance-stage42: set LOBSTAH_BIN to the binary under test"; exit 1; }
	cargo test --locked -p lobstah-e2e --test telegram17 -- --test-threads=1

acceptance-stage43:
	@test -n "$(LOBSTAH_BIN)" || { echo "acceptance-stage43: set LOBSTAH_BIN to the binary under test"; exit 1; }
	cargo test --locked -p lobstah-e2e --test telegram18 --test telegram18b -- --test-threads=1

acceptance-stage44:
	@test -n "$(LOBSTAH_BIN)" || { echo "acceptance-stage44: set LOBSTAH_BIN to the binary under test"; exit 1; }
	cargo test --locked -p lobstah-e2e --test telegram19 -- --test-threads=1

acceptance-stage45:
	@test -n "$(LOBSTAH_BIN)" || { echo "acceptance-stage45: set LOBSTAH_BIN to the binary under test"; exit 1; }
	cargo test --locked -p lobstah-e2e --test telegram20 -- --test-threads=1


acceptance-stage46:
	@test -n "$(LOBSTAH_BIN)" || { echo "acceptance-stage46: set LOBSTAH_BIN to the binary under test"; exit 1; }
	cargo test --locked -p lobstah-e2e --test telegram21 --test telegram21b -- --test-threads=1


acceptance-stage47:
	@test -n "$(LOBSTAH_BIN)" || { echo "acceptance-stage47: set LOBSTAH_BIN to the binary under test"; exit 1; }
	cargo test --locked -p lobstah-e2e --test telegram22 -- --test-threads=1
