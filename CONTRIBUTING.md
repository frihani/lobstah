# Contributing

## Build

Install the pinned Rust toolchain through `rustup`, a C compiler and `tmux`. Then run:

```sh
cargo build
make check    # run before every commit
make e2e      # black-box suite
make e2e T=<test file name>   # one file
```

`make check` runs format, clippy and the tests. The tests include the repo checks in `crates/lobstah-tidy`. `make vuln` needs `cargo-deny`.

## Conventions

Code rules are in [AGENTS.md](AGENTS.md), with the behavior rules and the pattern catalog in [docs/](docs/). The design is in [ARCHITECTURE.md](ARCHITECTURE.md).
Tests must not use the network, the real home directory or a running tmux server.

## Commits

Use Conventional Commits with a scope. Write a short subject in the imperative mood.

```
feat(telegram): tell the topic when a task is done
fix(telegram): send the final reply once when Stop arrives before the display
docs: state rules in comments
build: let make install replace an installed binary
test: use neutral names and paths in fixtures
```

Types in use: `feat`, `fix`, `docs`, `build`, `test`, `refactor`, `style`, `chore`.
