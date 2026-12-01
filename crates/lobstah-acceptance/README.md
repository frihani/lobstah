# lobstah-acceptance

A black-box suite. It starts a `lobstah` binary as a separate process and checks what a user sees.
It works with any build of the binary, so it can compare two implementations.

Stage 1 covers the daemon, the CLI and the socket protocol.
It never creates a task and never starts tmux.

## Run it

```sh
LOBSTAH_BIN=<path to binary> make acceptance
```

`LOBSTAH_BIN` is the absolute path of the binary under test.
Without it, `make check` still passes. The acceptance tests return early and the guard tests run.

Set `LOBSTAH_ACC_DIR` to choose where sandboxes go.
The default is a directory under the cargo target directory.
The path must be short, because a Unix socket path has a length limit.
The suite refuses a socket path longer than 100 bytes.

## Isolation rules

The suite may run on a machine that has a live daemon. These rules protect it.

1. Every process starts through one function, `Sandbox::spawn`. The one exception is `/bin/kill`, which stops the daemon.
2. That function clears the environment and sets a fixed list of 14 variables.
3. Each test creates a fresh sandbox directory under the base directory.
4. HOME, the config, state, workspace and tmux directories, and the socket all sit inside the sandbox.
5. PATH holds one directory with links to `tmux` and `git`. It has no `systemctl`, `launchctl`, `claude` or `lobstah`.
6. Telegram is disabled. The tmux socket name is unique.
7. The harness refuses a base that is the real home directory or is in or under a refused location. The list is below.
8. The harness refuses a socket path that equals the live socket.
9. The daemon starts first. Before each CLI call the harness sends `daemon.ping`. It refuses the call if the daemon does not answer. The `daemon` and `version` commands skip this gate.
10. The harness never runs `setup`, `restart`, `doctor`, `lead`, `run` or `ensure`. It never sends SIGHUP.
11. A guard value stops each daemon when the test ends, even after a failure. The sandbox is then removed.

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
- `src/daemon.rs`: start, wait for ping, stop.
- `src/rpc.rs`: one JSON request per connection over the socket.
- `tests/guards.rs`: guard tests.
- `tests/acceptance.rs`: acceptance cases.
