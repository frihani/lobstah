//! Test support: a scratch directory under `target/` and the Go schema text.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

/// The Go tables the import reads or copies, as the original migrations leave them.
/// The columns of `tasks`, `claude_sessions` and `runtimes` follow `0001` and the later `ALTER` lines.
/// `telegram_topics` and `daemon_state` follow the Go migrations (0001, 0008 to 0011). The turns and checkpoints tables carry fewer columns.
pub const GO_SCHEMA: &str = "
CREATE TABLE schema_migrations (version INTEGER PRIMARY KEY, applied_at TEXT NOT NULL);
CREATE TABLE tasks (id TEXT PRIMARY KEY, title TEXT NOT NULL, slug TEXT NOT NULL, origin TEXT NOT NULL,
  lifecycle_state TEXT NOT NULL, turn_state TEXT NOT NULL, runtime_state TEXT NOT NULL, recovery_state TEXT NOT NULL,
  root_cwd TEXT NOT NULL, task_path TEXT, first_prompt TEXT, last_activity_at TEXT NOT NULL, created_at TEXT NOT NULL,
  updated_at TEXT NOT NULL, completed_at TEXT, archived_at TEXT, launch_args_json TEXT NOT NULL DEFAULT '[]',
  salvaged_from_session_id TEXT, starred_at TEXT, pending_title TEXT, stop_when_idle INTEGER NOT NULL DEFAULT 0);
CREATE TABLE claude_sessions (id TEXT PRIMARY KEY, task_id TEXT NOT NULL, sequence INTEGER NOT NULL, source TEXT NOT NULL,
  transcript_path TEXT, model TEXT, permission_mode TEXT, created_at TEXT NOT NULL, ended_at TEXT,
  active INTEGER NOT NULL DEFAULT 1, runtime_id TEXT, end_reason TEXT, adopted INTEGER NOT NULL DEFAULT 0);
CREATE TABLE runtimes (id TEXT PRIMARY KEY, task_id TEXT NOT NULL, claude_session_id TEXT NOT NULL, tmux_session TEXT NOT NULL,
  cwd TEXT NOT NULL, state TEXT NOT NULL, pid INTEGER, started_at TEXT NOT NULL, ended_at TEXT, exit_code INTEGER,
  end_reason TEXT, clean_end INTEGER NOT NULL DEFAULT 0, claude_path TEXT NOT NULL DEFAULT '',
  launch_args_json TEXT NOT NULL DEFAULT '[]', settings_path TEXT NOT NULL DEFAULT '');
CREATE TABLE turns (id TEXT PRIMARY KEY, task_id TEXT NOT NULL, claude_session_id TEXT NOT NULL, user_prompt TEXT,
  assistant_message TEXT, state TEXT NOT NULL);
CREATE TABLE checkpoints (id TEXT PRIMARY KEY, task_id TEXT NOT NULL, last_prompt TEXT, created_at TEXT NOT NULL);
CREATE TABLE telegram_topics (task_id TEXT PRIMARY KEY, chat_id INTEGER, thread_id INTEGER, current_title TEXT NOT NULL,
  created_at TEXT NOT NULL, updated_at TEXT NOT NULL, closed_at TEXT, icon_custom_emoji_id TEXT NOT NULL DEFAULT '',
  status_message_id INTEGER NOT NULL DEFAULT 0, status_text TEXT NOT NULL DEFAULT '', topic_deleted_at TEXT);
CREATE TABLE daemon_state (key TEXT PRIMARY KEY, value TEXT NOT NULL, updated_at TEXT NOT NULL);
";

/// The Go prediction tables as 0016, 0017 and 0018 leave them, without the CHECK lines so a test can plant a bad row.
pub const GO_BETS_SCHEMA: &str = "
CREATE TABLE bets (id TEXT PRIMARY KEY, claim TEXT NOT NULL, domain TEXT NOT NULL, confidence REAL NOT NULL,
  task_id TEXT REFERENCES tasks(id), opened_at TEXT NOT NULL, due_at TEXT, resolved_at TEXT, outcome INTEGER, note TEXT,
  withdrawn_at TEXT, resolves TEXT NOT NULL DEFAULT '');
CREATE TABLE bet_forecasts (id INTEGER PRIMARY KEY, bet_id TEXT NOT NULL REFERENCES bets(id) ON DELETE CASCADE,
  confidence REAL NOT NULL, stated_at TEXT NOT NULL, reason TEXT NOT NULL DEFAULT '');
";

pub struct TestDir(pub PathBuf);

impl TestDir {
    pub fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let n = NEXT.fetch_add(1, Ordering::SeqCst);
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/test-tmp")
            .join(format!("import-{}-{n}", std::process::id()));
        std::fs::create_dir_all(&path).unwrap();
        Self(path)
    }

    pub fn join(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }
}

impl Drop for TestDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

pub const T1: &str = "0a1b2c3d-0000-4000-8000-000000000001";
pub const T2: &str = "0a1b2c3d-0000-4000-8000-000000000002";
pub const S1: &str = "11111111-2222-4333-8444-555555555551";
pub const S2: &str = "11111111-2222-4333-8444-555555555552";

/// Writes a Go-shaped database at `path` with two tasks: T1 open and paused with one turn, T2 done.
pub fn go_db(path: &Path, extra_sql: &str) {
    let conn = rusqlite::Connection::open(path).unwrap();
    conn.execute_batch(GO_SCHEMA).unwrap();
    conn.execute_batch(&format!(
        "INSERT INTO schema_migrations VALUES (27, '2026-01-01T00:00:00Z');
         INSERT INTO tasks (id, title, slug, origin, lifecycle_state, turn_state, runtime_state, recovery_state, root_cwd,
           last_activity_at, created_at, updated_at, completed_at, launch_args_json) VALUES
           ('{T1}', 'One', 'one', 'desktop', 'OPEN', 'WAITING', 'PAUSED', 'RESUMABLE', '/w/1', '2026-12-03T10:00:00Z',
            '2026-12-03T10:00:00.5Z', '2026-12-03T10:05:00Z', NULL, '[\"--effort\",\"low\"]'),
           ('{T2}', 'Two', 'two', 'telegram', 'DONE', 'WAITING', 'NONE', 'NONE', '/w/2', '2026-12-03T11:00:00Z',
            '2026-12-03T11:00:00.25Z', '2026-12-03T11:05:00Z', '2026-12-03T11:05:00.75Z', '[]');
         INSERT INTO claude_sessions (id, task_id, sequence, source, created_at) VALUES
           ('{S1}', '{T1}', 1, 'startup', '2026-12-03T10:00:00Z'), ('{S2}', '{T2}', 1, 'startup', '2026-12-03T11:00:00Z');
         INSERT INTO runtimes (id, task_id, claude_session_id, tmux_session, cwd, state, started_at) VALUES
           ('r1', '{T1}', '{S1}', 'lb-0a1b2c-one', '/w/1', 'PAUSED', '2026-12-03T10:00:00Z'),
           ('r2', '{T2}', '{S2}', 'lb-0a1b2c-two', '/w/2', 'NONE', '2026-12-03T11:00:00Z');
         INSERT INTO turns VALUES ('t1', '{T1}', '{S1}', 'hi', 'hello', 'WAITING');
         INSERT INTO daemon_state VALUES ('offset', '42', '2026-12-03T10:00:00Z');
         {extra_sql}"
    ))
    .unwrap();
}
