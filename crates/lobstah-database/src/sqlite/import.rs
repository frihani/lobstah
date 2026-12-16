//! The one-time import: task rows and verbatim copies of seven history tables, in one transaction.

use lobstah_core::channel::ids::ChannelName;
use lobstah_core::ids::TaskId;
use lobstah_tasks::{AppError, SurfaceRow, TaskRecord};
use rusqlite::types::Value;
use rusqlite::{Connection, Transaction, TransactionBehavior};

use super::SqliteStore;
use super::pending_title;
use super::rows::insert_row;
use super::star;

/// The history tables that are copied, and the only table names the import accepts.
pub const HISTORY_TABLES: [&str; 7] =
    ["tasks", "claude_sessions", "runtimes", "turns", "checkpoints", "telegram_topics", "daemon_state"];

const PREFIX: &str = "import_go_";

/// One history table to copy: its columns with declared types, and every row.
#[derive(Clone, Debug)]
pub struct HistoryTable {
    /// A name from [`HISTORY_TABLES`].
    pub name: String,
    /// Column name and declared type, as `PRAGMA table_info` reports them.
    pub columns: Vec<(String, String)>,
    pub rows: Vec<Vec<Value>>,
}

fn target_name(name: &str) -> Result<String, AppError> {
    if HISTORY_TABLES.contains(&name) { Ok(format!("{PREFIX}{name}")) } else { Err(AppError::Storage) }
}

fn plain(text: &str, extra: &str) -> bool {
    text.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || extra.contains(c))
}

fn create_sql(table: &HistoryTable) -> Result<String, AppError> {
    let name = target_name(&table.name)?;
    let valid = !table.columns.is_empty()
        && table.columns.iter().all(|(c, ty)| !c.is_empty() && plain(c, "") && plain(ty, " (),"));
    if !valid {
        return Err(AppError::Storage);
    }
    let cols: Vec<String> = table.columns.iter().map(|(c, ty)| format!("\"{c}\" {ty}")).collect();
    Ok(format!("CREATE TABLE {name} ({})", cols.join(", ")))
}

fn insert_sql(table: &HistoryTable) -> Result<String, AppError> {
    let name = target_name(&table.name)?;
    let cols: Vec<String> = table.columns.iter().map(|(c, _)| format!("\"{c}\"")).collect();
    let marks: Vec<String> = (1..=table.columns.len()).map(|i| format!("?{i}")).collect();
    Ok(format!("INSERT INTO {name} ({}) VALUES ({})", cols.join(", "), marks.join(", ")))
}

/// One surface to write with the import. `updated_at` is Unix ms.
#[derive(Clone, Debug)]
pub struct ImportSurface {
    pub task_id: String,
    pub row: SurfaceRow,
    pub updated_at: i64,
}

/// The chat rows that go in the import transaction: the surfaces and the cursor of one channel.
#[derive(Clone, Debug, Default)]
pub struct ChatImport {
    pub surfaces: Vec<ImportSurface>,
    pub cursor: Option<(ChannelName, String)>,
}

/// The prediction rows, as plain values in a fixed column order.
/// A bet row is: id, claim, domain, confidence, task_id, opened_at, due_at, resolved_at, outcome, note,
/// withdrawn_at, resolves. A forecast row is: bet_id, confidence, stated_at, reason.
#[derive(Clone, Debug, Default)]
pub struct BetImport {
    pub bets: Vec<Vec<Value>>,
    pub forecasts: Vec<Vec<Value>>,
}

const INSERT_BET: &str = "INSERT INTO bets (id, claim, domain, confidence, task_id, opened_at, due_at, resolved_at, \
     outcome, note, withdrawn_at, resolves) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)";
const INSERT_FORECAST: &str =
    "INSERT INTO bet_forecasts (bet_id, confidence, stated_at, reason) VALUES (?1, ?2, ?3, ?4)";

fn insert_rows(tx: &Transaction<'_>, sql: &str, rows: &[Vec<Value>]) -> Result<(), AppError> {
    let mut stmt = tx.prepare(sql).map_err(|_| AppError::Storage)?; // no-mut: execute needs &mut Statement
    for row in rows {
        stmt.execute(rusqlite::params_from_iter(row.iter())).map_err(|_| AppError::Storage)?;
    }
    Ok(())
}

/// What `import_all` did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Imported {
    Done,
    /// The database held rows when the write transaction began. Nothing was written.
    NotEmpty {
        tasks: usize,
        tables: usize,
    },
}

fn counts(conn: &Connection) -> Result<(usize, usize), AppError> {
    let count = |sql: &str| -> Result<usize, AppError> {
        let n: i64 = conn.query_row(sql, [], |r| r.get(0)).map_err(|_| AppError::Storage)?;
        usize::try_from(n).map_err(|_| AppError::Storage)
    };
    let tasks = count("SELECT count(*) FROM tasks")?;
    let tables =
        count("SELECT count(*) FROM sqlite_master WHERE type = 'table' AND name LIKE 'import\\_go\\_%' ESCAPE '\\'")?;
    Ok((tasks, tables))
}

impl SqliteStore {
    /// How many tasks the database holds, and how many `import_go_` tables.
    ///
    /// # Errors
    ///
    /// Fails when the database cannot be read.
    pub fn import_state(&self) -> Result<(usize, usize), AppError> {
        let conn = self.conn.lock().map_err(|_| AppError::Storage)?;
        counts(&conn)
    }

    /// How many bets and bet forecasts the database holds.
    ///
    /// # Errors
    ///
    /// Fails when the tables cannot be read.
    pub fn import_bet_counts(&self) -> Result<(usize, usize), AppError> {
        let conn = self.conn.lock().map_err(|_| AppError::Storage)?;
        let count = |table: &str| -> Result<usize, AppError> {
            let n: i64 = conn
                .query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r.get(0))
                .map_err(|_| AppError::Storage)?;
            usize::try_from(n).map_err(|_| AppError::Storage)
        };
        Ok((count("bets")?, count("bet_forecasts")?))
    }

    /// Row count of `import_go_<name>`. `name` must be one of [`HISTORY_TABLES`].
    ///
    /// # Errors
    ///
    /// Fails for an unknown name or when the table cannot be read.
    pub fn history_count(&self, name: &str) -> Result<usize, AppError> {
        let table = target_name(name)?;
        let conn = self.conn.lock().map_err(|_| AppError::Storage)?;
        let n: i64 = conn
            .query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r.get(0))
            .map_err(|_| AppError::Storage)?;
        usize::try_from(n).map_err(|_| AppError::Storage)
    }

    /// Inserts every task and creates and fills every history table, in one immediate transaction that first
    /// checks the database is still empty. Any failure rolls all back.
    ///
    /// # Errors
    ///
    /// Fails for a table name outside the allowlist, a column name with other characters than letters,
    /// digits and `_`, or any SQLite error.
    pub fn import_all(&self, tasks: &[TaskRecord], tables: &[HistoryTable]) -> Result<Imported, AppError> {
        self.import_all_with_chat(tasks, tables, &ChatImport::default())
    }

    /// `import_all`, and in the same transaction one `channel_surfaces` row per entry of `chat.surfaces` and the
    /// `channel_state` cursor. A surface whose task is not in `tasks` fails the whole write. Icon and header stay default.
    ///
    /// # Errors
    ///
    /// As `import_all`, and any SQLite error on the surface or cursor rows.
    pub fn import_all_with_chat(
        &self,
        tasks: &[TaskRecord],
        tables: &[HistoryTable],
        chat: &ChatImport,
    ) -> Result<Imported, AppError> {
        self.import_all_with_titles(tasks, tables, chat, &[])
    }

    /// `import_all_with_chat`, and in the same transaction the `pending_title` of each `titles` entry (empty
    /// stores NULL). A title whose task is not in `tasks` fails the whole write.
    ///
    /// # Errors
    ///
    /// As `import_all_with_chat`, and any SQLite error on a title write.
    pub fn import_all_with_titles(
        &self,
        tasks: &[TaskRecord],
        tables: &[HistoryTable],
        chat: &ChatImport,
        titles: &[(TaskId, String)],
    ) -> Result<Imported, AppError> {
        self.import_all_full(tasks, tables, chat, titles, &BetImport::default(), &[])
    }

    /// `import_all_with_titles`, and in the same transaction the bets and forecasts of `bets`. A bet row whose
    /// `task_id` is not in `tasks` fails the whole write.
    ///
    /// # Errors
    ///
    /// As `import_all_with_titles`, and any SQLite error on a bet, forecast or star row. `stars` sets `starred_at` without a `updated_at` bump.
    pub fn import_all_full(
        &self,
        tasks: &[TaskRecord],
        tables: &[HistoryTable],
        chat: &ChatImport,
        titles: &[(TaskId, String)],
        bets: &BetImport,
        stars: &[(TaskId, String)],
    ) -> Result<Imported, AppError> {
        let conn = self.conn.lock().map_err(|_| AppError::Storage)?;
        let tx = Transaction::new_unchecked(&conn, TransactionBehavior::Immediate).map_err(|_| AppError::Storage)?;
        let (have_tasks, have_tables) = counts(&tx)?;
        if have_tasks > 0 || have_tables > 0 {
            return Ok(Imported::NotEmpty { tasks: have_tasks, tables: have_tables });
        }
        for t in tasks {
            insert_row(&tx, t, false).map_err(|_| AppError::Storage)?;
        }
        for (id, title) in titles {
            pending_title::set(&tx, id, title)?;
        }
        for (id, at) in stars {
            star::set_raw(&tx, id, at)?;
        }
        for table in tables {
            tx.execute_batch(&create_sql(table)?).map_err(|_| AppError::Storage)?;
            let mut stmt = tx.prepare(&insert_sql(table)?).map_err(|_| AppError::Storage)?; // no-mut: execute needs &mut Statement
            for row in &table.rows {
                stmt.execute(rusqlite::params_from_iter(row.iter())).map_err(|_| AppError::Storage)?;
            }
        }
        insert_rows(&tx, INSERT_BET, &bets.bets)?;
        insert_rows(&tx, INSERT_FORECAST, &bets.forecasts)?;
        for s in &chat.surfaces {
            let at = &s.row.surface;
            tx.execute(
                "INSERT INTO channel_surfaces (task_id, channel, area_ref, thread_ref, current_title, closed, \
                 recreate_ok_at, created_at, updated_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                rusqlite::params![
                    s.task_id,
                    at.channel.as_str(),
                    at.area.as_str(),
                    at.thread.as_str(),
                    s.row.title,
                    i64::from(s.row.closed),
                    s.row.recreate_ok_at,
                    s.row.created_at,
                    s.updated_at
                ],
            )
            .map_err(|_| AppError::Storage)?;
        }
        if let Some((channel, cursor)) = &chat.cursor {
            tx.execute(
                "INSERT INTO channel_state (channel, cursor) VALUES (?1, ?2)",
                rusqlite::params![channel.as_str(), cursor],
            )
            .map_err(|_| AppError::Storage)?;
        }
        tx.commit().map_err(|_| AppError::Storage)?;
        Ok(Imported::Done)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn table(name: &str, col: &str) -> HistoryTable {
        HistoryTable {
            name: name.to_owned(),
            columns: vec![(col.to_owned(), "TEXT".to_owned())],
            rows: vec![vec![Value::Text("a".to_owned())]],
        }
    }

    #[test]
    fn names_outside_the_allowlist_are_refused() {
        assert!(create_sql(&table("tasks", "id")).is_ok());
        assert!(create_sql(&table("sqlite_master", "id")).is_err());
        assert!(create_sql(&table("tasks; DROP TABLE tasks", "id")).is_err());
    }

    #[test]
    fn column_names_must_be_plain() {
        for bad in ["a b", "a\"b", "a;b", "", "a-b"] {
            assert!(create_sql(&table("tasks", bad)).is_err(), "{bad}");
        }
        assert!(create_sql(&table("tasks", "task_id2")).is_ok());
    }

    #[test]
    fn sql_uses_the_prefixed_name() {
        assert_eq!(create_sql(&table("turns", "id")).unwrap(), "CREATE TABLE import_go_turns (\"id\" TEXT)");
        assert_eq!(insert_sql(&table("turns", "id")).unwrap(), "INSERT INTO import_go_turns (\"id\") VALUES (?1)");
    }

    fn open_store(name: &str) -> (SqliteStore, std::path::PathBuf) {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/test-tmp").join(name);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("state.db");
        let _ = std::fs::remove_file(&path);
        (SqliteStore::open(&path).unwrap(), dir)
    }

    fn record(n: u8) -> TaskRecord {
        use lobstah_core::ids::{ClaudeSessionId, RuntimeId, SessionName};
        use lobstah_core::state::{Recovery, Runtime, Turn};
        use lobstah_core::task::Lifecycle;
        let id = TaskId::from_bytes([n; 16]);
        TaskRecord {
            short_id: id.short_id(),
            tmux_session: SessionName::parse(&format!("lb-{}", id.short_id())).unwrap(),
            id,
            title: "t".to_owned(),
            slug: "s".to_owned(),
            origin: "desktop".to_owned(),
            cwd: "/w".to_owned(),
            lifecycle: Lifecycle::Open,
            runtime: Runtime::Starting,
            turn: Turn::New,
            runtime_id: Some(RuntimeId::from_bytes([n; 16])),
            recovery: Recovery::None,
            claude_started: false,
            launch_args: Vec::new(),
            claude_session_id: ClaudeSessionId::from_bytes([n; 16]),
            created_at: "2030-01-01T00:00:00Z".to_owned(),
            updated_at: "2030-01-01T00:00:00Z".to_owned(),
            completed_at: None,
        }
    }

    #[test]
    fn the_import_call_writes_the_pending_title() {
        use lobstah_tasks::TaskStore;
        let (store, dir) = open_store("import-titles-ok");
        let (a, b) = (record(1), record(2));
        let titles = [(a.id.clone(), "Better".to_owned()), (b.id.clone(), String::new())];
        let done = store.import_all_with_titles(&[a.clone(), b.clone()], &[], &ChatImport::default(), &titles);
        assert_eq!(done.unwrap(), Imported::Done);
        assert_eq!(store.pending_title(&a.id).unwrap().as_deref(), Some("Better"));
        assert_eq!(store.pending_title(&b.id).unwrap(), None);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_failed_title_write_leaves_no_task_rows() {
        let (store, dir) = open_store("import-titles-fail");
        let a = record(1);
        let titles = [(a.id.clone(), "Ok".to_owned()), (TaskId::from_bytes([9; 16]), "Stray".to_owned())];
        assert!(store.import_all_with_titles(&[a], &[], &ChatImport::default(), &titles).is_err());
        assert_eq!(store.import_state().unwrap(), (0, 0));
        let _ = std::fs::remove_dir_all(dir);
    }
}
