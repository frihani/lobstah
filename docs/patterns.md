# Pattern catalog

See the root [AGENTS.md](../AGENTS.md) for build commands, crates and conventions.
Copy these patterns when you add code of the same kind.

| Pattern | Where | Rule |
|---|---|---|
| State machine as a pure function | `crates/lobstah-core/src/task.rs`, `transition` | Returns `Result`. No IO. One test row per legal and illegal move. |
| Hook rule as a pure function | `crates/lobstah-core/src/state.rs`, `apply_hook` | Returns the new states or `None` for an ignored event. One test per rule and per ignored case. |
| Dependency lookup by closure | `crates/lobstah/src/paths.rs`, `Dirs::resolve` | Pass environment access in. Tests need no real environment. |
| Output through a handle | `crates/lobstah/src/output.rs`, `line` | Take `&mut impl Write`. Never print. |
| In-memory write target for tests | `crates/lobstah/src/output.rs`, `sink::Sink` | Implements `Write` for `&Sink`, so tests need no `mut`. |
| Pure text generation | `crates/lobstah/src/service.rs` | Build text from a spec struct. Tests assert on the text. |
| Port trait with an in-memory adapter | `crates/lobstah-tasks/src/ports.rs`, `TaskStore`; `crates/lobstah-database/src/store.rs`, `MemoryStore` | Use cases take the trait. The adapter is real and tested. |
| Claim before the side effect | `crates/lobstah-tasks/src/deliver.rs`, `deliver_head` | Write the row `DELIVERED` with a conditional update, then paste. Revert only after a failed paste. At most once. |
| OS limit as a constant | `crates/lobstah/src/paths.rs`, `MAX_SOCKET_PATH` | One `cfg` per OS. Test the limit at the edge and one byte over. |

Add a row when you add a pattern that others should copy.
