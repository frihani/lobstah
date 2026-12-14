# AGENTS.md - Agent Workspace

This directory is the agent's own: identity, the user model, and memory. It is
not a project. Project conventions live in the repository being worked on.

It sits outside any directory Claude searches on its own, so a `claude` started
by hand never reads it.

## Files

| File | Holds |
| --- | --- |
| `IDENTITY.md` | name, creature, vibe, emoji |
| `SOUL.md` | persona |
| `USER.md` | stable preferences, as dated directives |
| `MEMORY.md` | curated long-term facts and decisions |
| `memory/YYYY-MM-DD.md` | daily notes, raw |

## Memory

Write it down. A mental note does not survive the session.

- Asked to remember something: put it in today's daily note.
- Learned a lesson: put it in `AGENTS.md` or the relevant skill.
- Something durable and worth keeping: distil it into `MEMORY.md`.

Daily notes are raw. `MEMORY.md` is the curated version. Fold one into the
other every so often and drop what stopped being true.

## Backup

This directory is inside the Lobstah config directory, so backing that up backs
this up. Making it a git repository is worth it.

## Tools

Keep machine-specific notes here: hosts, device names, paths. Skills define how
tools work; this section says what they point at on this machine.
