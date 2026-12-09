//! Channel ids at the SQL edge: the columns hold text, the store API keeps `i64` (CHANNEL_PLAN slice S2a).

use rusqlite::types::{ToSql, ToSqlOutput, Type, Value};
use rusqlite::{Error, Row};

/// An id bound as decimal text.
pub(super) struct Ref(pub i64);

/// An outbox id: 0 means none and is bound as the empty text.
pub(super) struct Opt(pub i64);

impl ToSql for Ref {
    fn to_sql(&self) -> rusqlite::Result<ToSqlOutput<'_>> {
        Ok(ToSqlOutput::Owned(Value::Text(self.0.to_string())))
    }
}

impl ToSql for Opt {
    fn to_sql(&self) -> rusqlite::Result<ToSqlOutput<'_>> {
        let text = if self.0 == 0 { String::new() } else { self.0.to_string() };
        Ok(ToSqlOutput::Owned(Value::Text(text)))
    }
}

fn parse(text: &str, i: usize) -> rusqlite::Result<i64> {
    if text.is_empty() {
        return Ok(0);
    }
    text.parse().map_err(|_| Error::InvalidColumnType(i, "id".to_owned(), Type::Text))
}

/// Reads an id column. The empty text reads as 0. A bad text is an error without the text in it.
pub(super) fn col(r: &Row<'_>, i: usize) -> rusqlite::Result<i64> {
    parse(&r.get::<_, String>(i)?, i)
}

/// Reads a nullable id column.
pub(super) fn col_opt(r: &Row<'_>, i: usize) -> rusqlite::Result<Option<i64>> {
    r.get::<_, Option<String>>(i)?.map(|t| parse(&t, i)).transpose()
}

/// The old signed message id of an interaction: a cleared card reads as the negative id. The one read boundary.
macro_rules! message_id_sql {
    () => {
        "CASE WHEN message_ref IS NULL THEN NULL WHEN cleared = 1 THEN -CAST(message_ref AS INTEGER)
         ELSE CAST(message_ref AS INTEGER) END"
    };
}
pub(super) use message_id_sql;
