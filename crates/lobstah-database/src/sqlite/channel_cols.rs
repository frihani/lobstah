//! Channel ids at the SQL edge: the columns hold text, the port gives the text id types.

use lobstah_core::channel::ids::{AreaId, ChannelName, IdError, MessageId, ThreadId};
use lobstah_core::channel::surface::SurfaceRef;
use rusqlite::types::Type;
use rusqlite::{Error, Row};

fn bad(i: usize) -> Error {
    Error::InvalidColumnType(i, "id".to_owned(), Type::Text)
}

fn id<T>(r: &Row<'_>, i: usize, parse: fn(&str) -> Result<T, IdError>) -> rusqlite::Result<T> {
    parse(&r.get::<_, String>(i)?).map_err(|_| bad(i))
}

fn id_opt<T>(r: &Row<'_>, i: usize, parse: fn(&str) -> Result<T, IdError>) -> rusqlite::Result<Option<T>> {
    let text = r.get::<_, String>(i)?;
    if text.is_empty() { Ok(None) } else { parse(&text).map(Some).map_err(|_| bad(i)) }
}

/// Reads an area column. The empty text is an error.
pub(super) fn area(r: &Row<'_>, i: usize) -> rusqlite::Result<AreaId> {
    id(r, i, AreaId::parse)
}

/// Reads a thread column. The empty text is an error.
pub(super) fn thread(r: &Row<'_>, i: usize) -> rusqlite::Result<ThreadId> {
    id(r, i, ThreadId::parse)
}

/// Reads an area column where the empty text means none.
pub(super) fn area_opt(r: &Row<'_>, i: usize) -> rusqlite::Result<Option<AreaId>> {
    id_opt(r, i, AreaId::parse)
}

/// Reads a thread column where the empty text means none.
pub(super) fn thread_opt(r: &Row<'_>, i: usize) -> rusqlite::Result<Option<ThreadId>> {
    id_opt(r, i, ThreadId::parse)
}

/// Reads a surface from an area column and the thread column after it.
pub(super) fn surface(r: &Row<'_>, channel: &ChannelName, i: usize) -> rusqlite::Result<SurfaceRef> {
    Ok(SurfaceRef { channel: channel.clone(), area: area(r, i)?, thread: thread(r, i + 1)? })
}

/// Reads a nullable message column.
pub(super) fn message_opt(r: &Row<'_>, i: usize) -> rusqlite::Result<Option<MessageId>> {
    r.get::<_, Option<String>>(i)?.map(|t| MessageId::parse(&t).map_err(|_| bad(i))).transpose()
}
