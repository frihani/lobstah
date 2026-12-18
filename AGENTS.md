# AGENTS.md

Rules for coding agents. For the design, read [ARCHITECTURE.md](ARCHITECTURE.md). For usage, read [README.md](README.md).

## Purpose

Lobstah is a local daemon and CLI that runs many independent Claude Code tasks on one machine.
A terminal and a Telegram topic are peer control surfaces for the same task.
Tasks live in SQLite. Each task runs Claude in a tmux session.

## Tech stack

Rust 2024 in a Cargo workspace, toolchain pinned in `rust-toolchain.toml`. No async runtime. `unsafe_code` is forbidden.
`rusqlite` is bundled, so a C compiler is required. Network code uses `ureq` and never calls a program such as `curl`.
Add a crate only in the change that uses it. Cargo fails the build on an unused one.

## Build and test

```sh
make check            # fmt-check, clippy, tests including lobstah-tidy (run before every commit)
make ci               # check, then cargo deny (skipped when cargo-deny is not installed)
make install          # cargo install --locked --force --path crates/lobstah
make e2e              # black-box suite, one test at a time
make e2e T=<test file name>   # one file of crates/lobstah-e2e/tests
```

## Crates

One crate per capability in `crates/`, with the binary in `crates/lobstah` (CLI, daemon and wiring). Modules stay near 400 lines.
`lobstah-core` holds the pure rules (`no_std`). `lobstah-tasks` holds the use cases and port traits.
Adapters: `lobstah-database`, `lobstah-tmux`, `lobstah-claude`, `lobstah-rpc`, `lobstah-telegram`.
`lobstah-delivery` and `lobstah-chat` are platform-neutral: no platform name in any item.
`crates/lobstah-tidy/tests/layers.rs` holds the allowed dependencies. A new package needs a row there.

## Conventions

- No `mut` bindings. `lobstah-tidy` checks this. A rare exception needs `// no-mut: <reason>` on the line or the line above.
- Lint rules are in `Cargo.toml` under `[workspace.lints]`. Write output through `output`, never print.
- Write transactions start IMMEDIATE through `write_tx` in `lobstah-database`. Clippy (`clippy.toml`) refuses the other transaction calls.
- Tests never use the network, the real home directory or a running tmux server. A test directory comes from `crate::testdir`.
- Test the tmux adapter through its pure argument builders. Every tmux call passes `-L <socket>`.
- Ids are newtypes. Parse once where text enters. A secret is a `Secret`, with no `Display` and a redacted `Debug`.
- Each error enum has `Display` and `Error` impls and a row in `crates/lobstah/tests/errors.rs`.
- Comments state the rule or the reason in one line. They do not cite private documents or history.

## Core invariants

- Run the real interactive `claude` in tmux, never `claude -p`. Learn its state from hook events, never from terminal output.
- Only an explicit user action marks a task done. A crash, a Claude `Stop` or a tmux exit never does.
- `lobstah hook` always exits 0. A broken daemon must never block Claude.
- The daemon is the single writer of state and listens only on an owner-only Unix socket.
- Never kill a tmux session with work in flight. Kill only by the exact stored session name.
- Secrets live in their own `0600` file, never in the database or logs. All text sent to Telegram passes redaction.

## Detailed guides

- [Behavior rules](docs/behavior.md): task, session, hook, daemon and Telegram rules. Read before changing any of them.
- [Pattern catalog](docs/patterns.md): patterns to copy, with file pointers.
