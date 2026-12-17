# lobstah

Run many Claude Code tasks on one machine. Control each one from a terminal or a Telegram topic.

A local daemon keeps task state in SQLite. Each task runs the real interactive `claude` in its own tmux session.

## Why lobstah

I run several Claude Code sessions at once, one for each piece of work. I wanted
each one to keep its identity: the task, its history, its folder and its place in
my chat. I also wanted to leave my desk and keep working from my phone.

Other tools take the broad route. They run many kinds of coding agents across
machines, remote hosts and phones. Lobstah is an opinionated agent and narrow
on purpose.

- One agent: the real interactive `claude`, never a headless wrapper.
- One machine and one user. No server and no network listener.
- The task is the unit of work. It outlives the terminal, the agent session and
  a daemon restart. Only the user marks it done.
- The terminal and a Telegram threaded topic are peers. Either one drives the same task.
- The agent has a persona and a memory, so every session starts as the same
  assistant.

## Status

Early utility software. It is built for one user on one machine. Currently able
to run on Linux and macOS.

Lobstah started in February 2026 as an OpenClaw workspace for a personal
assistant. A Go version followed in September. This Rust rewrite began in
December.

## Features

- Follow what Claude does through its hook events, not by reading the terminal.
- Run as a systemd user service on Linux or a launchd agent on macOS.
- Keeps sessions synchronized with a Telegram bot, in threaded topics.
- Answer permission, question and plan cards from Telegram.
- `lobstah setup` installs the service and `lobstah doctor` checks it.
- `lobstah attach <task>` picks up any task where you left it. It joins the live session, resumes a stopped Claude session by its exact id, or reopens a done or archived task.
- `lobstah remind` records a reminder. `lobstah maintain` delivers the due ones when you run it, by hand or from your own timer.
- `lobstah find` to search finished turns and task documents.
- `lobstah recover` shows interrupted work and resumes it after you choose.

## Requirements

- Claude Code, with `claude` on your `PATH`.
- `tmux` for window session management
- The Rust toolchain pinned in `rust-toolchain.toml`. With `rustup`, the first `cargo` command in the directory installs it.
- A C compiler. SQLite is compiled from source.

## Quick start

```sh
git clone https://github.com/frihani/lobstah
cd lobstah
make install      # cargo install --locked --force --path tools/lobstah
lobstah setup     # install and start the daemon service, then offer the Telegram step
lobstah new       # start a task in this directory and attach
lobstah doctor    # check this machine
```

Run `lobstah help` or `lobstah help <command>` for the full list.

## Telegram

A Telegram topic is a second control surface for a task. Tasks live as topics in your private chat with the bot.
Polling starts only when `telegram.enabled`, both ids and a token file are set.

1. Open @BotFather in Telegram and send `/newbot`. Keep the token it returns.
2. In @BotFather, choose the bot, then Bot Settings, Threads Settings, and turn on Threaded Mode.
3. Run `lobstah setup`. At the Telegram step, paste the token and send `/start` to the bot when asked.
   Setup reads your user id and the chat id from that message. After you confirm with `y`, it writes the token file and the config.
4. Setup prints a hint if Threaded Mode is still off.
5. Restart the daemon with `lobstah restart`, then run `lobstah doctor` to check the Telegram settings.

The token file is `~/.config/lobstah/telegram.token` unless `telegram.token_file` or `LOBSTAH_TELEGRAM_TOKEN_FILE` says otherwise.
It must have mode `0600`. To set it up by hand, write the token to that file, run `chmod 600` on it, and set
`telegram.enabled: true`, `telegram.user_id` and `telegram.chat_id` in `config.yaml`.

Behavior:

- A message in General creates a task and its topic. A message in a topic goes to Claude.
- Claude's text shows in the topic as the turn runs.
- Commands: `/tasks`, `/new`, `/help`, `/status`, `/done`, `/archive`, `/reopen`, `/stop`, `/esc`, `/rename`, `/star`, `/unstar`, `/run`, `/recover` and `/restart`. Other slash commands go to Claude as typed.
- A typing indicator shows while Claude works. The topic icon shows the task state.
- After a daemon restart, General gets a summary of interrupted tasks.
- Permission, question and plan cards let you answer from the phone. `telegram.permission_cards: false` turns them off.
  A waiting card moves to the terminal when you are active there.
- `/delete` and `/purge` have no Telegram path. They stay in the terminal.

## Security model

- The daemon listens only on an owner-only Unix socket. It has no network listener.
- The bot token lives in its own `0600` file, never in `config.yaml`, the database or the logs.
- Telegram accepts one user in one chat. Any other sender is ignored.
- All text sent to Telegram passes redaction.
- A card never offers always-allow. It offers `Allow once` and `Deny` only.
- `lobstah hook` always exits 0, so a broken daemon never blocks Claude.

## Not built

- A timer that runs `lobstah maintain`.
- A status message per topic, and the `notifications` config block.

## Usage

A `<task>` is a task id, a short id, a slug or part of the title. Many commands take the task of the current terminal when you omit it. Lobstah reads it from `LOBSTAH_TASK_ID`.

An unknown command or flag exits 2. Any other failure prints `lobstah: <message>` and exits 1. Task commands start a daemon when none answers: they ask the user service first, then spawn a detached daemon, and wait up to 5 s. `find`, `maintain`, `doctor`, `hook`, `setup`, `import` and `restart` never start one. Set `LOBSTAH_NO_AUTOSTART=1` to turn this off.

### Tasks

```sh
lobstah                                  # print help
lobstah new [--no-attach] [--cwd <dir>] [--json] [-- <claude args>]   # start a task and attach
lobstah lead [claude flags] "<prompt>"   # new with --agent lead and a queued first prompt
lobstah list [--json] [--all]            # --all adds done and archived tasks
lobstah rename <task> <title...>
lobstah done [<task...>] [--current] [--force]    # mark done, stop its session. No task: pick one
lobstah archive [<task...>] [--current] [--force] # archive, stop its session. No task: pick one
lobstah reopen [<task...>]               # back to open, session not restarted. No task: pick one
lobstah delete [<task...>] [--yes] [--json]   # remove rows and session, keep the folder, ask first. No task on a terminal: pick one, then ask
lobstah purge [--yes] [--json]           # delete finished tasks never prompted, ask first
lobstah keep [<task...>] [--json]        # make the task folder and task.md, print the path
lobstah learn -t <type> [-c 1-10] [-s <source>] [--task <task>] <text...>   # append one entry to memory/YYYY-MM-DD.md in the agent workspace
lobstah import --from <db> [--dry-run] [--skip-invalid] [--no-chat]   # copy tasks and history once from the database of the earlier Go version
```

`lobstah lead` starts a planning session that splits the work, delegates it to `worker` agents and has a `reviewer` agent check each result. It needs an agent file named `lead.md` in `~/.claude/agents` or in a `.claude/agents` folder above the current directory. Without it, the command fails. `lobstah setup` writes `lead.md`, `worker.md` and `reviewer.md` to `~/.claude/agents` when they are missing, and never overwrites one. Claude's own default model plans. Set `tasks.lead_model` to name another, or pass `--model` for one task. The worker and reviewer models are set in their own files.

`--force` stops a task while Claude is working. `--current` uses the task of this terminal. Lobstah sets `--resume` itself, so `new` refuses it in the Claude arguments.

### Sessions

```sh
lobstah attach [<task...>]               # attach this terminal; reopen a done task, resume Claude if the session is gone; no task opens the picker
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
```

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
- `attach`, `stop`, `esc` and `delete` with no task open a full-screen picker on a terminal. Type to filter. Down or Enter moves to the list, Enter picks, Ctrl-A shows finished tasks (`attach` and `delete` only), Esc or Ctrl-C cancels (exit 0). Without a terminal they use the numbered selector. `attach` reopens a done or archived task. `delete` still asks after the pick. Set `NO_COLOR` for plain output.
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
| `tasks.lead_model` | none | The planning model of `lobstah lead`. None means Claude's default. |
| `telegram.enabled` | `true` | Turn Telegram on. |
| `telegram.poll` | `true` | Start polling. Needs `enabled`, both ids and a token; with any of them missing the daemon starts and does not poll. `false` turns polling off. |
| `telegram.user_id` | unset | Your Telegram user id. |
| `telegram.chat_id` | unset | The chat id: your private chat with the bot. |
| `telegram.permission_cards` | `true` | Answer permission requests from Telegram. `false` turns the cards off. |
| `telegram.token_file` | `~/.config/lobstah/telegram.token` | Path of the bot token file. |
| `telegram.close_finished_topics_after` | `240h` | Age at which `maintain` closes the topic of a finished task. `0` turns it off. |
| `recovery.terminal_presence` | `5m` | How long a terminal counts as active. `0` turns presence routing off. |
| `agent.workspace` | `<config dir>/workspace` | Folder of the agent files. `LOBSTAH_AGENT_WORKSPACE` overrides it. The `SessionStart` hook reads it. |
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
- `stale` lists open tasks idle for `--stale-after` (21 days by default; a number is days, or a duration of at least `1h`). It is read-only and uses `updated_at`.
- `folders` lists task folders whose `Status:` line is open and whose date is older than that. It reads `workspace.tasks` and changes nothing.
- `index` rebuilds the search index through the daemon (`search.reindex`). `links` counts `[[target]]` references in the task folders and the agent workspace and lists the top 10 dangling targets. It stores nothing. With `--dry-run`, `index` and `links` do nothing and report `skipped`.
- `bets` lists open predictions past their date. It never settles one.
- A failed phase prints `failed` and the later phases still run.
- `--phase` takes `stale`, `folders`, `index`, `links`, `bets`, `reminders`, `idle-sessions` or `topics`. Repeat it to run several.

Times are UTC. No timer runs `maintain`. Run it by hand or from your own timer.

## Development

Run `make check` before every commit. Read [CONTRIBUTING.md](CONTRIBUTING.md), [ARCHITECTURE.md](ARCHITECTURE.md) and [AGENTS.md](AGENTS.md).

## License

MIT OR Apache-2.0. See [LICENSE-MIT](LICENSE-MIT) and [LICENSE-APACHE](LICENSE-APACHE).
