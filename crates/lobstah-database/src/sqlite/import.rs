//! The one-time import: task rows and verbatim copies of seven Go tables, in one transaction.

use lobstah_tasks::{AppError, TaskRecord};
use rusqlite::types::Value;
use rusqlite::{Connection, Transaction, TransactionBehavior};

use super::SqliteStore;
use super::rows::insert_row;

/// The Go tables that are copied, and the only table names the import accepts.
pub const HISTORY_TABLES: [&str; 7] =
    ["tasks", "claude_sessions", "runtimes", "turns", "checkpoints", "telegram_topics", "daemon_state"];

const PREFIX: &str = "import_go_";

/// One Go table to copy: its columns with declared types, and every row.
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
        let conn = self.conn.lock().map_err(|_| AppError::Storage)?;
        let tx = Transaction::new_unchecked(&conn, TransactionBehavior::Immediate).map_err(|_| AppError::Storage)?;
        let (have_tasks, have_tables) = counts(&tx)?;
        if have_tasks > 0 || have_tables > 0 {
            return Ok(Imported::NotEmpty { tasks: have_tasks, tables: have_tables });
        }
        for t in tasks {
            insert_row(&tx, t, false).map_err(|_| AppError::Storage)?;
        }
        for table in tables {
            tx.execute_batch(&create_sql(table)?).map_err(|_| AppError::Storage)?;
            let mut stmt = tx.prepare(&insert_sql(table)?).map_err(|_| AppError::Storage)?; // no-mut: execute needs &mut Statement
            for row in &table.rows {
                stmt.execute(rusqlite::params_from_iter(row.iter())).map_err(|_| AppError::Storage)?;
            }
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
}
