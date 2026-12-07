# lobstah

A local task and session manager for Claude Code.

> **Status: early development. Not usable yet.**
> This repository holds an early slice of a rewrite in Rust. It is not published.
> The daemon runs and answers `list`, `rename`, `done`, `reopen`, `archive` and `hook`. It can also create and delete tasks over its local socket. `lobstah delete` asks first, removes the rows and the session, and keeps the folder. `lobstah purge` does the same for finished tasks that never got a prompt, after one list and one question. It never purges imported tasks or tasks with a folder.

## Planned features

None of these exist yet.

- Run many independent Claude Code tasks on one machine, each in its own tmux session.
- Keep the real interactive `claude` as the session, not a wrapper around the API.
- Resume work after a closed terminal, a daemon restart or a reboot.
- Follow what Claude does through its hook events, not by reading the terminal.
- Control the same task from a terminal and from Telegram topics.
- Run as a systemd user service on Linux or a launchd agent on macOS.

## Installation

### From crates.io

Not yet published.

### From source

The repository pins Rust 1.100.0 in `rust-toolchain.toml`. With `rustup`, the first `cargo`
command in the directory installs it. A C compiler is needed to build. SQLite is compiled from source.

```sh
git clone <repository-url>
cd lobstah
make install   # cargo install --locked --path tools/lobstah
```

## Usage

```sh
lobstah daemon                   # run the daemon in the foreground
lobstah version
lobstah list [--json] [--all]
lobstah rename <task> <title>
lobstah done <task> [--force]   # mark done, stop its tmux session
lobstah reopen <task>           # back to open, session not restarted
lobstah attach <task> [--reopen]  # attach this terminal, resume Claude if the session is gone
lobstah recover [task] [--yes]    # show interrupted work, then recover it or leave it paused
lobstah import --from <db> [--dry-run] [--skip-invalid]   # copy tasks and history once from an original database
lobstah archive <task> [--force]  # archive, stop its tmux session
lobstah hook                    # Claude hook: reads one event on stdin, always exits 0
lobstah runtime --task-id <id> --runtime-id <id> -- <claude...>   # session wrapper
lobstah help
```

The daemon does not detach yet. Start it from a service manager or tmux.

The daemon stores tasks in SQLite. `task.create` starts a tmux session that runs Claude.
`list`, `rename`, `done`, `reopen` and `archive` work on these tasks.
`--force` stops a task while Claude is working on it. `hook` and `runtime` run inside the task's session, not by hand.

Each session runs `lobstah runtime`, which runs Claude as a child process.
When Claude exits with status 0, the task is marked done. Any other exit leaves the task open.
`attach` needs a terminal. It returns a live session and starts nothing. It resumes a stopped task with `claude --resume`.
`import` copies tasks and history once from an original lobstah database into a new `state.db`. Run it with no daemon and no tmux session. It refuses a target that already holds tasks. It never writes to the original file. `--dry-run` prints counts and writes nothing.

After a daemon restart, a task whose session is gone is paused. If Claude was working, `attach` refuses it. `recover` resumes it after you choose.
A daemon start or stop never kills a tmux session.
`lobstah stop [task]` ends the session and keeps the task open. `attach` resumes it. It never asks.
`lobstah esc [task]` presses Ctrl-C in the pane of a working task and marks the turn as waiting at once. `lobstah esc --restart [task]` also stops and resumes the session, for a session that hangs.

`lobstah sync [--dry-run] [--json]` marks open tasks whose tmux session ended while the daemon ran, so `recover` or `attach` can resume them. It never starts or ends a session.
`lobstah find [-n N] [--reindex] [--json] <words...>` searches finished turns and task documents through the daemon index. It prints two lines per turn hit and three per document hit. See DESIGN.md, section find.
A resume passes the Claude options given at creation, such as `--model opus`. It does not send the first prompt again.
The daemon writes `claude-settings.json` in the config directory at start. It holds only the hooks.

## Configuration

No configuration file is read yet. The planned locations are below. When both `~/.lobstah` and the legacy `~/.config/lobstah` exist, `~/.lobstah` wins.

| What | Default | Override |
|---|---|---|
| Config directory | `~/.lobstah`, or an existing `$XDG_CONFIG_HOME/lobstah` (default `~/.config/lobstah`) | `LOBSTAH_CONFIG_DIR` |
| State directory | `~/.local/state/lobstah` | `LOBSTAH_STATE_DIR`, `XDG_STATE_HOME` |

## Development

```sh
make check
```

This runs format, clippy, tests and two repo checks. The workspace has one library crate per capability in `crates/` and the `lobstah` tool in `tools/`. Read [AGENTS.md](AGENTS.md) for the
crate map and conventions.

## License

Licensed under either of [Apache License, Version 2.0](LICENSE-APACHE) or
[MIT license](LICENSE-MIT) at your option.

## Reminders (part 1, no firing yet)

- `lobstah remind <task> [--at <time>] [--every <rule>] [--keep-open] "<prompt>"` records a reminder.
- `lobstah reminders [--all] [--json]` lists reminders.
- `lobstah unremind <id>` cancels a pending reminder.
- `lobstah maintain [--dry-run] [--phase <name>] [--json]` fires due reminders, then stops reminder sessions that are idle for 10 minutes. Only the `reminders` and `idle-sessions` phases are built. No timer runs it.

Times are UTC. `lobstah maintain` delivers due reminders and stops idle reminder sessions when a person runs it. A stopped task stays open. No timer runs it.
