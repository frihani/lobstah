# AGENTS.md

Rules for coding agents. For the design, read [ARCHITECTURE.md](ARCHITECTURE.md). For usage, read [README.md](README.md).

## Purpose

Lobstah is a local daemon and CLI that runs many independent Claude Code tasks on one machine.
A terminal and a Telegram topic are peer control surfaces for the same task.
Tasks live in SQLite. Each task runs Claude in a tmux session.

## Tech stack

Rust 2024 edition. The toolchain is pinned in `rust-toolchain.toml`. Cargo workspace. No async runtime.
`unsafe_code` is forbidden. Dependencies in use: `rustix`, `signal-hook`, `serde`, `serde_json`, `clap` (derive),
`rusqlite` (bundled, so a C compiler is required), `uuid` (v4) and `ureq` (blocking, rustls with `ring`).
Network code never calls a system program such as `curl`.
Add a crate only in the change that uses it. Cargo fails the build on an unused one.

## Build and test

```sh
make check            # fmt-check, lint, test, layers, no-mut, tx-guard (run before every commit)
make vuln             # cargo deny check, skipped when cargo-deny is not installed
make ci               # check, then vuln
make build            # release binary in target/release/
make install          # cargo install --locked --force --path tools/lobstah
make e2e              # black-box suite, one test at a time
make e2e T=<test file name>   # one file of crates/lobstah-e2e/tests
cargo run -p lobstah -- --version
```

## Crates

One library crate per capability in `crates/`, thin tools in `tools/`. Modules stay near 400 lines.

- `lobstah-core`: task identity and state rules, config parser, neutral chat rules. `no_std`, no dependencies.
- `lobstah-tasks`: use cases and port traits (`Tasks`, `TaskStore`, `ChannelStore`).
- `lobstah-database`: SQLite store and the in-memory store for tests.
- `lobstah-tmux`: the tmux adapter.
- `lobstah-rpc`: socket frames, error codes, request parsing, the client `call`.
- `lobstah-claude`: Claude settings file, hook command, session wrapper.
- `lobstah-delivery`: the neutral `Channel` and `Inbound` traits. No platform name in any item.
- `lobstah-telegram`: the Telegram Bot API adapter. It implements the delivery traits.
- `lobstah-chat`: cards, commands, mirror, sweeps and the sender and poll loops, over the delivery traits.
- `lobstah-import`: one-time import of the database of the earlier Go version.
- `lobstah-e2e`: black-box suite that runs any `lobstah` binary in a sandbox. See its README.
- `lobstah` (`tools/lobstah`): the binary. CLI, daemon and wiring. It uses all of them.

Allowed dependencies. `make layers` checks them and Cargo rejects an undeclared one.

- `lobstah-core`, `lobstah-rpc`, `lobstah-e2e`: none.
- `lobstah-delivery`, `lobstah-tasks`: core.
- `lobstah-telegram`: core and delivery. Never another adapter, tasks, database or chat.
- `lobstah-chat`: core, tasks and delivery. Never an adapter, database or tmux.
- `lobstah-database`, `lobstah-tmux`: core and tasks.
- `lobstah-claude`: rpc.
- `lobstah-import`: core, tasks, database and tmux.

No library crate depends on the tool. A workspace package with no row in `scripts/domain-rules.sh` fails the check.
`deny.toml` lists which packages may use `lobstah-database`, `lobstah-tmux`, `lobstah-import`, `lobstah-claude` and `lobstah-rpc`.

## Pattern catalog

| Pattern | Where | Rule |
|---|---|---|
| State machine as a pure function | `crates/lobstah-core/src/task.rs`, `transition` | Returns `Result`. No IO. One test row per legal and illegal move. |
| Hook rule as a pure function | `crates/lobstah-core/src/state.rs`, `apply_hook` | Returns the new states or `None` for an ignored event. One test per rule and per ignored case. |
| Dependency lookup by closure | `tools/lobstah/src/paths.rs`, `Dirs::resolve` | Pass environment access in. Tests need no real environment. |
| Output through a handle | `tools/lobstah/src/output.rs`, `line` | Take `&mut impl Write`. Never print. |
| In-memory write target for tests | `tools/lobstah/src/output.rs`, `sink::Sink` | Implements `Write` for `&Sink`, so tests need no `mut`. |
| Pure text generation | `tools/lobstah/src/service.rs` | Build text from a spec struct. Tests assert on the text. |
| Port trait with an in-memory adapter | `crates/lobstah-tasks/src/ports.rs`, `TaskStore`; `crates/lobstah-database/src/store.rs`, `MemoryStore` | Use cases take the trait. The adapter is real and tested. |
| Claim before the side effect | `crates/lobstah-tasks/src/deliver.rs`, `deliver_head` | Write the row `DELIVERED` with a conditional update, then paste. Revert only after a failed paste. At most once. |
| OS limit as a constant | `tools/lobstah/src/paths.rs`, `MAX_SOCKET_PATH` | One `cfg` per OS. Test the limit at the edge and one byte over. |

Add a row when you add a pattern that others should copy.

## Conventions

- No `mut` bindings. Build a new value, use an iterator chain, or take `self` by value.
  `make no-mut` checks this. A rare exception needs `// no-mut: <reason>` on the same line or the line above.
  `&mut` in a signature is fine.
- No `unwrap`, `expect`, `panic!`, `todo!` or `dbg!` outside tests. No `println!` or `eprintln!`: write through `output`.
- Lint rules are in `Cargo.toml` under `[workspace.lints]`. `make lint` enforces them.
- Write transactions start IMMEDIATE through `write_tx` in `lobstah-database`. `make tx-guard` checks this.
- Tests must not use the network, the real home directory, or a running tmux server.
  Test the tmux adapter through its pure argument builders. Every tmux call passes `-L <socket>`.
- Tests that need a directory use `crate::testdir`, which lives under `target/`, never `/tmp`.
- Ids are newtypes (`TaskId`, `RuntimeId`, `ClaudeSessionId`, `ShortId`, `SessionName`). Parse once where text enters.
- A secret, such as the Telegram token, is a `Secret`. It has no `Display` and a redacted `Debug`.
- An error enum has a `Display` impl and an `Error` impl. `tools/lobstah/tests/errors.rs` lists each one.
- Comments state the rule or the reason in one line. They do not cite private documents or history.
- Prose: plain English, short sentences, American spelling.

## Non-obvious constraints

- Run the real interactive `claude` in tmux, never `claude -p`.
- Task lifecycle is independent of Claude session lifecycle. Only an explicit user action marks a task done.
  A crash, a Claude `Stop` or a tmux exit never does. The exception is a clean exit of the `runtime` wrapper (below).
- Learn what Claude is doing from hook events. Never scrape terminal output.
- `lobstah hook` always exits 0, also on bad input, a missing daemon or an error reply. A broken daemon must never block Claude.
  It prints only the hook JSON the daemon returns.
- The hook code gets its environment as a value (`HookEnv`). Only `main.rs` reads the real one.
- `done`, `archive` and a confirmed `delete` refuse a task whose turn is `WORKING` unless `force` is set. The wire code is `CONFIRMATION_REQUIRED`.
- One lock in `Tasks` covers creation, lifecycle actions, deletion and hook events.
- The daemon is the single writer of state. It listens only on an owner-only Unix socket. No network listener.
- A Unix socket path is limited to 103 bytes on macOS and 107 on Linux. Keep state paths short.
- A task command starts a daemon when none answers: it asks the user service first, then spawns a detached daemon.
  `LOBSTAH_NO_AUTOSTART=1` turns this off. `find`, `maintain`, `doctor`, `hook`, `setup`, `import` and `restart` never start one.
- The daemon is started by systemd, launchd, a tmux session or a CLI autostart.
- Secrets such as a bot token live in their own `0600` file, never in the database or logs. All text sent to Telegram passes redaction.
- Telegram text is allowed from one user in one chat only. The allowlist runs once per event, before any routing.
- `/delete` and `/purge` have no Telegram path. They stay in the terminal.
- The store refuses a database file it did not create. Its file is `state.db`.
- The app refuses `#` in a task directory and in launch arguments, the Claude path and the settings path.
- Resume with the exact stored session id, never `--continue`. The command uses `--resume <id>` once `runtime.started` arrived
  for that Claude session id, else `--session-id <id>` again. Resume replays the launch arguments of `task.create`.
- `lobstah new` calls `task.create` and then attaches. The CLI and the daemon refuse the Claude flags in `lobstah_tasks::launch`
  only at create. Attach and recover never check them, so old tasks keep working.
- Never kill a tmux runtime with work in flight during a shutdown or restart. A daemon start or stop never kills a tmux session.
- `done` and `archive` kill only that task's tmux session, by its exact stored name. `task.delete` does the same, only with `confirm`.
- `lobstah runtime --task-id <id> --runtime-id <id> -- <claude argv>` is the command every tmux session runs.
  It runs Claude as a child, tells the daemon `runtime.started` and `runtime.exited`, and always exits 0.
- On SIGHUP or SIGTERM the wrapper waits briefly for its child, then ends it. It ignores SIGINT, which also reaches Claude.
  It sends no `runtime.exited` after SIGHUP or SIGTERM.
- Exit rule (`lobstah_core::state::on_exit`): a clean exit marks an open task done. A failing exit or a signal leaves it open.
  Both set the runtime to `NONE` and end a `WORKING` turn.
- An exit report never overrides a state the daemon chose. The daemon acts only when the runtime id is current
  and the runtime is `STARTING` or `LIVE`. `runtime.started` and `runtime.exited` act only for the current runtime id.
- `task.stop` saves runtime `PAUSED`, ends a `WORKING` turn in one write, then kills that task's session. It never changes the lifecycle. A repeat succeeds.
- Attach decision is one pure function, `lobstah_core::state::plan_attach`. Order: selector errors, done or archived
  (`TASK_DONE`, unless `reopen`; the CLI always sets it), interrupted work (`RECOVERY_REQUIRED`), live session (return it), else resume.
  Attach kills a session only when the exact session exists and the runtime is not `STARTING` or `LIVE`. A tmux failure kills nothing.
- Resume starts a new session with the same name and a new runtime id. The turn is kept.
- The boot check (`Tasks::reconcile_boot`) runs once at daemon start, before the socket serves. It asks `has-session` with the exact name
  for each task recorded `STARTING` or `LIVE`. It keeps a found session. For a missing one it sets `INTERRUPTED` and `INTERRUPTED_WORK`
  when the turn is `WORKING`, `QUESTION` or `PERMISSION`, else `PAUSED` and `RESUMABLE`. It never starts or kills a session,
  never uses `list-sessions`, and changes nothing when tmux cannot run.
- The task view adds `tmux_alive`, `completed_at` and `recovery` (`NONE`, `RESUMABLE` or `INTERRUPTED_WORK`). `leave` does not clear `recovery`.
- Service label (`tools/lobstah/src/installed.rs`): `setup` and `doctor` pick the label from `--label`, then `LOBSTAH_SERVICE_LABEL`,
  then the one installed service found by scanning the service directory, then the default. Two or more installed services
  and no named label make `setup` refuse and `doctor` warn. Never suggest a command that adds a second job.
- The daemon writes `<config dir>/claude-settings.json` at start with mode 0600. It holds 10 hook events in exec form
  (`command` plus `args: ["hook"]`). The binary path comes from `current_exe`. The file is replaced through a rename.
  A file whose `hooks` already match is left alone.
- The daemon writes `<config dir>/tmux.conf` at start (mode 0600, only when the text differs, through a rename).
  It sets `status off`, `history-limit 50000`, `mouse on`, a `copy-command` when a copy tool is found,
  and `bind-key D` as a popup that runs `<canonical binary> done --current`. Lower-case `d` stays detach.
- Every session start runs `tmux -L <socket> source-file <file>` first (ignored when no server runs),
  then `tmux -L <socket> -f <file> new-session`. A failure to apply the options is logged and never fails the start.
- `done --current` and `archive --current` act on `LOBSTAH_TASK_ID` and call the daemon on `LOBSTAH_SOCKET` when set.
  They look up the task by exact id. They need a bare Enter on stdin. Any other input prints `Nothing changed.` and exits 0.
  `--force` skips the question. With a task argument they are refused.
- `lobstah attach` replaces the process with `tmux -L <socket> attach-session -t =<name>`. It exits 1 with `attach needs a terminal` when input is not a terminal.
- A bare `lobstah` prints help.
- The `SessionStart` hook returns the agent snapshot (files of the agent workspace), the session title and the task folder.
- The search index is derived data in `search.db`, next to `state.db`. It needs no migration or backup.
- Reminders are stored, listed, cancelled and fired by `lobstah maintain`. No timer runs it. Times are UTC.
