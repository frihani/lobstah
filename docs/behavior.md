# Behavior rules

See the root [AGENTS.md](../AGENTS.md) for build commands, crates and conventions.
Read these rules before you change task state, sessions, hooks, the daemon or Telegram.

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
  `LOBSTAH_NO_AUTOSTART=1` turns this off. `find`, `maintain`, `doctor`, `hook`, `setup` and `restart` never start one.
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
- Service label (`crates/lobstah/src/installed.rs`): `setup` and `doctor` pick the label from `--label`, then `LOBSTAH_SERVICE_LABEL`,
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
