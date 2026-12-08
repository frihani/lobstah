# lobstah-e2e

A black-box suite. It starts a `lobstah` binary as a separate process and checks what a user sees.
It works with any build of the binary, so it can compare two implementations.

Stage 1 covers the daemon, the CLI and the socket protocol.
It never creates a task and never starts tmux.

Stage 2 covers the task lifecycle: create, hooks, rename, done, reopen, archive, delete and daemon restart.
It needs a fake `claude` and a private tmux server. The cases are in `tests/tasks.rs`.

Stage 3 covers the Claude settings file, the hook command in it, and the session wrapper.
It runs `lobstah runtime` inside tmux. The cases are in `tests/settings.rs`.
They record what the Go original does, and they are the contract for the next Rust slice.

Stage 4 covers resume of a task's Claude session: attach, reopen, and recovery after the session or the daemon went away.
The cases are in `tests/resume.rs`. They call the `task.attach` RPC, which the `attach` command calls before it attaches a terminal.
The tests never attach a terminal. The fake claude logs its arguments, so a case can tell `--resume <id>` from `--session-id <id>`.
These cases also record what the Go original does, and they are the contract for the next Rust slice.

Stage 5 covers the `recover` command, which is the `task.recover` RPC, and launch arguments that survive a resume.
The cases are in `tests/recover.rs` (v01 to v20).
They check that a report changes nothing, that `recover` resumes the same Claude session, and that `leave` changes no state.
They check the unknown and done task errors, the CLI report, and the extra Claude arguments after stop, restart and recover.
The original and the Rust binary both run these cases.
Case v03 records that `leave` does not clear interrupted work. The state rules forbid that change.
Cases v10 to v13 cover `recover` with no selector: the summary list and the bare command output.
Case v14 covers `recover` on a stopped task. It resumes the same session and sets no recovery state.
Cases v06 and v13 differ by binary: the original reads stdin, the Rust command does not without a terminal.
Cases v15 to v20 skip for the original. They cover recover with no terminal, `--yes` with several tasks, and the turn after a resume.
The harness has `cli_stdin`, which puts a line on stdin as a file, so it is not a terminal.

Stage 6 covers `lobstah import`, a one-time copy of tasks and history from an original database into a new one.
The cases are in `tests/import.rs` (m01 to m12). The original cannot run them, because it has no import command.
Each case builds a source database first. The original binary runs in its own sandbox, then its daemon stops and its tmux server ends.
The binary under test imports into a second sandbox. The Rust daemon then lists the result.
The cases check the imported values, the resume of an imported session, and that the source files never change.
They check `--dry-run`, the summary counts, and each refusal.
The refusals are: target holds tasks, tmux session exists, working turn, and a bad `--from` file.
They check that a second import is refused and that nothing is left behind.
They check that an interrupted task stays interrupted work.
The expected messages are constants at the top of `tests/import.rs`.
The case file skips when `LOBSTAH_ACC_GO_BIN` is unset or `LOBSTAH_ACC_ORIGINAL=1`.

Stage 7 covers `lobstah setup`, which installs the daemon as a launchd agent or a systemd user unit.
The cases are in `tests/setup.rs` (u01 to u35). Every run uses a fake service manager and a service directory inside the sandbox. `setup` and `doctor` find a service installed under another label (flag, then `LOBSTAH_SERVICE_LABEL`, then the one installed service, then the default).
No case calls a real one. Expectations follow the current OS. The cases skip when `LOBSTAH_BIN` is unset or `LOBSTAH_ACC_ORIGINAL=1`.

Stage 8 covers `lobstah new`, which creates a task through `task.create`.
The cases are in `tests/create.rs` (c01 to c16). The harness has no terminal, so `new` never attaches. Output goes to a file.
They check the task and its fake claude launch, the arguments after `--`, and every refused Claude flag.
They check that the daemon refuses the same flags in a raw `task.create`, with a message that names the flag.
They check the missing daemon error, nested runs, `--cwd`, `--json`, and that launch arguments replay on a later resume.
A value that starts with a dash is written as `--flag=value`, for example `--append-system-prompt=-p`. A separate value that equals an owned flag is refused.
Stage 8 also refuses `-w`, `--worktree` and `--tmux`. The message for a worktree flag says to make the worktree first and pass it with `--cwd`.
They skip when `LOBSTAH_BIN` is unset or `LOBSTAH_ACC_ORIGINAL=1`.

Stage 9 covers the tmux options file `<config dir>/tmux.conf` and `done --current` or `archive --current`.
The cases are in `tests/tmuxconf.rs` (x01 to x24). They check the file mode, text and rewrite rules, and that the daemon's server shows the options and the `D` binding.
They check a server that ran before a daemon restart, a clipboard tool found on the sandbox `PATH` (Linux only), and that `~/.tmux.conf` and the default tmux server are not used.
They check `--current` with and without `LOBSTAH_TASK_ID`, with a task argument, and the question for a working turn.
The harness reads tmux options only through `show-options -g`, `show-options -s` and `list-keys -T prefix`.
`Sandbox::cli_free_input` runs a command with text on stdin.
They skip when `LOBSTAH_BIN` is unset or `LOBSTAH_ACC_ORIGINAL=1`. None runs against the original.

Stage 10 covers `lobstah doctor [--json]`, a read-only check of the machine.
The cases are in `tests/doctor.rs` (d01 to d22). They check a running daemon, a down daemon, a missing `tmux` or `claude`, an old `tmux -V`, a settings or service file that names another binary, a missing service file, PATH shadowing, the `--json` shape, a state dir with a wrong mode, a `claude` that hangs, and a service installed under a custom label.
They also check that the sandbox tree is unchanged and no tmux server appears, and that a marker in a config file is never printed.
`Sandbox::doctor` runs `doctor` with a cleared environment. It takes only `doctor` and `--json`, and every path stays inside the sandbox. It does not need a daemon.
They skip when `LOBSTAH_BIN` is unset or `LOBSTAH_ACC_ORIGINAL=1`. None runs against the original.

## Run it

```sh
LOBSTAH_BIN=<path to binary> make acceptance          # stages 1 to 10
LOBSTAH_BIN=<path to binary> LOBSTAH_ACC_GO_BIN=<path to original> make acceptance-stage11   # guard tests, stages 1 to 11
LOBSTAH_BIN=<path to binary> LOBSTAH_ACC_GO_BIN=<path to original> make acceptance-stage9   # guard tests, stages 1 to 9
LOBSTAH_BIN=<path to binary> LOBSTAH_ACC_GO_BIN=<path to original> make acceptance-stage8   # guard tests, stages 1 to 8
LOBSTAH_BIN=<path to binary> LOBSTAH_ACC_GO_BIN=<path to original> make acceptance-stage7   # guard tests, stages 1 to 7
LOBSTAH_BIN=<path to binary> LOBSTAH_ACC_GO_BIN=<path to original> make acceptance-stage6   # guard tests, stages 1 to 6
LOBSTAH_BIN=<path to binary> make acceptance-stage5   # guard tests, stages 1 to 5
LOBSTAH_BIN=<path to binary> make acceptance-stage4   # guard tests, stages 1 to 4
LOBSTAH_BIN=<path to binary> make acceptance-stage3   # guard tests, stages 1 to 3 only
LOBSTAH_BIN=<path to binary> make acceptance-stage2   # guard tests, stage 1 and stage 2 only
LOBSTAH_BIN=<path to binary> make acceptance-stage1   # guard tests and stage 1 only
```

A binary that has no task support yet can pass `acceptance-stage1` only.

`LOBSTAH_BIN` is the absolute path of the binary under test.
Without it, `make check` still passes. The acceptance tests return early and the guard tests run.

Set `LOBSTAH_ACC_ORIGINAL=1` when the binary under test is the Go original.
Case s07 then expects the original behavior: a failing exit marks the task DONE.
Without it, s07 expects the rewrite behavior: the task stays OPEN. The test process reads it. The binary does not.

Set `LOBSTAH_ACC_GO_BIN` to the absolute path of the Go original. Stage 6 (`tests/import.rs`) reads it to build source databases. Stage 16 (`tests/moves.rs`, w19 to w22) reads it to build adopted imports. The `acceptance-stage6` to `acceptance-stage11` targets need it because they also run the import suite.
The harness checks that the path is absolute and names a file. Stage 6 cases skip when it is unset.
They also skip when `LOBSTAH_ACC_ORIGINAL=1`, because the original has no import command.
The original starts through the same spawn function as the binary under test. A parameter picks the binary.

Set `LOBSTAH_ACC_DIR` to choose where sandboxes go.
The default is a directory under the cargo target directory.
The path must be short, because a Unix socket path has a length limit.
The suite refuses a socket path longer than 100 bytes.

## Isolation rules

The suite may run on a machine that has a live daemon. These rules protect it.

1. Three places start a process: `Sandbox::spawn_with` for a lobstah binary, `tmux_run` for tmux, and `/bin/kill` to stop the daemon.
2. That function clears the environment and sets a fixed list of 15 variables. A `setup` run adds the fake service manager, the service directory, and two optional variables.
3. Each test creates a fresh sandbox directory under the base directory.
4. HOME, the config, state, workspace and tmux directories, and the socket all sit inside the sandbox.
5. PATH holds one directory with links to `tmux` and `git`. It has no `systemctl`, `launchctl`, `claude` or `lobstah`.
6. Telegram is disabled. The tmux socket name is unique.
7. The harness refuses a base that is the real home directory or is in or under a refused location. The list is below.
8. The harness refuses a socket path that equals the live socket.
9. The daemon starts first. Before each CLI call the harness sends `daemon.ping`. It refuses the call if the daemon does not answer. The `daemon`, `version` and `import` commands skip this gate. So does `Sandbox::cli_free`, which stage 8 uses for the missing daemon case.
10. `Sandbox::cli` refuses `setup`, `restart`, `doctor`, `lead`, `run` or `ensure`. Only `Sandbox::setup` runs `setup`, and only with a fake service manager inside the sandbox. It never sends SIGHUP.
11. A guard value stops each daemon when the test ends, even after a failure. The sandbox is then removed.

## The tmux rule

The daemon starts tmux itself, on a private socket named `acc-<sandbox name>` in a tmux directory inside the sandbox.
The harness runs tmux through one function, `tmux_run`. It clears the environment and sets only `TMUX_TMPDIR`.
It passes `-L <name>`. It refuses unless all of these hold:

- The name starts with `acc-` and has more after the prefix. It refuses `lobstah` and the empty name.
- `TMUX_TMPDIR` and the tmux binary sit inside the sandbox.
- The subcommand is `list-sessions`, `has-session`, `capture-pane`, `kill-session`, `kill-server`, `show-options` or `list-keys`.
- The arguments match the subcommand. `list-sessions` and `kill-server` take none. `show-options` takes `-g` or `-s` only. `list-keys` takes `-T prefix` only.
  `has-session` and `kill-session` take `-t <target>`. `capture-pane` takes `-t <target>` and an optional `-p`.
- A target is one or more letters, digits, `.`, `_`, `:` or `-`. It does not start with `-`.

`tmux_check` holds these checks as a pure function. It returns a typed reason, and each guard test asserts the reason.
There is no separate chain check, because the argument rule already refuses `;` and newlines.

`kill-session` exists for stage 4. A case uses it to make a task's session vanish without the daemon acting.
This imitates a reboot or a crashed session. It runs on the sandbox socket only, with the same target rule.

On drop, the sandbox stops the daemon, runs `kill-server` on its private socket, then removes its directory.

## The fake claude

`Sandbox::install_fake_claude` writes a small shell script at `LOBSTAH_CLAUDE_PATH`, inside the sandbox.
It appends its arguments to a log file, then waits until stdin closes.
The log has one argument per line, then a line that holds `---`.
A newline inside an argument is written as the two characters `\n`. The real `claude` never runs.
`Sandbox::hook` runs `<binary> hook` with a JSON payload on stdin.
For that one call it adds `LOBSTAH_SOCKET`, `LOBSTAH_TASK_ID` and `LOBSTAH_RUNTIME_ID`.
It refuses a socket that is not the sandbox socket. Tests read the session id from the log and send the hooks themselves.
Every task working directory is inside the sandbox.

## The second fake claude

`Sandbox::install_exiting_claude(code)` writes a variant for the wrapper cases.
It logs its arguments like the first fake. It then logs its parent command line with `/bin/ps -ww -o args= -p $PPID`.
It polls for a marker file, then exits with `code`. The test creates the marker.
It uses only absolute paths to standard tools and writes only inside the sandbox.
A guard test checks this. No tmux form was added. Cases that need `send-keys` are designed another way.

## Refused base locations

The harness compares canonical paths, one component at a time. It refuses `/` and any path in or under:

- `/tmp`, `/var/tmp`, `/private/tmp` and `/private/var/tmp`, and their canonical forms.
- `~/.lobstah`, `~/.local/state/lobstah` and `~/.config/lobstah`.

The harness checks the base before it creates anything.
It checks again after it creates the base, so a planted symlink cannot move the sandbox root.

A test run killed hard can leave a daemon and a sandbox directory behind.
Find the daemon with `ps -eo pid,args | grep <base directory>`, stop it with `kill <pid>`, then delete the sandbox directory.

The guard tests in `tests/guards.rs` check these rules and need no binary.

## Layout

- `src/sandbox.rs`: sandbox, environment list, checks, the spawn function, `cli`.
- `src/tmux.rs`: the one tmux function.
- `src/fake.rs`: fake claude and hook sender.
- `src/daemon.rs`: start, wait for ping, stop.
- `src/rpc.rs`: one JSON request per connection over the socket.
- `src/service.rs`: the fake service manager and `Sandbox::setup`.
- `src/cli_free.rs`: `Sandbox::cli_free`, a CLI call with no daemon check.
- `tests/guards.rs`: guard tests.
- `tests/acceptance.rs`: stage 1 cases.
- `tests/tasks.rs`: stage 2 cases.
- `tests/settings.rs`: stage 3 cases (s01 to s09).
- `tests/resume.rs`: stage 4 cases (r01 to r11). Cases r10 and r11 skip for the Go original, which resends the first prompt on resume.
- `tests/recover.rs`: stage 5 cases (v01 to v20).
- `tests/import.rs`: stage 6 cases (m01 to m12).
- `tests/setup.rs`: stage 7 cases (u01 to u35).
- `tests/create.rs`: stage 8 cases (c01 to c16).
- `tests/doctor.rs`: stage 10 cases (d01 to d22).
- `tests/title.rs`: stage 11 cases (n01 to n14). Title and slug come from the first `UserPromptSubmit`. They skip when `LOBSTAH_ACC_ORIGINAL=1`.
- `tests/run.rs`: stage 13 cases (r01 to r16). The reply a `Stop` hook carries, the stored replies, and `lobstah run --list`. They skip when `LOBSTAH_ACC_ORIGINAL=1`. Run with `make acceptance-stage13`. `Sandbox::cli_run` refuses the Go binary (`LOBSTAH_ACC_GO_BIN` path) and any binary whose `version` is not the Rust build's one line.
- `tests/folders.rs`: stage 12 cases (f01 to f18). The config file and the planned task folder path. The daemon creates nothing on disk. They skip when `LOBSTAH_ACC_ORIGINAL=1`. Run with `make acceptance-stage12`.
- `tests/keep.rs`: stage 14 cases (k01 to k22). `lobstah keep`, `task.md`, the first prompt, `done` and `reopen` on the file, `create_folder: always`, and replies deleted on archive. Each test gives the daemon a tasks root inside the sandbox, and `Sandbox::assert_inside` checks it. They skip when `LOBSTAH_ACC_ORIGINAL=1`. Run with `make acceptance-stage14`. `Sandbox::cli_keep` runs only `keep`, with `LOBSTAH_TASK_ID` when asked, and refuses the Go binary.

## Stage 15: `run` sends a command into a pane

The cases are in `tests/runsend.rs` (s01 to s18). They skip when `LOBSTAH_ACC_ORIGINAL=1`: the Go original has no `run --pick`, and its `run` executes a shell command.
`Sandbox::install_recording_claude` writes a fake claude that turns bracketed paste on and records its pane input in `claude-input-<task id>.log`.
`Sandbox::pane_input(task_id)` reads it, so a case asserts the exact bytes: `ESC[200~! command ESC[201~` and a newline.
The harness tmux helper allows one more read-only call, `list-buffers -F #{buffer_name}`, so a case checks that no buffer is left.
`cli_run` is the only way to start `run`. Its guard is unchanged: Rust binary only, checked by path and by `version`. stdin is closed, so no case reaches the terminal prompt.
New rule: a case that sends must use the recording fake and the sandbox socket (its name starts with `acc-`). The terminal path is not covered here.

## Stage 16: folder moves on archive, reopen and rename

The cases are in `tests/moves.rs` (w01 to w22). They skip with an early return when `LOBSTAH_ACC_ORIGINAL=1`: the Go original moves folders by its own rules.
Each case builds a tasks root and an `outside` folder inside the sandbox. It lists the tree before and after, and ends with `assert_inside` on both.
The cases cover the move, the restore, each guard (symlink folder, symlink archive part, clash, foreign `task.md`, `living`, archive dir outside the root) and the rename rules.
Cases w19 to w22 build an adopted import with `build_adopted` (`src/adopted.rs`). It runs the Go original to make two Go folders, then imports them.
The original writes no `Task:` line, so the helper adds `Task: <short id>` after `Origin:`. Then only the adopted flag can stop a move.
Each case first asserts that every other guard passes. Case w22 archives a Rust task in the same root: it moves, and the adopted one stays.
The adopted flag is read with the `sqlite3` tool in read-only mode, so the tool must be on the PATH. Run it with `make acceptance-stage16`.

## Stage 17: stop and esc

`tests/stopesc.rs` has 19 cases, e01 to e19. They run `lobstah stop` and `lobstah esc` through `Sandbox::cli_stopesc`.
That call refuses the Go original, a binary whose `version` output is not the Rust build's, and any other subcommand.
The fake claude from `install_raw_recording_claude` sets the pane to raw mode, so Ctrl-C arrives as the byte 0x03 in the pane log.
The command sends Ctrl-C only. A lone ESC byte is never sent. A case compares all pane bytes with the single byte 0x03.
Claude Code runs no hook for an interrupt, so `esc` sets WAITING itself and returns at once (e12, e17). `esc --restart` restarts (e15, e18). A working task with no session fails with exit 1 (e19).
Every case returns early when `LOBSTAH_ACC_ORIGINAL=1`: the original has other rules for both commands.
Run it with `make acceptance-stage17`.

## Stage 18: sync

`tests/sync.rs` has 16 cases, y01 to y16. They run `lobstah sync` through `Sandbox::cli` and end a session with `kill-session` on the sandbox socket.
They cover an idle and a working task whose session ended, the resume after it, `--dry-run`, a healthy task, a second pass, `--json`, no tmux server, and the session tags.
The harness allows one more read-only call: `list-sessions -F` with the exact tagged format. `guards.rs` still refuses any other format.
Tier 1, tier 3 and the DONE task with a live session (rule 11) have no case: the first two are not built, and the daemon kills the session on done. A unit test covers rule 11.
Every case returns early when `LOBSTAH_ACC_ORIGINAL=1`: the original has other texts and fields.
Run it with `make acceptance-stage18`.

## Stage 19: delete

`tests/delete.rs` has 19 cases, z01 to z19. They run `lobstah delete` through `Sandbox::cli` and `Sandbox::cli_stdin`, and `task.delete` through `Sandbox::rpc`.
They cover the first call, no terminal, `--yes`, an idle and a working task, a done, an archived and a folderless task, a task that needs recovery, and adopted Go tasks.
They also cover an unknown selector, `--yes` with no task, another task left alone, the daemon log, a second delete, an ambiguous selector, later commands and `--json`.
Cases z01, z02, z04, z10, z11 and z16 compare the task rows, the sessions and the whole tasks root before and after.
Cases z05 and z06 compare the whole root. Cases z03 and z09 compare the one deleted folder. Case z12 compares the other task's folder.
Cases z07, z08 and z14 check that the root is empty. Cases z13, z15, z17 and z18 check that it is not empty.
The folder is never removed in this slice.
A case reads the sandbox database with the `sqlite3` tool in read-only mode (`.dump`) and checks that no row names the task.
`run` is not run after a delete: the harness never runs it. RPC calls stand for the commands that name a missing task.
Every case returns early when `LOBSTAH_ACC_ORIGINAL=1`: the original also deletes the folder and words its report in other ways. Case z09 also needs `LOBSTAH_ACC_GO_BIN`.
Run it with `make acceptance-stage19`.

## Stage 20: purge

`tests/purge.rs` has 18 cases, p01 to p18. `tests/purge2.rs` has case p19. They run `lobstah purge` through `Sandbox::cli` and `Sandbox::cli_stdin`, and `task.purge` through `Sandbox::rpc`.
An eligible task has turn NEW and is DONE or ARCHIVED. The cases make one with no prompt, then run `done` or `archive`. Case p18 uses `new --no-attach`.
They cover the first call, no terminal, `--yes`, an open NEW task, a done task with a prompt, an archived NEW task and a NEW task that `keep` gave a folder (p07).
They also cover the whole tasks root, another task's session, a confirmed call with a not eligible id, a short id or a title, a reopen between the two calls, no candidates, an empty list, `--json`, the daemon log and a second purge.
Cases p01, p02, p04, p07, p10, p11 and p14 compare the task list, the sessions and the whole tasks root before and after. Cases p01, p02 and p10 also compare the database dump.
Case p08 compares the whole root. Case p07 compares the one folder.
Case p19 imports two Go tasks, sets turn NEW with `sqlite3`, and checks that purge keeps both, with and without a Go folder. It needs `LOBSTAH_ACC_GO_BIN` and `sqlite3`.
Purge never removes, moves or writes a folder. Case p18 checks that the root stays empty.
Every case returns early when `LOBSTAH_ACC_ORIGINAL=1`: the original also handles Telegram topics and removes folders.
Run it with `make acceptance-stage20`.

## Stage 21: turn record

`tests/turns.rs` has 17 cases, h01 to h17. They send hook events with `Sandbox::hook` and read the `turns` table of the sandbox database with `sqlite3 -readonly`.
They cover a completed turn, a second turn, an open turn, `esc`, `stop`, a session ended on the socket then `sync`, and a restart with a lost session.
They also cover a prompt while a turn is open, a `Stop` with no open turn, the 65536 byte limit on a character boundary for a reply and a prompt, and `delete` with and without `--yes`.
Last, they check the daemon logs for prompt and reply text, an unknown task, rows across a restart, and a secret stored as received but absent from the logs.
Every case returns early when `LOBSTAH_ACC_ORIGINAL=1`: the Go original has another schema.
Run it with `make acceptance-stage21`.

## Stage 22: search index

`tests/search.rs` has 16 cases, q01 to q16. `tests/search2.rs` has q17 to q19. They call `search.reindex`, `search.query` and `search.tasks` over the socket. Turns come from hook events, documents from files in a tasks root inside the sandbox.
They cover a never built index, finished and open turns, stemming, ticket keys, phrases, AND, OR, NOT and prefix, the invalid query message, and weights.
They also cover documents (found, changed, emptied, removed), skipped folders and links, marker bytes, reindex counts, task mapping, the throttle, an unchanged tasks root, the daemon log, delete and no tasks root in the config.
q14 checks that the daemon out and err files exist, then that they hold no marker. The daemon writes nothing at start, so the log can be empty.
q17 checks the 65536 byte read cap: a word before the cap is found, a word after it is not.
q18 checks a configured tasks root that does not exist: an empty tree, no error and no folder created.
q19 makes `search.db` a directory before the start. The daemon runs, tasks work, `search.query` answers INTERNAL, and the log has one fixed line with no path.
The stage takes about 16 seconds. Each case that changes a file or a turn waits 1.1 seconds for the throttle.
Every case returns early when `LOBSTAH_ACC_ORIGINAL=1`: the Go original is not checked against these cases.
Run it with `make acceptance-stage22`.

### find

`tests/find.rs` has 11 cases, g01 to g11. They run `lobstah find` through `Sandbox::cli` and `Sandbox::cli_free`, with turns from hook events.
They cover a hit on a pipe with no marker and no ESC byte, `--json`, no hit, an invalid query, an invalid query with an ESC byte, limit forms and bad limits, `--reindex`, a stored ESC sequence, usage errors, an empty index and no daemon.
The stage 22 target runs them. They skip when `LOBSTAH_ACC_ORIGINAL=1`. A terminal path (highlight) has no e2e case: the child never has a terminal. Unit tests cover it.

## Stage 23: reminders

`tests/reminders.rs` has r01 to r09. `tests/reminders2.rs` has r10 to r13. They run `lobstah remind`, `reminders` and `unremind` as child processes against the sandbox daemon. All times are UTC (see DESIGN.md).

1. r01: each due form (`T`, space, date only) is created and listed, with the spec output.
2. r02: the wrapper text never shows in `remind`, `reminders`, `--json` or `reminder.list`.
3. r03: a repeating reminder shows its rule, with and without `--at`.
4. r04: invalid rules and a bad `--at` give the error text and store nothing.
5. r05: `unremind` by short id, then a second cancel, an unknown id, usage and an extra argument.
6. r06: a missing task gives an error and `TASK_NOT_FOUND`; a blank prompt gives usage.
7. r07: the `--json` view omits empty fields, and a cancelled reminder is not listed.
8. r08: an empty list prints the hint, `[]` for `--json`, and an unknown argument errors.
9. r09: `--help` and `-h` of each command exit 0.
10. r10: `delete --yes` drops the reminders of the task.
11. r11: ESC, BEL and CR bytes are absent from the human output and from errors that echo user text.
12. r12: the daemon log files exist and hold no reminder text.
13. r13: the reminders are the same after a daemon restart.

An ambiguous short id has no e2e case: two ids rarely share 6 digits. A unit test covers it.
Every case returns early when `LOBSTAH_ACC_ORIGINAL=1`. The Rust build differs from the Go original by design in this stage. All times are UTC. A missing reminder returns `TASK_NOT_FOUND`. The cases assert the Rust texts.
Run it with `make acceptance-stage23`.

## Stage 25: reminder firing and `lobstah maintain`

`tests/firing.rs` has f01 to f10. The fake claude records its pane. Hooks are sent by the test.

1. f01: a due reminder for an idle live task reaches the pane with the wrapper, byte for byte, and is listed as fired.
2. f02: a reminder for a working task queues. The `Stop` hook pastes it.
3. f03: a reminder for a stopped task resumes it. `--dry-run` starts nothing. The prompt arrives once.
4. f04: a reminder for a done task reopens it and resumes it.
5. f05: a reminder that is not due stays pending.
6. f06: `maintain --dry-run` changes nothing and prints `skipped`.
7. f07: a repeating reminder leaves one pending successor, due after its own due time.
8. f08: two runs in a row deliver once.
9. f09: `--phase` and `--json`, and the `not built` line.
10. f10: the daemon log files hold no reminder text.

Every case returns early when `LOBSTAH_ACC_ORIGINAL=1`. The Go original has reminders, but the Rust texts and UTC times differ by design. The first prompt of a task is not checked in a case. Run it with `make acceptance-stage25`.

## Stage 24: input queue and `task.send`

`tests/input.rs` has s01 to s10. No CLI command sends text in this build, so the cases call the RPC `task.send`. The fake claude turns bracketed paste on and records what its pane receives. Hooks are sent by the test.

1. s01: a send to an idle live session is one paste. Newlines, tabs and Unicode stay. No tmux buffer is left.
2. s02: a send during `WORKING` queues. Each `Stop` pastes the next input in order and keeps `WORKING`. The last `Stop` gives `WAITING`.
3. s03: the queue survives a daemon restart, then a `Stop` delivers it.
4. s04: a task with no runtime and a done task are refused with the route named. Nothing is stored.
5. s05: shell metacharacters and tmux format text arrive as literal text.
6. s06: `list` shows `[2 queued]` and `list --json` shows `pending_inputs`.
7. s07: the daemon log files hold no input text.
8. s08: after `delete`, a send to the same id gives `TASK_NOT_FOUND`. The cascade of the queue rows is proved in the database unit tests, as no helper reads the queue.
9. s09: an interrupted task is refused with `RECOVERY_REQUIRED` and `needs_recovery`. Nothing is stored.
10. s10: a send that injects sets the turn to `WORKING`, so a second send queues. The next `Stop` pastes it.

Every case returns early when `LOBSTAH_ACC_ORIGINAL=1`. The cases call `task.send` and read `pending_inputs`, which are new in this build. The Go original has no case in this stage to compare against. Run it with `make acceptance-stage24`.

## Stage 26: idle-session stop

File: `tests/idle.rs`. Run: `make acceptance-stage26`. The daemon starts with `LOBSTAH_IDLE_STOP_SECS=2`. A test ages a task with a 3 second sleep.

1. i01: a reminder session, idle past the threshold, is not stopped by `--dry-run`, is stopped by `maintain`, and the task stays open. A second run stops nothing.
2. i02: a task without the flag is never stopped, even when old and idle.
3. i03: a typed prompt after the reminder clears the flag, so nothing stops.
4. i04: a working session is not stopped.
5. i05: a later reminder resumes the stopped task.

Every case returns early when `LOBSTAH_ACC_ORIGINAL=1`. The Rust texts and UTC times differ by design. No case attaches a tmux client, because that needs a terminal. The unit tests cover it.

## Stage 27: Telegram config, token file and doctor checks

File: `tests/telegram.rs`. Run: `make acceptance-stage27`. A fake Bot API (`src/fake_bot.rs`) runs on `127.0.0.1` port 0.
Each case sets `LOBSTAH_TELEGRAM_API_BASE` through `Sandbox::with_telegram_api_base`. The token is a made-up value.

1. t01: `getMe` works, `doctor` prints `token valid, bot fake_bot` and exits 0. The fake sees one call with the token masked.
2. t02: a token file with mode 0644 fails with the path and the mode, and makes no call.
3. t03: a missing token file with `enabled: true` fails with a fix line.
4. t04: a 401 prints `token rejected by Telegram`, and no URL.
5. t05: `http://example.com`, `http://localhost:1`, `https://api.telegram.org` and a URL without a port are refused. A loopback literal works.
6. t06: the token is in no output, no log and no file of the sandbox except the token file.
7. t07: `enabled: false` prints `skip telegram         disabled`.

Every case returns early when `LOBSTAH_ACC_ORIGINAL=1`.

## Stage 28: Telegram long poll, stored offset and allowlist

File: `tests/telegram2.rs`. Run: `make acceptance-stage28`. The fake Bot API serves scripted `getUpdates` batches, a reply count, a hold time and the time of each call.
The default sandbox sets `LOBSTAH_TELEGRAM_API_BASE` to `http://127.0.0.1:9`, a closed loopback port. A case that needs the fake replaces it.
`Sandbox::with_telegram_backoff_ms` sets `LOBSTAH_TELEGRAM_BACKOFF_MS`, only the daemon reads it. A handled update shows as a daemon log line.

1. t01: updates from the right user and chat reach the stub in order, and the next poll carries offset 103.
2. t02: a wrong user, a wrong chat, a foreign callback query and an edited message are dropped with id-only lines. The fake sees no other method. The token and the texts are in no file but the token file.
3. t03: after a restart the first poll carries the stored offset. No update is handled twice.
4. t04: three 500 replies, then 200. `list`, a hook and `daemon.ping` work during the outage. The hook names an unknown task.
5. t05: a 429 with `retry_after` 1 delays the next call by at least 1 s.
6. t06: SIGTERM stops the daemon within 3 s while a long poll is open.
7. t07: `enabled: false` makes no call. `enabled: true` without `poll: true` makes no call and logs that polling is off.

## Stage 29: Telegram topics and the outbox

Files: `tests/telegram3.rs` and `tests/telegram3b.rs`. Run: `make acceptance-stage29`. The fake Bot API answers `createForumTopic`, `editForumTopic`, `closeForumTopic`, `reopenForumTopic` and `sendMessage`, and scripts an error reply per method.
The daemon accepts the test RPC that queues a text only with a loopback base, so each case uses the fake.

1. A secret in a text reaches the fake redacted. The raw value is in no request body, no daemon log and no file but the database. Messages are silent.
2. A 9000 character text arrives as three messages in order.
3. A gone topic gives one new topic for two waiting rows, then the resend.
4. A 429 and a 500 are retried. A 400 drops the chunk and the rest of its message.
5. Rows queued before a restart go out after it.
6. A full queue logs one warning with ids only.
7. A slow send does not delay `list` or the RPC.
8. Rename, complete, reopen and archive call `editForumTopic`, `closeForumTopic` and `reopenForumTopic` as built.
9. Without `poll`, create, rename, done and reopen make no call and queue no row.
10. A task title with a secret gives a redacted topic name.
11. A reopen of an archived task whose topic is gone (the fake answers the reopen's `editForumTopic` with the gone error) gives one new `createForumTopic` and one `sendMessage` with the fixed text, and no `reopenForumTopic`.

The second file, `telegram3b.rs`, covers delete and purge:

12. `delete` sends "This task was deleted." to the topic, relabels it with the wastebasket prefix and closes it, in that order. It never calls `deleteForumTopic` and never creates a topic.
13. `purge` of an archived empty task follows the same three calls.
14. A task with no topic (its create failed) makes no `sendMessage` or `closeForumTopic` call on delete.
15. With `poll` off, `delete` and `purge` call nothing, and the database holds no outbox row and no topic row.

## Stage 30: incoming Telegram text

Run with `make acceptance-stage30`. The files are `tests/telegram4.rs` (cases 1 to 10) and `tests/telegram4b.rs` (case 11); both include `tests/telegram4/shared.rs`. The fake Bot API gets update batches through `FakeBot::push_front`. The secret text appears only in the pane record `claude-input-<name>.log` and in the SQLite files.

1. A text in General creates one task, one `createForumTopic` call and one paste in the fake Claude pane.
2. A topic text for a waiting task is pasted once. The silent receipt `sendMessage` arrives after the paste.
3. A topic text for a working task is queued. The queue notice arrives. The receipt arrives only after the Stop hook drains the queue.
4. A topic text for a done task gets the reopen line. Nothing is pasted or queued.
5. A text with U+0007 gets the refusal line. Nothing is queued.
6. A text in a thread with no task gets "This topic has no task."
7. A photo gets "Lobstah reads text messages only for now."
8. A desktop send gets no receipt.
9. After a daemon restart the same update is not handled again.
10. The text is in no daemon log line and in no request body sent to the fake.
11. A text from a foreign user or chat is dropped. No task is made, nothing is queued for a working task, nothing is pasted, and the fake gets no call but `getUpdates`.

Stage 28 (`telegram2.rs`) now sends service messages instead of text messages, so its cases still see only the id-only lines.

Stage 30 additions: c01 also checks that the pane is empty right after the `SessionStart` hook returns. c11 sends text from a foreign user and from a foreign chat, in General and in a task topic. It checks that nothing is created, queued, pasted or sent, and that the log has the id-only drop lines.

## Stage 31: reply mirroring and the error alert

Run with `make acceptance-stage31`. The file is `tests/telegram5.rs`, with its own small rig. The fake Bot API answers `createForumTopic` with thread 501. Hooks come from `Sandbox::hook`. Texts are made-up. The AWS key is built in the test.

1. A `Stop` reply appears once in thread 501, with `disable_notification` true.
2. The same `Stop` twice, and again after a daemon restart, sends once.
3. A reply with a fake AWS key arrives as `[redacted]`. The key is in no request, no daemon log and no file outside SQLite.
4. A reply of 9000 characters arrives as three chunks of 4096, 4096 and 808 units, in order.
5. `PreToolUse`, `PostToolUse`, `PreCompact`, `PostCompact` and a `Stop` with no text send nothing.
6. Two `StopFailure` hooks send one alert without `disable_notification`, and the turn is ERROR.
7. With `telegram.poll` off the fake gets no call. The queue itself is not read.

## Stage 32: slash commands

Run with `make acceptance-stage32`. The files are `tests/telegram6.rs` and `tests/telegram6b.rs`, each with its own small rig. The fake Bot API answers `getMe` with the name `LobstahBot` and `createForumTopic` with thread 501. Each "nothing happens" case waits for the reply of a later update first. In c10 that `/help` is in the same batch, after the three foreign updates.

1. `/status` in the topic and `/help` in General reply. `/tasks` lists the open task with `queued 1` after one queued text.
2. `/done` marks the task done. A second `/done@LobstahBot` says it is already done.
3. `/esc` on a turn that is not WORKING says it did nothing. `/stop` keeps the task OPEN.
4. `/rename New title` renames. `/rename` alone replies with usage. No reply echoes the title.
5. `/run` with no stored command replies that there is none. The `/run` card is covered by `tests/telegram7.rs`.
6. `/run ls` gets the fixed refusal and nothing is typed.
7. `/delete`, `/purge`, `/delete x`, `/DELETE` and `/clear` get the unknown reply. The task stays, and nothing is typed.
8. `/done` in General and `/tasks` in a topic get a hint.
9. Callbacks of a `/run` card are covered by `tests/telegram7.rs` (items 15 to 23). The permission card is covered by stage 33. The reopen card is covered by stage 34. The question card is covered by stage 36. The plan approval card is covered by stage 37.
10. A command from another user or another chat, and `/done@otherbot`, get no reply and change nothing.
11. A secret in `/rename`, `/delete` and `/run` is in no daemon log and no reply.
12. `tests/telegram6b.rs` d01: `/done` on a WORKING turn is refused and the task stays OPEN and WORKING.
13. d02 `/archive`, d03 `/reopen` after `/done`, d04 a command in a thread with no task. A refused `/rename` title is not reachable from Telegram: an empty title is the usage reply.
14. d05 `/esc` on a WORKING turn replies `Interrupted.` and the turn is WAITING. The pane byte is not checked.
15. `tests/telegram7.rs` r01: `/run` with four stored commands offers exactly 3 buttons, newest first. No callback data holds command text.
16. r02: a tap clears the buttons before the pane gets input, types `! command` once and is answered `Running.`.
17. r03: a second tap on the same button types nothing more and is answered `Already handled`.
18. r04: seven forged taps are each answered `Already handled`. Then a real tap on the same card still runs.
19. r05: a foreign user and a foreign chat get no answer and change nothing. The owner's tap in the same batch runs.
20. r06: `/run` with no stored command replies `No recent command to run.` and sends no card.
21. r07: a tap while the turn is WORKING types nothing, answers `Not run.` and replies the fixed topic line.
22. r08: a second `/run` replaces the first card. A tap on the old message is `Already handled`. The new card works.
23. r09: no request body or daemon file holds the secret of a stored command. The label shows `[redacted]`. The pane gets the exact command.
Each case that waits for a stable send count does so before it scripts the card message id: the mirrored replies of stored commands also use `sendMessage`.

## Stage 33: permission cards

Run with `make acceptance-stage33`. The files are `tests/telegram8.rs` and `tests/telegram8b.rs`. The tests run the real `lobstah hook` with a `PermissionRequest` payload in a thread.

1. a01: the card has two buttons, `Allow once` and `Deny`, and is not silent. A secret shows as `[redacted]`. A tap on `Allow once` makes the hook print the allow JSON. The buttons are cleared. A second tap is answered `Already answered.`.
2. a02: `Deny` makes the hook print the deny JSON.
3. a03: forged taps (unknown id, other thread, other message) are answered `Already answered.`. A foreign user and a foreign chat get no answer. The hook still waits until a real tap.
4. a04: with `telegram.poll` off the hook prints nothing and the fake gets no `sendMessage`.
5. a05: with a 2 s test expiry the hook prints nothing. A later tap is answered `Already answered.`.
6. a06: a `Stop` while pending cancels the interaction. The hook prints nothing.
7. a07: with `telegram.permission_cards` off the hook prints nothing, no card is sent and the turn is not PERMISSION.
8. `tests/telegram8b.rs` b1: a daemon restart ends the waiting hook with no decision. A tap on the old card is answered `Already answered.`. A new request after the restart gets a new card, and a tap allows.
9. b2: one allow, one deny and one expiry with a fake secret and the word `zebrafruit` in the command. The card shows `[redacted]`. No request body holds the secret. The daemon log is not empty and holds neither value.
The event reaching the daemon (`hook.event`) has no field in `task.list`, so it is covered by two unit tests in `tools/lobstah/src/hook_permission.rs`.
`tests/telegram8c.rs` covers presence routing. A `tmux` wrapper script in the sandbox answers `list-clients` from a file and logs each query.
10. p1: a client with input now makes the hook return at once with no output. The topic gets exactly one message, with no buttons and a redacted summary. The turn is not PERMISSION and the daemon asked tmux. Then a client with input 10000 s old gets a card with two buttons and no second note.
11. p2: with `recovery.terminal_presence: 0` and a fresh client, the card arrives with buttons. No note is sent and the daemon starts no tmux query.
12. p3: with `telegram.permission_cards` off the hook prints nothing and no message is sent. The daemon starts no tmux query.
Not covered: a real Claude session and a real tmux client. The wrapper script answers the activity query.

## Stage 34: reopen card

Run `make acceptance-stage34`. The file is `tests/telegram9.rs`. The rig is the one of `tests/telegram7.rs`. A resumed session gets a `SessionStart` hook from the test.

1. o1: a text into a done topic makes one card `This task is marked done.` with `Reopen & Continue` and `Cancel`. Nothing reaches the pane. The task stays DONE.
2. o2: tap `Reopen & Continue`. The task is OPEN, the buttons are cleared, the callback says `Reopened.` and the pane gets the text once.
3. o3: tap `Cancel`. The task stays DONE, the pane gets nothing and the callback says `Not reopened. Nothing was sent.`.
4. o4: a second tap on either button after a reopen says `Already handled` and sends nothing more.
5. o5: two texts make two cards. A tap on the first says `Already handled`. A tap on the second sends only the second text.
6. o6: an archived task gets `This task is archived.`.
7. o7: forged taps get `Already handled`. A foreign sender or chat gets no answer. Then a real tap works.
8. o8: the text is in no request and in no file except the pane log and SQLite. A non-empty daemon log must exist before the scan.
9. o9: a tap after `task.reopen` says `Already handled`, sends nothing and clears the buttons once.
Changed in o2: the last fake Claude argv block holds `--resume` and the stored session id, and not the text.
Changed expectation: `tests/telegram4.rs` c04 now waits for `This task is marked done.` in place of the terminal-only line.
Not covered: a closed topic, a deleted topic, a full queue, a failed queue write and a failed resume. Unit tests cover the full queue in `reopen_with_input`, and the reply for a failed queue write and a failed resume. A closed or deleted topic is not built.

## Stage 35: unlinked threads and slash text for Claude

Run `make acceptance-stage35`. The file is `tests/telegram10.rs`. It has its own rig. Owner decisions 30 and 31.

1. u1: a text in an unknown topic makes a `telegram` task. The thread is its topic: no `createForumTopic`. The text is pasted once after the start. The receipt goes to that thread.
2. u2: a second text in the same thread goes to the same task. The task count stays 1.
3. u3: `/tasks` in an unknown thread answers in that thread and makes no task.
4. u4: `/new hello` in an unknown thread makes a task that takes over the thread.
5. u5: the taken-over topic gets one `editForumTopic` for that thread with the task title.
6. u6: `/clear` in a task topic reaches the fake Claude once, as typed.
7. u7: `/delete`, `/purge` and `/run ls` in a task topic get today's lines and send nothing. Then `/clear` is pasted.
8. u8: a foreign user or chat in an unknown thread makes no task and gets no answer.

Changed expectations (owner decisions 30 and 31):

- `tests/telegram4.rs` c06: a text in a thread with no task now makes a task and no `createForumTopic` is sent. It no longer expects `This topic has no task.`
- `tests/telegram4.rs` c10: the second text in thread 999 now makes a task. The test waits for that task in place of the no-task line.
- `tests/telegram6.rs` c07: `/clear` leaves the unknown-reply loop, because it now goes to Claude. The test is renamed.
- `tests/telegram6b.rs` d04: `/status` and `/done` in a thread with no task get `That command works in a task topic only.`

## Stage 36: question cards

Run `make acceptance-stage36`. The files are `tests/telegram11.rs` (q1 to q7) and `tests/telegram11b.rs` (q8 to q11). Each has its own rig, shaped like `tests/telegram8.rs`. They cover one single choice question only.

1. q1: a question with 3 options gives one card with 3 buttons in order, not silent. A fake secret in a description shows as `[redacted]`.
2. q2: a tap on option 2 makes the waiting hook print the answer JSON with that label and the original questions. The buttons are cleared.
3. q3: a second tap says `Already answered.` and the hook output stays as it was.
4. q4: forged taps (unknown id, index 7, another thread, another message, a `p:` callback) resolve nothing. A real tap then resolves.
5. q5: a foreign user or chat gets no answer and resolves nothing.
6. q6: two questions, and `multiSelect` true, give no decision and no card.
7. q7: with `permission_cards` off there is no decision and no card.
8. q8: expiry gives no decision. A late tap says `Already answered.`
9. q9: a `Stop` while pending cancels the card and the hook prints nothing.
10. q10: no question text, label or description is in a daemon log. A non-empty log must exist before the scan.

11. q11: with a fake tmux client active now, the hook returns at once with no output. The topic gets one note with no buttons. It starts with `Claude asks a question in the terminal:` and shows `[redacted]` for a fake secret. The turn is not QUESTION. With activity older than the window, the same question gives a card with 3 buttons.

No old expectation changed. Unit tests also cover the presence note (store, `question_open`) and the option bound of the daemon (`question_open`). Not built: several questions, multi-select and free text answers. The e2e tests do not send out-of-bound options over RPC.

## Stage 37: plan approval cards

Run `make acceptance-stage37`. The files are `tests/telegram12.rs` (a01 to a09) and `tests/telegram12b.rs` (a10 and a11). Each has its own rig shaped like `tests/telegram8.rs`. The tool is `ExitPlanMode`. The fake secret is built from parts.

1. a01: the card has exactly `Approve plan` and `Tell Claude what to change`, is not silent, shows the path line and shows `[redacted]` for the secret.
2. a02: `Approve plan` makes the real hook print exactly the approve JSON. It holds the tool input and one `setMode` `default` update for the session. The buttons are cleared.
3. a03: `Tell Claude what to change` makes the hook print the deny JSON.
4. a04: later taps say `Already answered.` and the output stays.
5. a05: forged taps (unknown id, another thread, another message, a `q:` callback) resolve nothing. A real tap then resolves.
6. a06: a foreign user or chat gets no answer.
7. a07: with `permission_cards` off there is no decision and no card.
8. a08: a `Bash` request in the same rig gets the generic card, and its allow has no `updatedInput` and no `updatedPermissions`. Cross taps between the two cards resolve nothing.
9. a09: a long plan is cut to one message that ends with `(plan cut)`.
10. a10: with a fake tmux client active now, the hook returns at once. The topic gets the note with no buttons. With old activity the same request gives the card.
11. a11: no plan text, path or secret is in a daemon log. The request bodies hold the plan only in the card. A non-empty log must exist before the scan.

No old expectation changed. Not covered: a real Claude Code session, so whether Claude accepts the approve output is not tested. The feedback message after a deny is not tested. Expiry and a `Stop` while pending use the permission code path and have no plan case here. Unit tests cover the card text, the buttons, the tap rules and the store.

## Stage 38: reminder nudge and topic sweep

Run `make acceptance-stage38`. The file is `tests/telegram13.rs`, with its own rig. The fake secret is built from parts. The window is 4 seconds. The longest sleep is 5.1 seconds.

1. n1 (with s4): a due reminder on a task that needs recovery sends one nudge to its topic. The secret shows as `[redacted]`. A second run sends none. No daemon log holds the secret or the prompt word. One failed `getUpdates` makes the daemon write a log line. The scan waits for a non-empty log first.
2. n2: a task whose topic is not created yet gets no nudge. After the topic exists, the next run sends one. This shows `stuck_notified_at` stayed empty. The test uses a failed turn, not recovery.
3. s1: the sweep queues the close of one topic, the one of the task past the window. A task inside the window and an open task get no call. The bot never gets `deleteForumTopic`.
4. s2: the bot fails `closeForumTopic` once. Runs during the retry queue no second row. The close is called again, exactly twice in all, and the second call succeeds. A later run calls nothing more. The maintain line counts closes queued, and the send loop confirms them later.
5. s3: a window of `0` closes nothing.

No old expectation changed. Not covered: the `stuck_notified_at` column is not read directly, because no read path shows it. A reopened task is not tested here. A failed turn is not tested with the nudge text of recovery, and recovery is not tested with a task that has no topic. The retry after a failed close may come from the send loop or from a later `maintain` run. The test does not tell which.

## Stage 39: photos

Run `make acceptance-stage39`. The file is `tests/telegram14.rs`, with its own rig and a fake Bot API. The token, the caption word and the secret are made-up. The secret is built from parts.

1. p1: `send-photo` makes one `sendPhoto` with the chat id, the thread id, the file name, the file bytes and the caption. The secret shows as `Bearer [redacted]`. Exit 0 and the line `Sent shot.png to Telegram`.
2. p2: outside a managed terminal the command prints the SPEC 79.3 text and exits 1. With no arguments it prints the usage line and exits 1. No call is made.
3. p3: a file of 10485761 bytes, a missing file and a directory are refused with no call. A file of exactly 10485760 bytes is sent.
4. p4: a task with no topic gets `INVALID_REQUEST` with the `task has no telegram topic yet: ` text. There is no `sendPhoto` and no second `createForumTopic`.
5. p5: a deleted topic gives `INTERNAL`. The topic is not recreated and the photo is sent once.
6. p6: with `telegram.poll` off, or with no Telegram config, the RPC and the CLI give `telegram is not connected` and no call is made.
7. p7: no `deleteForumTopic`. A non-empty daemon log holds no caption word, secret, file name, path or token. One failed `getUpdates` forces a log line.
8. p8: the daemon restarts with another `telegram.chat_id`. The `sendPhoto` still carries the chat id of the stored topic row.

No old expectation changed. Not covered: a real Telegram server, so whether Telegram accepts the multipart body is not tested. A file that is not an image is not tested. A read error after a good stat is not tested. The per-task lock of rule 1 is not taken, so it is not tested.

## Stage 40: first-run Telegram setup

Run `make acceptance-stage40`. The target is `acceptance-stage40`. The file is `tests/telegram15.rs`. Each case runs `lobstah setup` in a sandbox with a fake service manager and a fake Bot API on loopback. The token is made-up and the secret is built from parts. The detection window is 600 ms.

1. u10: with stdin not a terminal, setup on a set up machine exits 0. It makes no Bot API call, prints no Telegram text and leaves `config.yaml` as it was.
2. u11: end of input at the change question prints `Telegram setup did not finish: input ended`. The config is unchanged and there is no `getUpdates` call.
3. u12: Enter at `Change it? [y/N]: ` prints the kept line. The config is unchanged, there is no `getUpdates` call, and the token file keeps mode 0600.
4. `start_is_shown_and_after_y_the_ids_are_written`: after `y`, the config holds `user_id: 7`, `chat_id: 22` and `enabled: true`. The trailing comment of the `poll` line and the config mode 0640 stay. The config holds one `poll` line, still `true`, and stdout says `Polling starts when the daemon restarts.` The token file has mode 0600. The secret is not in stdout, stderr or the config. There is no `sendMessage` and no `deleteForumTopic`.
5. `n_writes_nothing`: after `n`, the config is unchanged. The token folder holds no token file and no `.telegram.token*` temp file. The secret is not in the output.
6. `the_first_start_wins_over_earlier_and_later_updates`: of four updates, the first `/start` from a person wins. Plain text and a bot sender before it, and a later `/start` from another user, are ignored.
7. `a_refused_token_writes_nothing`: a `getMe` 401 prints `that token was refused` on stderr. Setup still exits 0 and runs the service step. The config is unchanged, no token file exists, and there is no `getUpdates` call.
8. `no_start_in_the_window_writes_nothing`: with no update in the window, stderr says `no /start arrived in time`. The config is unchanged. The token folder holds no token file and no `.telegram.token*` temp file.
9. `an_empty_token_answer_skips_telegram`: Enter at the token prompt prints the skip line. There is no Bot API call and the config is unchanged.
10. `a_token_file_with_a_wide_mode_is_refused_by_path_and_mode`: a token file with mode 0644 is refused with `has mode 0644, it must be 0600`. The secret is not in the output and there is no Bot API call.
11. `the_flag_skips_the_step_even_with_the_interactive_knob`: `setup --non-interactive` with the knob set prints no Telegram text and no prompt. The config is unchanged and there is no Bot API call.
12. `end_of_input_at_press_enter_leaves_no_token_file`: the token is typed, then input ends at `press Enter`. Stderr says `input ended`. The config is unchanged and the token folder holds no token file and no temp file.
13. `a_polling_daemon_stops_the_step_before_any_prompt`: a started daemon polls the fake bot. Setup prints the daemon lines and no prompt. The config is byte for byte the same. The daemon makes its own `getMe` and `getUpdates` calls, so the case asserts only that no other method is called. The decision, including zero ids and a failing token file, is a unit test with a fake ping.

u10 also asserts that stderr holds no `Telegram` text. Two new cases cover `poll: false`: `y` makes it `true` and `n` leaves it. The rig runs no daemon after setup, so they read the config only. No old expectation changed. Not covered: a real `/start` from a human, a real Telegram server, and a 409 from `getUpdates` (a unit test covers the text). In the polling case setup makes no Bot API call. The daemon makes its own `getMe` and `getUpdates` calls, so the case cannot tell them apart from calls by setup. There is no scan of a daemon log. The secret is checked only in stdout, stderr, the config and the token file. The topic mode lines are not tested. The flow-style block, the nested key, the quoted key, CRLF, tabs and the missing block are unit tests in `setup_telegram_config.rs`. The write order (token file, then config) is not tested.

## Stage 41: typing indicator and command menu

Run `make acceptance-stage41`. The target is `acceptance-stage41`. The file is `tests/telegram16.rs`. Each case runs a daemon in a sandbox with a fake Bot API on loopback. The token is made-up.

1. t1: a task with a topic whose turn is WORKING gets `sendChatAction` with action `typing`, chat id 22 and the topic thread id. Two calls arrive and their gap is between 3 s and 8 s.
2. t2: after a `Stop` hook the count of `sendChatAction` calls stays the same for 6 s.
3. t3: a task whose topic does not exist yet gets none. Twenty scripted `createForumTopic` failures keep the topic away. The test checks that no call got past them. A task completed with `task.complete` stops getting them.
4. t4_m4: with `telegram.poll` false the fake bot gets no call at all, so no `sendChatAction` and no `setMyCommands`.
5. t5: a fake 500 for `sendChatAction` does not stop a `Stop` reply from reaching the topic. No sent message holds the word `typing`.
6. t5 (429): a 429 with `retry_after` 7 delays the next call by at least 6.7 s, measured from the recorded call times. The `Stop` reply arrives within 4 s.
7. m1: one `setMyCommands` per scope (`all_private_chats`, then `default`). Both carry the 16 expected names, none from the never list. There is no `deleteMyCommands`.
8. m2: a second daemon start sends the same two calls again. The code does not read the menu first, as Go does not.
9. m3: a 500 for `setMyCommands` logs one fixed line, makes no second call, and a `/help` update is still answered.

Old expectations changed because the daemon now makes the two new calls: `telegram2.rs` (`t01`, `t02`: `setMyCommands` is allowed beside `getUpdates`; `t05` looks at `getUpdates` calls only), `telegram3.rs` (`rename_complete_reopen_and_archive...` and `telegram3b.rs` `since_create`: the two new methods are not counted), `telegram4b.rs` (`c11`: the call count ignores the two new methods), `telegram15.rs` (`a_polling_daemon_stops_the_step_before_any_prompt` allows `setMyCommands`). No assertion about a message, card or topic changed.

Not covered: a real Telegram client showing the indicator or the menu, and a closed topic in the e2e. Only a `topic_archived` row sets `closed`. The archive action and the finished-topic sweep queue that row, and both act on DONE or ARCHIVED tasks. A reopen queues an active row that sets `closed` back to 0. No action closes the topic of an open, working task, so no case can be built without a made-up one. One short gap exists: a close row queued before a reopen runs first, so the indicator can start a few seconds late. The database unit test `only_open_unclosed_topics_of_working_or_starting_tasks_are_listed` covers the closed filter. The 5 s fade is Telegram's and is not tested. The `typing` word check for t5 does not read the database, so it cannot see an outbox row that was never sent. A hanging network call (2 s limit) is a unit-free case and is not tested.

## Stage 42: displayed messages mirrored as the turn runs

Run `make acceptance-stage42`. The file is `tests/telegram17.rs`. Each case runs a daemon in a sandbox with a fake Bot API on loopback. The token is made-up. The `MessageDisplay` events are sent by hand with the hook command.

1. d1: two displayed messages, then a `Stop` with the second text, send exactly two messages in order. d1b: flushes out of order give one whole message, silent, in the topic.
2. d2: a `Stop` with no displayed message sends its text once. d3: a displayed A then a `Stop` with B sends A then B.
3. d4: an empty and a blank message send nothing. d4b: a flush with an `agent_id` sends nothing.
4. d5: a displayed fake AWS key is `[redacted]` in the request body. d6: 9000 units split into 4096, 4096 and 808.
5. d3b: a displayed `a\nb` then a `Stop` with `a\r\nb` sends one message. d7a: a task with no topic sends nothing, and the hook exits 0. d7b: a DONE task with a topic sends nothing for a displayed message. d8: with the daemon down the hook exits 0 with empty stdout.
6. d9: the settings file holds `MessageDisplay` once, also after a second task is created.

Not covered: a real Claude emitting `MessageDisplay`, so the real field values and flush timing are not checked. A daemon restart between a display and a `Stop` is not tested. The 200 message cap under a burst is not tested here. The assembly caps are unit tests only. A late repeated flush and a turn end dropping open messages are unit tests only. A turn started from Telegram is not told apart from one started at the terminal, so it has no case.

## Stage 43: the topic icon by task state

Run `make acceptance-stage43`. The files are `tests/telegram18.rs` and `tests/telegram18b.rs`. Each case runs a daemon in a sandbox with a fake Bot API on loopback. The fake answers `getForumTopicIconStickers` with four made-up ids. Each case reads the recorded `editForumTopic` bodies.

1. i1: a working turn sends the working id with chat 22 and thread 501, and no name. i2: the end of the turn sends an empty id.
2. i3: a permission card sends the needs-you id, and the next turn sends the working id. i4: an error stop sends the error id.
3. i5: complete sends the done id. Archive closes the topic. Reopen sends an empty id.
4. i6: repeated prompts in the same state cause no more `editForumTopic` call. i7: four icon changes fetch the list once.
5. i8: a list that fails with 500 sets no icon, is fetched once in ten seconds, and a rename still reaches the topic. i9: a list with only the done emoji sends no working icon, and done still sends its id.
6. i10: a 400 `TOPIC_ID_INVALID` on one thread gets no repeat in ten seconds, a second topic still gets its icon, and a state change sends a new call.
7. i11: a 500 on every edit of one thread does not stop a second topic from getting its icon.
8. i12: after archive from open and the close, no icon edit is sent for 10 seconds.

Not covered: a real Telegram client showing the icon, and the real sticker list. The sweep skips closed topics, so the real Telegram answer to an icon edit on one is not tested. The recreated topic icon and the 429 wait have no case. The five minute retry after a failed list is a unit test of the rule only.

## Stage 44: the /recover command

Run `make acceptance-stage44`. The file is `tests/telegram19.rs`. Each case runs a daemon in a sandbox with a fake Bot API on loopback and the recording fake Claude. A task is cut off mid-turn and found `INTERRUPTED_WORK` after a daemon restart. Since stage 45 the rig waits for the recovery summary after that restart.

1. r1: `/recover` in General with no interrupted task sends `Nothing needs recovery.` r2: with two, both are listed in order and a secret in a title is redacted.
2. r3: `/recover` in the topic sends a card with three buttons in order and data `c:<id>:<n>`. r9: a live task gets the plain line and no card.
3. r4: Recover resumes the stored session id with `--resume`, never `--continue`, and removes the buttons. r5: Leave Paused changes nothing. r6: Mark Done makes the task DONE.
4. r7: a second tap answers `Already handled` and starts nothing. r8: a tap from a user off the allowlist does nothing, and the card still works after. r10: a card for a task that the CLI recovered does nothing.
5. r11: the menu sent at start holds `recover` with Go's text.
6. r12: `/run` cancels an open recover card. A tap on the old card answers `Already handled` and starts nothing.

Not covered: a real Telegram client, a failed resume, an e2e race between a CLI recover and a Mark Done tap (the unit tests of `complete_if_interrupted` cover the locked check), and a recovery of a task whose Claude never reports `SessionStart`.

## Stage 45: recovery summary and /restart

Run `make acceptance-stage45`. The file is `tests/telegram20.rs`. The rig is the one of stage 44: a fake Bot API on loopback and the recording fake Claude.

1. s1: one interrupted task gets one summary in General, with the head line, the count, the task line and the hint. s2: with nothing to recover no summary is sent.
2. s3: a secret in a title is replaced by `[redacted]` in the request body. s4: a second start in the window sends no second summary. s5: with polling off nothing is queued or sent.
3. t1: `/restart` on a stopped task launches Claude with `--resume <stored id>`, never `--continue`, and sends the restarting line. t2: `/restart` in General gets the topic-only line and launches nothing.
4. t3: `/restart` on a live task, waiting or working, launches nothing and keeps the session. t4: on an interrupted task it sends the recover card with three buttons and launches nothing.
5. t5: on a done task it sends the done line and launches nothing. t6: the menu sent at start holds `restart`.

Not covered: a real Telegram client, a failed attach, and `/restart` on an archived task.

## Stage 46

File `telegram21.rs`. Run with `make acceptance-stage46`. The end of a permission card without a tap.

Cases:
1. `h1`: an expired card loses its buttons once and the expiry line arrives once.
2. `h2`: a `UserPromptSubmit` while the card waits ends the hook with no decision. The buttons go once and the closing line arrives once.
3. `h3b`: an own-session `Stop` while the card waits ends the hook with no decision. The buttons go once and the closing line arrives once.
4. `h4`: a tap after the card ended answers `Already answered.`, makes no decision and clears nothing again.
5. `h5`: a card resolved by its own tap is cleared once and gets no end line.

File `telegram21b.rs`, same command. Question cards for several questions:
1. `m1`: two questions. Card 2 arrives only after the tap on card 1. The hook prints one reply with both answers.
2. `m2`: card 2 shows `Question 2 of 2`.
3. `m3`: one multi-select question opens no card and prints nothing.
4. `m4`: card 2 expires. The hook prints nothing and card 2 loses its buttons once.
5. `m5`: five questions open no card and print nothing.
6. `m6`: a tap on card 1 after the call ended answers `Already answered.` and opens nothing.

Not covered: `h3` (superseded card by a newer request), and `h6` (plan cards). Stage 47 covers `h7` (hand-over while the hook waits).

## Stage 47

File `telegram22.rs`. Run with `make acceptance-stage47`. A permission card moves to the terminal when someone becomes active there.

Cases:
1. `o1`: activity after the card opens. The hook prints nothing. The buttons go once and the hand-over line arrives once, with no closing line.
2. `o2`: old activity before the card. The card stays open for 3 seconds and a tap prints the allow decision.
3. `o3`: presence routing off. Activity appears, the card stays and a tap prints the allow decision.
4. `o4`: a tap after the hand-over answers `Already answered.` and makes no decision.

Not covered: question and plan cards (same code path, no e2e), activity from a real terminal client, and activity inside the presence window before the card opens (it opens no card).
