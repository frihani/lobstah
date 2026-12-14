# lobstah

A local task and session manager for Claude Code.

A local daemon keeps the task state in SQLite. You control a task from the terminal or from a Telegram topic.

## Features

- Run many independent Claude Code tasks on one machine, each in its own tmux session.
- Keep the real interactive `claude` as the session, not a wrapper around the API.
- Resume work after a closed terminal or a daemon restart. `lobstah recover` shows interrupted work and resumes it after you choose.
- Follow what Claude does through its hook events, not by reading the terminal.
- Search finished turns and task documents with `lobstah find`.
- Record reminders and deliver them with `lobstah maintain`.
- Import tasks and history once from an original lobstah database.
- Run as a systemd user service on Linux or a launchd agent on macOS. `lobstah setup` installs the service and `lobstah doctor` checks it.

### Telegram

A Telegram forum topic is a second control surface for a task. Telegram is on by default, as in the Go build, but the daemon polls only when both ids and a token file are set. After you confirm with `y`, `lobstah setup` writes `telegram.enabled`, `telegram.user_id` and `telegram.chat_id`. Polling starts when the daemon restarts.

- A message in General creates a task and its topic. A message in a topic goes to Claude.
- Claude's text shows in the topic as the turn runs. All text sent to Telegram passes redaction.
- Commands: `/tasks`, `/new`, `/help`, `/status`, `/done`, `/archive`, `/reopen`, `/stop`, `/esc`, `/rename`, `/run`, `/recover` and `/restart`. Other slash commands go to Claude as typed.
- A typing indicator shows while Claude works. The topic icon shows the task state.
- After a daemon restart, General gets a summary of interrupted tasks.
- Permission, question and plan cards let you answer from the phone. They are on by default and `telegram.permission_cards: false` turns them off. A card never offers always-allow. A card that ends loses its buttons. A waiting card moves to the terminal when you are active there.

### Not built

- A timer that runs `lobstah maintain`.
- A status message per topic, `/star`, and the `notifications` config block.
- `/delete` and `/purge` from Telegram. These stay in the terminal by design.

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

A `<task>` is a task id, a short id, a slug or part of the title. Many commands take the task of the current terminal when you omit it. Lobstah reads it from `LOBSTAH_TASK_ID`.

An unknown command or flag exits 2. Any other failure prints `lobstah: <message>` and exits 1. Task commands start a daemon when none answers: they ask the user service first, then spawn a detached daemon, and wait up to 5 s. `find`, `maintain`, `doctor`, `hook`, `setup`, `import` and `restart` never start one. Set `LOBSTAH_NO_AUTOSTART=1` to turn this off.

### Tasks

```sh
lobstah                                  # on a terminal, start a task here. Otherwise print help
lobstah new [--no-attach] [--cwd <dir>] [--json] [-- <claude args>]   # start a task and attach
lobstah lead [claude flags] "<prompt>"   # new with --model fable --agent lead and a queued first prompt, needs lead.md
lobstah list [--json] [--all]            # --all adds done and archived tasks
lobstah rename <task> <title...>
lobstah done [<task...>] [--current] [--force]    # mark done, stop its session. No task: pick one
lobstah archive [<task...>] [--current] [--force] # archive, stop its session. No task: pick one
lobstah reopen [<task...>]               # back to open, session not restarted. No task: pick one
lobstah delete [<task...>] [--yes] [--json]   # remove rows and session, keep the folder, ask first. No task on a terminal: pick one, then ask
lobstah purge [--yes] [--json]           # delete finished tasks never prompted, ask first
lobstah keep [<task...>] [--json]        # make the task folder and task.md, print the path
lobstah learn -t <type> [-c 1-10] [-s <source>] [--task <task>] <text...>   # append one entry to memory/YYYY-MM-DD.md in the agent workspace
lobstah import --from <db> [--dry-run] [--skip-invalid] [--no-chat]   # copy tasks and history once
```

`--force` stops a task while Claude is working. `--current` uses the task of this terminal. Lobstah sets `--resume` itself, so `new` refuses it in the Claude arguments.

### Sessions

```sh
lobstah attach [<task...>] [--reopen]    # attach this terminal, resume Claude if the session is gone; no task opens the picker
lobstah recover [<task...>] [--yes]      # show interrupted work, then recover it or leave it paused
lobstah stop [<task...>] [--json]        # end the session, keep the task open
lobstah esc [<task...>] [--restart] [--json]   # Ctrl-C the current turn
lobstah sync [--dry-run] [--json]        # match task state to the live tmux sessions
lobstah run [<task...>] [--yes|-y] [--json] -- '<command>'   # type "! command" into the Claude pane
lobstah run [<task...>] --list [--limit <n>] [--json]        # list the commands run offers
lobstah run [<task...>] --pick <n> [--yes|-y]                # send entry n of the offer
lobstah send-photo <path> [caption...]   # send an image to this task's Telegram topic
```

### Search and reminders

```sh
lobstah find [-n|--limit <n>] [--reindex] [--json] <words...>   # search finished turns and task documents
lobstah remind <task> [--at <time>] [--every <rule>] [--keep-open] <prompt...>   # record a reminder
lobstah reminders [--all] [--json]       # list reminders. --all adds fired reminders
lobstah unremind <id>                    # cancel a pending reminder
lobstah bet -d <architecture|effort|risk> -c <pct> [--by <date>] [--resolves <rule>] [--task <task>] <claim...>   # record a prediction
lobstah update <id> -c <pct> <reason...> # revise an open prediction
lobstah settle <id> --yes|--no [note...] # record how a prediction turned out (once only)
lobstah withdraw <id> [reason...]        # take back a prediction that was never a real judgment
lobstah bets [--all]                     # list open predictions and the score; --all adds settled ones
lobstah maintain [--dry-run] [--phase <name>] [--stale-after <days|1h+>] [--json]   # run the maintenance phases
``

### Setup and service

```sh
lobstah daemon [--detached]              # run the daemon in the foreground, or start it in the background
lobstah restart                          # restart the daemon into the installed build
lobstah setup [--label <name>] [--dry-run] [--remove] [--non-interactive]   # also seeds AGENTS.md, IDENTITY.md, SOUL.md and USER.md in the agent workspace, never over an existing file
lobstah doctor [--json]                  # check this machine, read only
lobstah version
lobstah help [<command>]
```

### Internal commands

Lobstah runs these inside a session. Do not run them by hand.

```sh
lobstah hook                             # read one Claude hook event on stdin, always exit 0
lobstah runtime --task-id <id> --runtime-id <id> -- <claude...>   # run Claude in the tmux pane
```

### Notes

- `daemon --detached` starts the daemon in the background, with output in `logs/daemon.log`, and returns when it answers (up to 5 s). It exits 0 when a daemon already runs. The child has its own process group, not its own session.
- `restart` sends SIGTERM to the daemon, waits up to 15 s for it to exit, then starts the user service or a detached daemon and waits up to 15 s. It never kills a tmux session. With no daemon it prints `no daemon is running, nothing to restart`.
- Each session runs `lobstah runtime`, which runs Claude as a child process. A clean exit marks an open task done. Any other exit leaves it open.
- `attach` needs a terminal. It joins the live session. With no live session, it starts one that resumes Claude.
- `attach`, `stop`, `esc` and `delete` with no task open a full-screen picker on a terminal. Type to filter. Down or Enter moves to the list, Enter picks, Ctrl-A shows finished tasks (`attach` and `delete` only), Esc or Ctrl-C cancels (exit 0). Without a terminal they use the numbered selector. `attach` reopens a done or archived pick. `delete` still asks after the pick. Set `NO_COLOR` for plain output.
- In the picker, Space on a row opens a preview of its recent turns and live pane. PageUp, PageDown, Up, Down, Home and End scroll; `/` or `?` searches, `n` and `N` jump; Esc, Ctrl-C or Space go back; Enter attaches.
- In the picker, Ctrl-R renames the row (Enter saves, Esc cancels). Ctrl-D deletes it: the picker shows the turns, the folder and the age, and only a single `y` or `Y` deletes. A task with Claude working in it is refused; use `lobstah delete`. Ctrl-F searches session text through the daemon and shows each match with a snippet; press it again for the title filter.
- `stop` never asks. `attach` resumes the task later.
- `esc --restart` also stops and resumes the session, for a session that hangs.
- `delete` and `purge` keep the task folder. `purge` skips imported tasks and tasks with a folder.
- `delete --yes` and `delete --json` need a task. Without a terminal and without `--yes`, `delete` and `purge` change nothing.
- `import` copies into a new `state.db`. It stops when a daemon runs, and it refuses a target that already holds tasks. `--dry-run` writes nothing. `--no-chat` leaves out the Telegram topics and the update offset.
- A daemon start or stop never kills a tmux session.
- `sync` never kills or creates a session.
- The daemon writes `claude-settings.json` in the config directory at start.

## Service

`lobstah setup` installs `lobstah daemon` as a service and starts it.

- Linux: a systemd user unit, `lobstah.service` by default, in `~/.config/systemd/user`. Setup runs `systemctl --user daemon-reload` and `systemctl --user enable --now`.
- macOS: a launchd agent in `~/Library/LaunchAgents`.

The service restarts the daemon after a failure and writes `daemon.log`. Stopping the service leaves tmux and Claude running. `--label` sets the unit name or the launchd label. `LOBSTAH_SERVICE_LABEL` does the same. `--remove` unloads the job and deletes its file. `--dry-run` prints the file and the commands and changes nothing.

Setup then offers the Telegram step. `--non-interactive` skips it.

`lobstah doctor` checks the binary, the config and state directories, `tmux`, `claude`, the daemon and the database. It also checks the search index and the recorded predictions. A stale index or an overdue prediction is a warning, never a failure. It also checks the tmux server and options, `claude-settings.json`, `PATH`, the service, `config.yaml` and Telegram. It exits 1 when a required check fails.

## Configuration

The daemon reads `config.yaml` in the config directory. A missing file means all defaults. A bad value is an error that names the key and the line.

| Key | Default | Meaning |
|---|---|---|
| `workspace.tasks` | unset | Tasks root. Unset turns task folders off. |
| `workspace.task_directory` | `{date}-{slug}` | Folder name template. |
| `tasks.create_folder` | `on_demand` | `on_demand` or `always`. |
| `tasks.archive_folder` | `true` | Move the folder when a task is archived. |
| `tasks.archive_dir` | `{tasks}/archive/{yyyy}` | Archive location. Tokens: `{tasks}`, `{yyyy}`, `{mm}`. |
| `tasks.rename_folder` | `true` | Rename the folder when a task is renamed. |
| `telegram.enabled` | `true` | Turn Telegram on. |
| `telegram.poll` | `true` | Start polling. Needs `enabled`, both ids and a token; with any of them missing the daemon starts and does not poll. `false` turns polling off. |
| `telegram.user_id` | unset | Your Telegram user id. |
| `telegram.chat_id` | unset | The forum chat id. |
| `telegram.permission_cards` | `true` | Answer permission requests from Telegram. `false` turns the cards off. |
| `telegram.token_file` | `~/.config/lobstah/telegram.token` | Path of the bot token file. |
| `telegram.close_finished_topics_after` | `240h` | Age at which `maintain` closes the topic of a finished task. `0` turns it off. |
| `recovery.terminal_presence` | `5m` | How long a terminal counts as active. `0` turns presence routing off. |
| `agent.workspace` | `<config dir>/workspace` | Folder of the agent files. `LOBSTAH_AGENT_WORKSPACE` overrides it. Read by the snapshot loader; no hook uses it yet. |
| `agent.identity` | `true` | Turn the session-start snapshot on. |
| `agent.long_term_memory` | `true` | Include `MEMORY.md`. |
| `agent.daily_memory_days` | `2` | Days of `memory/YYYY-MM-DD.md`, today first. `0` means none. Not negative. |
| `agent.related_work` | `true` | Add a block of matching earlier task folders to the prompt hook. Send nothing when off. |
| `agent.bootstrap_max_chars` | `20000` | Most characters from one file. At least 1 when `identity` is on. |
| `agent.user_max_chars` | `4000` | Most characters from `USER.md`. At least 1 when `identity` is on. |
| `agent.bootstrap_total_max_chars` | `60000` | Most characters from all files. At least `bootstrap_max_chars` when `identity` is on. |

The bot token lives in its own file, never in `config.yaml`. The file must have mode `0600`. `LOBSTAH_TELEGRAM_TOKEN_FILE` overrides `telegram.token_file`.

| What | Default | Override |
|---|---|---|
| Config directory | `~/.lobstah`, or an existing `$XDG_CONFIG_HOME/lobstah` (default `~/.config/lobstah`) | `LOBSTAH_CONFIG_DIR` |
| State directory | `~/.local/state/lobstah` | `LOBSTAH_STATE_DIR`, `XDG_STATE_HOME` |

When both `~/.lobstah` and the legacy `~/.config/lobstah` exist, `~/.lobstah` wins.

## Reminders

- `lobstah maintain` delivers due reminders, then stops reminder sessions that sit idle. A stopped task stays open.
- A due reminder waits when its task needs recovery or its last turn failed. `maintain` says so.
- `maintain` also queues the close of finished Telegram topics.
- `stale` lists open tasks idle for `--stale-after` (21 days by default; a number is days, or a duration of at least `1h`). It is read-only. It uses `updated_at`, because the Rust daemon's task view has no `last_activity_at`.
- `folders` lists task folders whose `Status:` line is open and whose date is older than that. It reads `workspace.tasks` and changes nothing.
- `index` rebuilds the search index through the daemon (`search.reindex`). `links` counts `[[target]]` references in the task folders and the agent workspace and lists the top 10 dangling targets. It stores nothing. With `--dry-run`, `index` and `links` do nothing and report `skipped`.
- A failed phase prints `failed` and the later phases still run. `bets` is not built.
- `--phase` takes `reminders`, `idle-sessions` or `topics`. Any other phase name prints `<name>: not built`.

Times are UTC. No timer runs `maintain`. Run it by hand or from your own timer.

## Development

```sh
make check
```

This runs format, clippy, tests and three repo checks. The workspace has one library crate per capability in `crates/` and the `lobstah` tool in `tools/`. Read [AGENTS.md](AGENTS.md) for the
crate map and conventions.

## License

Licensed under either of [Apache License, Version 2.0](LICENSE-APACHE) or
[MIT license](LICENSE-MIT) at your option.
