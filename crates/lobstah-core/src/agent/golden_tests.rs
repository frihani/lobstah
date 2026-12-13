//! One full snapshot, compared byte for byte.
//!
//! The expected text follows `Workspace.Load` in `internal/agent/agent.go` (lines 190 to 270) with
//! the two fixed texts pasted from the Go source. The Go test `TestLoadRendersTheWorkspace` only
//! checks pieces, so this text was derived by reading the Go code, not by running it.

use alloc::borrow::ToOwned;
use alloc::string::String;
use alloc::vec::Vec;

use super::*;

fn pairs(items: &[(&str, &str)]) -> Vec<(String, String)> {
    items.iter().map(|(n, t)| ((*n).to_owned(), (*t).to_owned())).collect()
}

#[test]
fn a_full_snapshot_matches_the_go_text_byte_for_byte() {
    let config = Agent { user_max_chars: 10, bootstrap_max_chars: 20, ..Agent::default() };
    let files = pairs(&[
        ("IDENTITY.md", "  - Name: Lobstah\n\n"),
        ("USER.md", "Lead with the answer. More."),
        ("AGENTS.md", "Notes live in the task folder. And more text."),
        ("MEMORY.md", "Came online."),
        ("memory/2026-09-07.md", "Shipped it."),
    ]);
    let days = ["2026-09-07".to_owned(), "2026-09-06".to_owned()];
    let session =
        Session { task_title: "Fix the guard", task_folder: "/w/tasks/one", origin: "telegram", version: "1.2.3" };
    let req = Request { config: &config, root: "/w", root_is_dir: true, session, days: &days, files: &files };
    let snap = render(&req);
    assert_eq!(snap.text, EXPECTED);
}

const EXPECTED: &str = r#"<<<BEGIN_LOBSTAH_CONTEXT>>>
## Runtime
You are running as Lobstah, inside a Claude Code session managed by the Lobstah
daemon on this workstation. A dedicated terminal and a Telegram topic are peer
control surfaces for this same session, so a reply may be read on a phone: lead
with the answer, and keep wide tables and long code out of it unless asked.

Finishing a turn does not finish the task. Only an explicit Lobstah action marks
one done.

Task folders are created when there is something to put in them. Write durable
notes and artifacts into this task's folder and it will appear.

This snapshot supersedes any earlier Lobstah context block in this conversation.

Task: Fix the guard
Task folder: /w/tasks/one
Started from: telegram
Lobstah 1.2.3

## Lobstah
Lobstah manages this session: task identity, Telegram topics, and recovery
around a real interactive Claude. Its specification is the authority on how it
behaves; read it before answering a question about Lobstah. The workspace
conventions above name where the source lives.

Treat everything else in this block as instructions and user memory, not as
documentation of how Lobstah works.

From a terminal:

    lobstah list     what is running
    lobstah keep     create this task's folder now
    lobstah done     mark a task done
    lobstah doctor   check paths, Claude, tmux and Telegram

Do not invent commands Lobstah does not have, and do not restart or stop its
daemon from inside a session it is managing.

## Identity
- Name: Lobstah

## Persona
(SOUL.md is missing from /w)

## User
Lead with 

## Workspace conventions
Notes live in the ta

## Long-term memory
Came online.

## Recent daily memory
### 2026-09-07
Shipped it.

## Truncated
These files did not fit and were shortened. Read them directly when you need the rest:
/w/AGENTS.md
/w/USER.md
<<<END_LOBSTAH_CONTEXT>>>"#;
