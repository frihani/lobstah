# Architecture

## Parts

- **Daemon** (`lobstah daemon`): the single writer of state. It owns the Unix socket, the SQLite store and the Telegram threads.
- **CLI**: parses arguments and calls the daemon over the socket. It holds no state.
- **Hook command** (`lobstah hook`): Claude runs it on each hook event. It forwards the event to the daemon and always exits 0.
- **Runtime wrapper** (`lobstah runtime`): every tmux session runs it. It runs Claude as a child and reports start and exit to the daemon.

## Crates

```
lobstah (tools/lobstah): CLI, daemon, wiring. Uses every crate below.

lobstah-chat ----> lobstah-delivery <---- lobstah-telegram
     |                    |                      |
     v                    v                      v
lobstah-tasks ------> lobstah-core <------------/
   ^        ^
   |        |
lobstah-database   lobstah-tmux           (both: core, tasks)
lobstah-import: core, tasks, database, tmux
lobstah-claude ----> lobstah-rpc           (rpc has no dependencies)
```

An arrow means "depends on". `lobstah-chat` also depends on `lobstah-tasks` and `lobstah-core`.
`make layers` and `deny.toml` enforce the rules. [AGENTS.md](AGENTS.md) lists them.

- `lobstah-core`: task states, hook rules, config parser, neutral chat rules. `no_std`.
- `lobstah-tasks`: use cases (`Tasks`) and the port traits the adapters implement.
- `lobstah-database`: SQLite store and an in-memory store for tests.
- `lobstah-tmux`: runs tmux with a private socket.
- `lobstah-rpc`: socket frames, error codes and the client call.
- `lobstah-claude`: Claude settings file, hook command and session wrapper.
- `lobstah-delivery`: the platform-neutral `Channel` and `Inbound` traits.
- `lobstah-telegram`: the Telegram Bot API adapter.
- `lobstah-chat`: cards, commands, sweeps, the sender loop and the poll loop.
- `lobstah-import`: one-time import from the earlier Go version.
- `lobstah-e2e`: black-box tests against a built binary.

## One turn

1. Claude fires a hook event.
2. `lobstah hook` reads it from stdin and sends `hook.event` on the socket.
3. The daemon passes it to `Tasks`, under one lock.
4. `Tasks` updates the task states in the store. It writes outbox rows for each enabled channel.
5. The sender thread of each channel drains its outbox rows.
6. The channel (Telegram) sends the message to the topic.

Permission, question and plan hooks wait for an answer. A card goes out through the same outbox.
The first answer from any surface wins.

## A Telegram message to Claude

1. The poll loop calls `getUpdates` and saves each event cursor before it handles the event.
2. The allowlist admits one user in one chat. It runs first, before any routing.
3. `Intake` routes the event: text, command, button tap or unsupported item.
4. A text for a task goes into the input queue as a row.
5. On the next safe point (a `Stop` event), the daemon claims the row, then pastes the text into the tmux pane.
   A paste happens at most once.

## State

| What | Where |
|---|---|
| Tasks, turns, queue, outbox | `state.db` in the state directory |
| Search index (derived, rebuildable) | `search.db` in the state directory |
| Socket and logs | `lobstah.sock` and `logs/daemon.log` in the state directory |
| Settings | `config.yaml` in the config directory |
| Generated files | `claude-settings.json` and `tmux.conf` in the config directory |
| Bot token | `telegram.token` in its own `0600` file |
| Agent files | `workspace/` in the config directory, or `agent.workspace` |

The state directory is `~/.local/state/lobstah`. The config directory is `~/.lobstah`, or an existing `~/.config/lobstah`.
`LOBSTAH_STATE_DIR` and `LOBSTAH_CONFIG_DIR` override them.
