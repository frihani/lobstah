# AGENTS.md

## Purpose

Lobstah is a local daemon and CLI that runs many independent Claude Code tasks on one
machine. A terminal and a Telegram topic are peer control surfaces for the same task.
This repository is a from-scratch Rust rewrite. It is in early development: only
`lobstah --help` and `lobstah --version` work. Design decisions are in `docs/DESIGN.md`.

## Tech stack

Rust 2024 edition. The toolchain is pinned to 1.100.0 in `rust-toolchain.toml`. Cargo workspace
with five crates. No async runtime. `unsafe_code` is forbidden. The only dependency is `serde_json`, used by the acceptance suite.
Planned: `rustix`, `signal-hook`, `serde`, `serde_json`, `rusqlite` (bundled), `ureq` (rustls).
Add a crate only in the change that uses it. Cargo fails the build on an unused one.

## Build and test

```sh
make check      # fmt-check, lint, test, layers, no-mut (run before every commit)
make vuln       # cargo deny check, skipped when cargo-deny is not installed
make ci         # check, then vuln
make build      # release binary in target/release/
make install    # cargo install --locked --path crates/lobstah
LOBSTAH_BIN=<path to binary> make acceptance   # black-box suite, one test at a time
cargo run -p lobstah -- --version
```

## Crate map

Dependencies point one way: `lobstah-domain` <- `lobstah-app` <- `lobstah-adapters` <- `lobstah`.
Cargo rejects a use of a crate that is not a declared dependency, so the compiler enforces this.

| Crate | Role | State |
|---|---|---|
| `lobstah-domain` | Task identity and state rules. No dependencies. `no_std`, so no IO. | `task` lifecycle exists |
| `lobstah-app` | Use cases and the port traits that adapters implement. Depends on `lobstah-domain` only. | empty |
| `lobstah-adapters` | SQLite store, tmux, Claude launcher, Telegram, service text. | `service` exists, rest empty |
| `lobstah-acceptance` | Black-box suite. Runs any `lobstah` binary in a sandbox. Not part of the layers. See its README. | stage 1: daemon, CLI, socket |
| `lobstah` | Binary and surfaces: `daemon`, `rpc`, `cli`, `hooks`, `runtime`, plus `output` and `paths`. | `--help`, `--version`, `paths`, `output` |

Surface roles:

| Module | Role |
|---|---|
| `daemon` | Single writer of state. Owns the socket. |
| `rpc` | Local protocol between `cli` and `daemon`. |
| `cli` | Argument parsing. Holds no state. |
| `hooks` | Claude hook events. |
| `runtime` | The tmux-resident wrapper around `claude`. |
| `paths` | Config and state directories, socket path length check. |
| `output` | The only module that writes terminal text. |

`lobstah-domain` is `no_std`. The compiler rejects IO, the clock, the environment and threads there.
`make layers` checks what Cargo cannot. `lobstah-domain` has no dependencies, `lobstah-app` has only
`lobstah-domain`, and `lobstah-domain/src/lib.rs` keeps the `#![no_std]` line.

## Pattern catalog

| Pattern | Where | Rule |
|---|---|---|
| State machine as a pure function | `crates/lobstah-domain/src/task.rs`, `transition` | Returns `Result`. No IO. One test row per legal and illegal move. |
| Dependency lookup by closure | `crates/lobstah/src/paths.rs`, `Dirs::resolve` | Pass environment access in. Tests need no real environment. |
| Output through a handle | `crates/lobstah/src/output.rs`, `line` | Take `&mut impl Write`. Never print. |
| In-memory write target for tests | `crates/lobstah/src/output.rs`, `sink::Sink` | Implements `Write` for `&Sink`, so tests need no `mut`. |
| Pure text generation | `crates/lobstah-adapters/src/service.rs` | Build text from a spec struct. Tests assert on the text. |
| OS limit as a constant | `crates/lobstah/src/paths.rs`, `MAX_SOCKET_PATH` | One `cfg` per OS. The limit is tested at the edge and one byte over. |

Add a row when you add a pattern that others should copy.

## Conventions

- No `mut` bindings. Build a new value, use an iterator chain, or take `self` by value.
  `make no-mut` checks this. A rare exception needs `// no-mut: <reason>` on the same line or
  the line above. `&mut` in a signature is fine.
- No `unwrap`, `expect`, `panic!`, `todo!` or `dbg!` outside tests. No `println!` or `eprintln!`:
  write through `output`.
- Lint rules are in `docs/rust-guidelines.md`. `make lint` enforces them.
- Tests must not use the network, the real home directory, or a running tmux server.
- Prose: plain English, short sentences, American spelling.
- Details of each rule: `docs/rust-guidelines.md`.

## Non-obvious constraints

- Run the real interactive `claude` in tmux, never `claude -p`.
- Task lifecycle is independent of Claude session lifecycle. Only an explicit user action marks a
  task done. A crash, a Claude `Stop` or a tmux exit never does.
- Learn what Claude is doing from hook events. Never scrape terminal output.
- Resume with the exact stored session id, never `--continue`.
- Never kill a tmux runtime with work in flight during a shutdown or restart.
- The daemon listens only on an owner-only Unix socket. No network listener.
- A Unix socket path is limited to 103 bytes on macOS and 107 on Linux. Keep state paths short.
- Secrets such as a bot token live in their own `0600` file, never in the database or logs.
- The daemon is started by systemd, launchd or a tmux session. It does not detach itself.
