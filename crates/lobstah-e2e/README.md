# lobstah-e2e

A black-box suite. It starts a `lobstah` binary as a separate process and checks what a user sees.
It never links the code under test. It talks to the binary through the CLI, the hooks and the socket.

## Run it

```sh
make e2e                  # build the debug binary, then run every test file
make e2e T=telegram_plan  # run one test file (the name of a file in tests/, without .rs)
```

`make acceptance` is an alias of `make e2e`.
`make e2e` builds `lobstah` and points `LOBSTAH_BIN` at it. Set `LOBSTAH_BIN` to test another build.
Without `LOBSTAH_BIN`, every test returns early with a `skipped` line and only `tests/guards.rs` runs.
A full run takes several minutes, because the tests run one at a time.

`LOBSTAH_ACC_DIR` picks where sandboxes go. The default is a directory under the cargo target directory.
Keep the path short. A Unix socket path has a length limit, and the suite refuses one over 100 bytes.

## Sandbox rules

The suite can run on a machine that has a live daemon. These rules protect it.

1. Only three places start a process: `Sandbox::spawn_with` for a lobstah binary, `tmux_run` for tmux, and `/bin/kill` to stop the daemon.
2. The spawn function clears the environment and sets a fixed list of variables (`ENV_KEYS`).
3. Each test gets a fresh sandbox directory. HOME, the config, state, workspace and tmux directories and the socket sit inside it.
4. PATH holds one directory with links to `tmux` and `git`. It has no `systemctl`, `launchctl`, `claude` or `lobstah`.
5. Telegram is off unless a test points the daemon at a fake Bot API on loopback. The tmux socket name is unique.
6. The harness refuses a base directory that is `/`, the real home, `/tmp` and its kin, or a real lobstah state or config directory.
7. The daemon starts first. Before each CLI call the harness pings it and refuses the call if it does not answer.
8. `Sandbox::cli` refuses `setup`, `restart`, `doctor`, `lead`, `run` and `ensure`. A dedicated helper runs each of those, with its own checks.
9. A guard value stops the daemon and the tmux server when the test ends, even after a failure. Then the sandbox is removed.

`tmux_run` takes a private socket named `acc-<sandbox name>` and a small closed list of subcommands.
`tmux_check` holds the checks as a pure function, and `tests/guards.rs` asserts each refusal. Guard tests need no binary.

A test run killed hard can leave a daemon and a sandbox directory behind.
Find the daemon with `ps -eo pid,args | grep <base directory>`, stop it with `kill <pid>`, then delete the directory.

## Fakes

- Fake `claude`: `Sandbox::install_fake_claude` writes a shell script that logs its arguments and waits for stdin to close. `Sandbox::hook` sends hook JSON. Tests read the session id from the log.
- `ExitingFake`: a variant that exits with a chosen code once the test creates a marker file.
- `FakeBot`: a fake Telegram Bot API on loopback. It records calls and plays scripted replies.
- Fake service manager: `Sandbox::setup` runs `setup` against a service directory inside the sandbox.

## Layout

- `src/`: the harness. `sandbox.rs` (sandbox, environment, spawn, `cli`), `tmux.rs`, `daemon.rs`, `rpc.rs`, `fake.rs`, `fake_bot.rs`, `service.rs` and one small file per special CLI helper.
- `tests/guards.rs`: guard tests for the harness rules.
- `tests/common/mod.rs`: shared test helpers.
- `tests/<feature>.rs`: one file per feature, for example `create.rs`, `resume.rs`, `purge.rs` and `telegram_plan.rs`.

## Add a test

1. Pick the feature file in `tests/`, or add `tests/<feature>.rs`. Name it for the feature, not for a build step.
2. Start with `let Some(bin) = common::bin() else { return };`, then `common::sandbox(&bin)` and `common::started(&sb)`.
3. Drive the binary through `sb.cli`, `sb.rpc` and `sb.hook`. Never run a lobstah binary or tmux by hand.
4. Keep tokens, texts and secrets made-up. Keep every path inside the sandbox.
5. Run `make e2e T=<file>`, then `make check`.
