# AGENTS.md

## Purpose

Lobstah is a local daemon and CLI that runs many independent Claude Code tasks on one
machine. A terminal and a Telegram topic are peer control surfaces for the same task.
The daemon runs and answers `daemon.ping`, `task.create`, `task.list`, `task.get`, `task.rename`, `task.complete`, `task.reopen`, `task.archive`, `task.delete`, `task.purge`, `task.attach`, `task.recover`, `task.send` and `hook.event`.
Tasks live in SQLite, and each task runs Claude in a tmux session. The CLI has
`daemon`, `version`, `new`, `list`, `rename`, `done` (also `--current`), `reopen`, `archive` (also `--current`), `attach`, `recover`, `hook`, `import`, `setup`, `doctor [--json]`, `find` and `help`. A bare `lobstah` on a terminal runs `new`. `delete <task>` asks first, removes the rows and the session, and keeps the folder (DESIGN.md, delete). It has no picker and no Telegram path. `purge [--yes] [--json]` deletes finished tasks that never got a prompt, after a list and a question (DESIGN.md, purge).

## Tech stack

Rust 2024 edition. The toolchain is pinned to 1.100.0 in `rust-toolchain.toml`. Cargo workspace. No async runtime. `unsafe_code` is forbidden. Dependencies in use: `rustix`, `signal-hook`, `serde`, `serde_json`, `clap` (derive),
`rusqlite` (bundled, so a C compiler is required), `uuid` (v4), `ureq` (blocking, rustls with `ring`, no async runtime). Network code never calls a system program such as `curl` (DECISIONS 29).
Add a crate only in the change that uses it. Cargo fails the build on an unused one.

## Build and test

```sh
make check      # fmt-check, lint, test, layers, no-mut (run before every commit)
make vuln       # cargo deny check, skipped when cargo-deny is not installed
make ci         # check, then vuln
make build      # release binary in target/release/
make install    # cargo install --locked --path tools/lobstah
LOBSTAH_BIN=<path to binary> make acceptance   # black-box suite, stages 1 to 10, one test at a time
LOBSTAH_BIN=<path to binary> make acceptance-stage1   # guard tests and stage 1 only
LOBSTAH_BIN=<path to binary> make acceptance-stage2   # guard tests, stages 1 and 2 only
LOBSTAH_BIN=<path to binary> make acceptance-stage3   # guard tests, stages 1 to 3 only
LOBSTAH_BIN=<path to binary> LOBSTAH_ACC_GO_BIN=<path to original> make acceptance-stage11   # guard tests, stages 1 to 11
LOBSTAH_BIN=<path to binary> LOBSTAH_ACC_GO_BIN=<path to original> make acceptance-stage15   # guard tests, stages 1 to 15
LOBSTAH_BIN=<path to binary> LOBSTAH_ACC_GO_BIN=<path to original> make acceptance-stage12   # guard tests, stages 1 to 12
LOBSTAH_BIN=<path to binary> LOBSTAH_ACC_GO_BIN=<path to original> make acceptance-stage9   # guard tests, stages 1 to 9
LOBSTAH_BIN=<path to binary> LOBSTAH_ACC_GO_BIN=<path to original> make acceptance-stage17   # guard tests, stages 1 to 17
LOBSTAH_BIN=<path to binary> LOBSTAH_ACC_GO_BIN=<path to original> make acceptance-stage19   # guard tests, stages 1 to 19
LOBSTAH_BIN=<path to binary> LOBSTAH_ACC_GO_BIN=<path to original> make acceptance-stage20   # guard tests, stages 1 to 20
LOBSTAH_BIN=<path to binary> LOBSTAH_ACC_GO_BIN=<path to original> make acceptance-stage21   # guard tests, stages 1 to 21
LOBSTAH_BIN=<path to binary> LOBSTAH_ACC_GO_BIN=<path to original> make acceptance-stage22   # guard tests, stages 1 to 22
LOBSTAH_ACC_ORIGINAL=1 LOBSTAH_BIN=<path to Go original> make acceptance   # the original is run with LOBSTAH_ACC_ORIGINAL=1
cargo run -p lobstah -- --version
```

## Crate map

Model: one library crate per capability in `crates/`, thin tools in `tools/`, modules of about 400 lines at most.
Dependencies point one way: `lobstah-core` <- `lobstah-tasks` <- `lobstah-database` and `lobstah-tmux`.
`lobstah-rpc` <- `lobstah-claude`. `lobstah-core` <- `lobstah-delivery` <- `lobstah-telegram` and `lobstah-chat`. `lobstah-chat` also uses `lobstah-tasks`. `lobstah-telegram` may use `lobstah-core` and `lobstah-delivery`. It declares both. `lobstah-import` uses core, tasks, database and tmux. The `lobstah` tool uses all of them. Cargo rejects an undeclared dependency.

| Package | Role | Modules |
|---|---|---|
| `lobstah-core` | Task identity and state rules. No dependencies. `no_std`, so no IO. | `config` (subset YAML parser; the `agent:` block holds `workspace`, `identity`, `long_term_memory`, `daily_memory_days`, `related_work`, `bootstrap_max_chars`, `user_max_chars` and `bootstrap_total_max_chars`), `agent` (the pure session-start snapshot: `wanted` lists the files, `render` builds the text; the daemon calls it on `SessionStart` through `hook_start`), `folder` (name template), `task` lifecycle, `state` (runtime and turn states, hook rules), `pointers` (pure rules for the earlier-work block: `terms`, `distinctive`, `query`, `block`; `hook_pointers::resolve` in the `lobstah` tool wires them to the search index with a 250 ms checked deadline), `naming` (short id, slug, session name, selector match), `ids`, `channel` (the neutral chat rules: `Outgoing`, `Title`, commands, cards, display, nudge, typing, `route` (the kinds and facts of an inbound update), `icon`, `menu`, `button`). The neutral text ids are `ChannelName`, `AreaId`, `ThreadId` and `MessageId`. They live in `channel::ids`. `SurfaceRef` lives in `channel::surface`. The path helpers live in `channel::paths`. |
| `lobstah-tasks` | Use cases and the port traits. Depends on `lobstah-core` only. | `ports` (records, traits), `errors` (`AppError`), `tasks` (`Tasks` service), `create`, `launch` (Claude flags Lobstah owns; `owned_flag`, `owned_reason`, `flag_name`), `lifecycle`, `attach`, `recover`, `hooks`; `inputs` (the `InputStore` port, queue rows, markers), `deliver` (`send_input`, delivery on `Stop`); `channel_store` (the `ChannelStore` port: `ChannelSurfaces`, `ChannelOutbox`, `ChannelState`, `ChannelCards`, `ChannelInteractions`, `ChannelInteractionEnds`, and the row types `SurfaceRow`, `OutboxRow`, `Target`, `CardRow`, `InteractionRow`). Every call names its channel, except a call keyed only by an interaction id, which is unique across channels. A cleared card is the field `cleared`, never a negative id. |
| `lobstah-database` | SQLite store and the in-memory store for tests. | `sqlite` (the `ChannelStore` impl is in `channel_surfaces`, `channel_outbox`, `channel_state`, `channel_cards`, `interactions`, `interactions_end`), `store` |
| `lobstah-tmux` | The tmux adapter. | `client` (`with_config`, `apply_config`) |
| `lobstah-telegram` | The Telegram Bot API adapter. It declares core and delivery and implements the delivery contract. Token file, base URL policy, `getMe`, one `getUpdates` call. | `token`, `base`, `envelope`, `error`, `client`, `transport`, `update` (with `UpdateFacts`); the pure Bot API rules `callback`, `failure`, `menu`, `photo_rules`, `topic_icon`; `ids` (Telegram `i64` ids to and from the neutral text ids, and the channel name `telegram`). `deliver` (`TelegramChannel`, the `Channel` impl), `deliver_in` (`TelegramInbound`, the `Inbound` impl; an unreadable button id is `InKind::BadTap`), `deliver_error` (Bot API failure class to `DeliveryError`). The old poll loop and the old send loop are gone: the tool sends through `TelegramChannel` and the `lobstah-chat` sender. The tool calls the `ChannelStore` port through `ids`. |
| `lobstah-delivery` | The neutral delivery contract. Depends on `lobstah-core` only. No platform name in any item. | `types` (message, card, event; the id types and `SurfaceRef` are re-exported from `lobstah-core`), `limits` (`Limits`), `error` (`DeliveryError`), `channel` (the `Channel` trait; `set_icon` sets the state icon and nothing else, and `IconSet::Missing` means the channel has no such icon now, so the sweep makes no count and no store write), `inbound` (the `Inbound` trait) |
| `lobstah-chat` | The chat flows: cards, commands, mirror, sweeps and sender loops. Uses core, tasks and delivery. The tool runs its `sender` on the Telegram send thread and its `inbound` poll loop on the Telegram poll thread. | `fanout` (`Fanout`: the one `Notifier` impl. It holds a `FanChannel` per enabled channel (name, `Limits`, a `FanStore`, wake, log, fixed texts, place, and that channel's `Cards`) and writes the same outbox rows once per channel. A store fault on one channel is logged and the next channel still runs. `Cards` is per channel: `cards::Multi` joins the `Cards` of every channel, opens a permission, question or plan card on each, and the first answer from any channel wins (one channel is that channel alone). `Notify` no longer implements `Cards`. `Reminders` (reminder mark, finished-surface read) stays in the tool. The tool builds it in `Notify::fanout`; `Notifier` methods are `surface_changed` and `surface_adopted`, and the `thread: i64` of `surface_adopted` is still Telegram-shaped); `cards` (the permission, question, plan, run-menu, reopen and recover card flows and the card end, over the contract: `Permission` (per channel: open, terminal note, outcome for the waiting hook, tap handling, presence, hand-over for all three kinds, in `permission.rs`, `question.rs`, `plan.rs` and `tap.rs`; it implements `Cards`; a `Perm` tap on a row of kind `plan` is a plan tap, a `Question` tap is a question tap), `CardEnd` (clears the buttons of an ended card through `Channel::clear_buttons` and queues one fixed line), `decide`, `decide_plan` and `decide_question` (the pure tap rules), `Multi`, and `Menu` (the `/run` menu card, the reopen card and the recover card, in `menu.rs`, `run.rs`, `reopen.rs`, `recover.rs` and `json.rs`: `offer_recover` queues the recover card for an open interrupted task, `recover_list` lists interrupted tasks, a recover tap resumes through `Desk::recover` by task id only, marks done through `Desk::mark_done`, or leaves paused; `offer` queues up to three recent commands of the task as one run card, `ask_reopen` asks before a text reopens a done or archived task, `tap` takes the card then runs the stored command or reopens with the stored text; a newer card of the task and kind cancels the older one; `route` sends a tap to `Permission` or `Menu` by its action). Seams the adapter side supplies: `Side` (channel name, log label, action id and its reading, stored button form, place of an ended card), `Wire` (the replies of one tap, with `question_answered` for the question turn), `Env` (clock, log, wake), `CardStore` (the store calls, with open, note and resolve for question and plan; any `ChannelStore` implements it). For `Menu`: `MenuStore` (card create, find, take, cancel and enqueue; any store with the card and outbox ports implements it) and `Desk` (the use cases `recent_commands`, `run_command`, `reopen`, `lifecycle`, `recovery`, `interrupted`, `recover` and `mark_done`, the clearing of an old card and the log line; the tool implements it on `Handler`, and `Wire::say_card` says a line in the place of a card). The tool wires them in `tools/lobstah/src/telegram_permission.rs` (`Notify::permission`, `TapWire`), `tools/lobstah/src/telegram_card.rs` (`Handler::callback` parses a tap and calls `route`; a `Recover` tap goes through `route` like the others; `telegram_recover.rs` holds the `/recover` list and card calls, the Telegram list footer and `list_pair`, the one mapping of a task to its short id and shaped title (`Desk::interrupted` calls it); `Desk for Handler`; `run_menu`, `reopen_card` and `recover_card` call `Menu`), `telegram_side.rs` (`Telegram: Side`) and `telegram_card_end.rs`; a tap loads its row by its own channel before it resolves it, a permission card offers `Allow once` and `Deny` only, a plan card its two choices, a question card one button per stored option); `commands` (the slash commands: `Dispatch::run` takes a known command name and a place, applies the place rule (a task-place command runs in a task place only, a top-level command at the top level or in a place with no task) and the argument rule (`/run` with any argument answers `NO_SHELL` and runs nothing; `/run` alone offers the run menu; `/delete` and `/purge` have no arm), calls one use case through `Cases` and replies one fixed line. `Cases` is the use-case seam in the `Desk` style, which the tool implements on `Handler` in `tools/lobstah/src/telegram_command.rs`; the place lookups and the replies stay `Flows`. `Words` is what the channel passes in: the task-only and top-only refusals, the help text, the no-task line and the lookup-failed log line, each with one source in `telegram_command.rs` or `telegram_handler.rs` (`NO_TASK`). The 21 neutral lines, `list_title`, `lifecycle_error` and the `/restart` lines have one source in `texts.rs` and `restart.rs`, and the tests hold them to the plain-and-short assertion; the 7 Telegram lines are held in `telegram_command.rs`. `telegram_flows.rs` `run_command` builds a `Dispatch` and runs it); `inbound` (`PollLoop`: polls one channel through `&mut dyn Inbound`, and the `CursorStore` and `Pacer` traits the tool implements in `tools/lobstah/src/telegram_inbound.rs`; `EventHandler` (`admit` is the allowlist, `handle` the routing) is implemented by `Intake` (`intake.rs`), which holds `Allow` (`admit.rs`: the one allowed sender and area, the only place that decides who may speak; it runs once per event, before any routing, and every kind of event passes it) and routes by `InKind`: text, the unlinked-place rule, a tap, a command, an unsupported item or file, an ignored item; the use cases are the `Flows` seams the tool implements on `Handler` in `tools/lobstah/src/telegram_flows.rs` (`top_level`, `task_at`, `bot_name`, `reply`, `send_text`, `start_task`, `run_command`, `tap`), and `Lines` holds the three fixed texts the channel passes in (the unsupported reply, the unknown-command reply and the lookup-failed log line); it saves each event's cursor before the handler runs, skips an oversize item the adapter names, and stops on `Auth`); `sender` (`SendLoop`: drains the outbox of one channel through `&dyn Channel`, and the `OutboxStore`, `SurfaceStore` and `Rest` traits the tool implements; `OutboxStore` and `SurfaceStore` are implemented over the `ChannelStore` port in `tools/lobstah/src/telegram_outbox/db.rs`, and `Rest` is implemented by `ChannelRest` in `tools/lobstah/src/telegram_outbox.rs`; `Rest::rest` is the hook where the daemon runs its sweeps; the title limit comes from `Channel::limits()`; one message per row, and the channel rejects an over-long text), `mirror` (`Mirror`: the displayed-message mirror. It joins the flushes of one message and hands the whole message over once through `Shown`. A `Stop` or a new prompt drops the open messages of that session. The caller parses the hook JSON), `sweeps` (`Typing` and `Icons`: the sweeps in the send thread's rest steps over `&dyn Channel`, with the place check and the pacing passed in; `install_menu`: one `sync_commands` call, one fixed failure line, no delete; `Summary`: the recovery summary through `SummaryPort`, which has no resume call). The tool files `telegram_display`, `telegram_menu` and `telegram_summary` hold only the Telegram values and the wiring. |
| `lobstah-rpc` | Local protocol: frames, error codes, request parsing, the client `call`. | `wire` |
| `lobstah-claude` | Everything about Claude: the settings file, the hook command and the session wrapper. | `settings`, `hooks`, `runtime` |
| `lobstah-import` | One-time import of an original database: pure row mapping, safe read of a copy, plan, then one transaction. The same transaction writes one `channel_surfaces` row per Go `telegram_topics` row of an imported task (`chat`) and carries the Go `telegram_update_offset` into `channel_state`. `run_with(.., Chat::Leave)` (`import --no-chat`) writes neither. Uses core, tasks, database and tmux. Only the `lobstah` tool uses it. | `map`, `time`, `source`, `plan`, `chat`, `error` |
| `lobstah-e2e` | Black-box suite. Runs any `lobstah` binary in a sandbox. Not part of the layers. See its README. | stage 1: daemon, CLI, socket. stage 2: task lifecycle, fake claude, private tmux. stage 3: settings file, hook command, session wrapper. stage 4: resume after attach, reopen, a lost session or a daemon restart. stage 5: `recover` and launch arguments kept across a resume. stage 6: `import`. stage 7: `setup` with a fake service manager (`tests/setup.rs`, u01 to u35). stage 8: `new` (`tests/create.rs`, c01 to c16). stage 9: the tmux options file and `done`/`archive --current` (`tests/tmuxconf.rs`, x01 to x24). stage 10: `doctor` (`tests/doctor.rs`, d01 to d22). stage 11: title and slug from the first prompt (`tests/title.rs`, n01 to n14). stage 12: `config.yaml` and the planned task path (`tests/folders.rs`, f01 to f18). stage 15: `run` sends a chosen command into one task's pane (`tests/runsend.rs`, s01 to s16; the fake claude records its pane input; no terminal path; rule: the text goes through `load-buffer` stdin only, the daemon starts no process for it). stage 16: folder moves on archive, reopen and rename (`tests/moves.rs`, w01 to w18; skipped for the Go original). stage 17: `stop` and `esc` (`tests/stopesc.rs`, e01 to e19; the raw fake claude logs Ctrl-C as 0x03; skipped for the Go original; rule: `Tmux::send_key` takes a closed `Key` enum, so no caller text reaches `send-keys`). stage 18: `sync` (`tests/sync.rs`, y01 to y16; tier 2 and the session check only; skipped for the Go original; sessions carry tmux user options `@lobstah_task_id` and `@lobstah_runtime_id`). stage 14: `keep` and `task.md` (`tests/keep.rs`, k01 to k22; the import adoption cases m16 to m19 in `tests/import.rs` run in stage 6 and 14) stage 24: the input queue and `task.send` (`tests/input.rs`, s01 to s10; the fake claude records its pane input; no CLI command sends text; rule: a send pastes through `load-buffer` stdin, and delivery is at most once) |
| `lobstah` (`tools/lobstah`) | The binary. CLI, daemon and helpers. | `cli`, `daemon` (`dispatch`), `ids` (UUID id source), `importer` (the `import` command), `paths`, `output`, `secret`, `service` (unit text), `setup`, `setup_file`, `setup_io`, `setup_run` (the `setup` command), `installed` (scan for installed services, choose the label), `doctor_service` (the `service` check), `new_task` (the `new` command), `recover` (the `recover` command), `tmuxconf` (the options file and the tmux adapter the daemon uses), `current` (`done` and `archive` with `--current`), `run_cmd` (`run --list`), `keep_cmd` (`keep`), `folder_disk` (the `std::fs` adapter of the `FolderDisk` port; the only code that writes in the tasks folder), `doctor`, `doctor_checks`, `doctor_facts`, `doctor_config` (the `doctor` command, its pure checks and its read-only facts; the `config` check), `folders` (reads `config.yaml`), `agent_files` (reads the agent workspace files for the snapshot; a `..` or absolute name is refused and a symlink is followed, as in Go), `hook_start` (the `SessionStart` snapshot and the task folder hand-off; `hook_zone` reads the local zone offset), `timefmt`, `testdir` (test only). The typing and icon sweeps have no tool file: `telegram_thread` builds `lobstah_chat::sweeps::{Typing, Icons}` over `TelegramChannel` with the Telegram pacing from `topic_icon`. |

Tool module roles:

| Module | Role |
|---|---|
| `daemon` | Single writer of state. Owns the socket and the lock. `dispatch` is the method table and maps app errors to wire codes in `code_for`. |
| `cli` | Argument parsing with `clap`. Holds no state. Commands: `daemon [--detached]`, `version`, `new [--no-attach] [--cwd <dir>] [--json] [-- <claude args>]`, `list [--json] [--all]`, `rename`, `done [task] [--current] [--force]`, `reopen`, `archive [task] [--current] [--force]`, `attach [--reopen]`, `recover [--yes]`, `hook`, `import`, `setup`, `doctor [--json]`, `help`. |
| `ids` | The UUID id source for tasks, runtimes and Claude sessions. |
| `timefmt` | RFC 3339 UTC timestamps without a time crate. |
| `paths` | Config and state directories, socket path length check. |
| `output` | The only module that writes terminal text. |

The `hook` command lives in `lobstah-claude::hooks`. It reads one Claude event from stdin and sends `hook.event`. It always exits 0. It prints only the hook JSON the daemon returns: the agent snapshot, session title and task folder (`tools/lobstah/src/hook_start.rs`), and the decisions of the permission, plan and question hooks.

`lobstah-core` is `no_std`. The compiler rejects IO, the clock, the environment and threads there.
`make layers` checks what Cargo cannot. `lobstah-core` has no dependencies and keeps the `#![no_std]` line.
`make layers` reads the real dependencies and checks this map. A crate may use only the workspace crates listed, and the check names the crate and the forbidden dependency. Core may have no dependency at all. Tasks may have `lobstah-core` and nothing else, not even an external crate. A workspace package with no row in the table fails the check. Only the `lobstah` tool is exempt from the table.
- `lobstah-core`, `lobstah-rpc` and `lobstah-e2e`: none.
- `lobstah-delivery` and `lobstah-tasks`: core.
- `lobstah-telegram` and a later `lobstah-slack`: core and delivery. Never another adapter, tasks, database or chat.
- `lobstah-chat`: core, tasks and delivery. Never an adapter, database or tmux.
- `lobstah-database` and `lobstah-tmux`: core and tasks.
- `lobstah-claude`: rpc.
- `lobstah-import`: core, tasks, database and tmux.

No library crate depends on the tool. A self-test proves the check fails on sample broken edges. It also covers an external dependency of core or tasks, and a package with no row.
`deny.toml` also lists which packages may use `lobstah-database`, `lobstah-tmux`, `lobstah-import`, `lobstah-claude` and `lobstah-rpc`.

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
| OS limit as a constant | `tools/lobstah/src/paths.rs`, `MAX_SOCKET_PATH` | One `cfg` per OS. The limit is tested at the edge and one byte over. |

Add a row when you add a pattern that others should copy.

## Conventions

- No `mut` bindings. Build a new value, use an iterator chain, or take `self` by value.
  `make no-mut` checks this. A rare exception needs `// no-mut: <reason>` on the same line or
  the line above. `&mut` in a signature is fine.
- No `unwrap`, `expect`, `panic!`, `todo!` or `dbg!` outside tests. No `println!` or `eprintln!`:
  write through `output`.
- Lint rules are in `Cargo.toml` under `[workspace.lints]`. `make lint` enforces them.
- Tests must not use the network, the real home directory, or a running tmux server.
  Test the tmux adapter through its pure argument builders. Every tmux call passes `-L <socket>`.
- Ids are newtypes (`TaskId`, `RuntimeId`, `ClaudeSessionId`, `ShortId`, `SessionName`). Parse once where text enters.
  Inside the code, pass the type, not a `String`.
- A secret, such as the Telegram token, is a `Secret`. It has no `Display` and a redacted `Debug`.
- An error enum has a `Display` impl and an `Error` impl. `tools/lobstah/tests/errors.rs` lists each one.
- Prose: plain English, short sentences, American spelling.

## Non-obvious constraints

- Run the real interactive `claude` in tmux, never `claude -p`.
- Task lifecycle is independent of Claude session lifecycle. Only an explicit user action marks a
  task done. A crash, a Claude `Stop` or a tmux exit never does.
- Learn what Claude is doing from hook events. Never scrape terminal output.
- `lobstah hook` always exits 0 and prints nothing, also on bad input, a missing daemon or an error reply. A broken daemon must never block Claude.
- The hook code gets its environment as a value (`HookEnv`). Only `main.rs` reads the real one.
- `done`, `archive` and a confirmed `delete` refuse a task whose turn is `WORKING` unless `force` is set. The wire code is `CONFIRMATION_REQUIRED`.
- One lock in `Tasks` covers creation, lifecycle actions, deletion and hook events.
- Resume with the exact stored session id, never `--continue`.
- Never kill a tmux runtime with work in flight during a shutdown or restart.
- The daemon listens only on an owner-only Unix socket. No network listener.
- A Unix socket path is limited to 103 bytes on macOS and 107 on Linux. Keep state paths short.
- Secrets such as a bot token live in their own `0600` file, never in the database or logs.
- The daemon is started by systemd, launchd or a tmux session. It does not detach itself.
- A CLI command never starts a daemon. With no daemon on the socket, it prints an error and exits 1.
- The store refuses a database file it did not create. Its file is `state.db`, never the original program's `lobstah.db`.
- Tests that need a directory use `crate::testdir`, which lives under `target/`, never `/tmp`.
- The app refuses `#` in a task directory and in launch arguments, the Claude path and the settings path.
- `done` and `archive` kill only that task's tmux session, by its exact stored name. `task.delete` does the same, only with `confirm`.
- `lobstah runtime --task-id <id> --runtime-id <id> -- <claude argv>` is the command every tmux session runs. It runs Claude as a child, tells the daemon `runtime.started` and `runtime.exited`, and always exits 0. Its environment is the same `HookEnv` value as the hook uses.
- On SIGHUP or SIGTERM the wrapper waits briefly for its child, then ends it through the child handle. It ignores SIGINT, which also reaches Claude. It kills no other process.
- Service label (`tools/lobstah/src/installed.rs`): `setup` and `doctor` pick the label from `--label`, then `LOBSTAH_SERVICE_LABEL`, then the one installed service found by scanning the service directory, then the default. Two or more installed services and no named label make `setup` refuse and `doctor` warn. Never suggest a command that adds a second job.
- Exit rule (`lobstah_core::state::on_exit`): a clean exit marks an open task done. A failing exit or a signal leaves it open. Both set the runtime to `NONE` and end a `WORKING` turn.
- An exit report never overrides a state the daemon chose. The daemon acts only when the runtime id is current and the runtime is `STARTING` or `LIVE`. After `task.stop`, `done` or `archive` it changes nothing.
- `task.stop` and `lobstah stop` save runtime `PAUSED` and ends a `WORKING` turn in one write, then kills that task's session by its exact stored name. It never changes the lifecycle and needs no `force`. A repeat succeeds.
- The daemon writes `<config dir>/claude-settings.json` at start with mode 0600. It holds 10 hook events in exec form (`command` plus `args: ["hook"]`). The binary path comes from `current_exe`, resolved once in `main`. The file is replaced through a rename. A file whose `hooks` already match is left alone, so other keys survive.
- The task view adds `tmux_alive` (one `has-session` call per open task with a `STARTING` or `LIVE` runtime) and `completed_at` (set when the task becomes done, cleared on reopen).
- Restart safety: a daemon start or stop never kills a tmux session. Attach and recovery never kill or relaunch a session whose runtime is `STARTING` or `LIVE`.
- Attach decision is one pure function, `lobstah_core::state::plan_attach`. It returns the session, refuses (`TASK_DONE`, `RECOVERY_REQUIRED`) or resumes. `Tasks::attach_task` runs it.
- Attach order: selector errors, done or archived (`TASK_DONE`, unless `reopen`), interrupted work (`RECOVERY_REQUIRED`), live session (return it), else resume. `reopen` starts nothing by itself.
- Resume starts a new session with the same name and a new runtime id. The turn is kept. The command uses `--resume <id>` once `runtime.started` arrived for that Claude session id, else `--session-id <id>` again.
- Resume and recover replay the launch arguments of `task.create` after the session flag (case c13).
- `lobstah new` calls `task.create` and then attaches. Both the CLI and the daemon refuse the Claude flags in `lobstah_tasks::launch`, only at create. Import, attach and recover never check them, so old tasks keep working.
- Attach kills a session only when the exact session exists and the runtime is not `STARTING` or `LIVE`. That session is stale. A tmux failure kills nothing.
- The boot check (`Tasks::reconcile_boot`) runs once at daemon start, before the socket serves. It asks `has-session` with the exact name, once per task recorded `STARTING` or `LIVE`.
- The boot check keeps a found session as it is. For a missing one it sets `INTERRUPTED` and `INTERRUPTED_WORK` when the turn is `WORKING`, `QUESTION` or `PERMISSION`, else `PAUSED` and `RESUMABLE`.
- The boot check never starts or kills a session. When tmux cannot run, it changes nothing. It never uses `list-sessions`.
- Task view adds `recovery`: `NONE`, `RESUMABLE` or `INTERRUPTED_WORK`. `lobstah recover` resumes that work. `leave` does not clear it.
- `lobstah attach <task> [--reopen]` calls `task.attach`, then replaces the process with `tmux -L <socket> attach-session -t =<name>`. It exits 1 with `attach needs a terminal` when input is not a terminal.
- `runtime.started` and `runtime.exited` act only for the task's current runtime id. A late report from a replaced session changes nothing.
- The wrapper sends no `runtime.exited` after SIGHUP or SIGTERM. The daemon or tmux ended that session, so a killed session keeps its recorded runtime until the boot check or attach acts.
- The daemon writes `<config dir>/tmux.conf` at start (mode 0600, only when the text differs, through a rename). It sets `status off`, `history-limit 50000`, `mouse on`, a `copy-command` by this rule: macOS uses `pbcopy` only when it is found; Linux uses `wl-copy` only when `WAYLAND_DISPLAY` is set and the tool is found, else `xclip` when found; when nothing is found there is no `copy-command` line, and `bind-key D` as a popup that runs `<canonical binary> done --current`. Lower-case `d` stays detach.
- Every session start runs `tmux -L <socket> source-file <file>` first (ignored when no server runs), then `tmux -L <socket> -f <file> new-session`. The first reaches a server that started before an upgrade. The second makes a new server read only that file, so `~/.tmux.conf` is never read. A failure to apply the options is logged to stderr and never fails the start.
- `done --current` and `archive --current` act on `LOBSTAH_TASK_ID` (through `HookEnv`) and call the daemon on `LOBSTAH_SOCKET` when it is set. With no variable they fail with one line. With a task argument they are refused. They look up the task by its exact id in `task.list`, never by the fuzzy selector. An id that names no task fails with one line. Every call shows the title, state and last activity, then needs a bare Enter on stdin (a `WORKING` turn gets the stronger text). End of input or any other text prints `Nothing changed.` and exits 0. `--force` skips the question. `done <task> --force` without `--current` is unchanged. The popup uses `-EE`: it closes on exit 0 (done or cancel) and stays open on a failure.

## Search RPC

The daemon serves `search.reindex`, `search.query` and `search.tasks` (SPEC 72.7). The index is derived data in its own file, `search.db`, next to `state.db`. It has no migration in `state.db` and needs no backup. See DESIGN.md, section "Search index".

## Reminders

Reminders are stored, listed, cancelled and fired by `lobstah maintain` (`firing.rs`; no timer, no Telegram nudge). `lobstah maintain` also stops idle reminder sessions (`idle.rs`; see DESIGN.md "Idle-session stop"). Rules live in `lobstah-core` `recur` and `reminder`. Times are UTC. See DESIGN.md "Reminders" and "Reminder firing and maintain".
