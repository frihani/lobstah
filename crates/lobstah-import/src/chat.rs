//! The Telegram part of the import: Go topic rows become `channel_surfaces` rows, the Go offset becomes the cursor.

use std::collections::HashSet;

use lobstah_core::channel::ids::{AreaId, ChannelName, ThreadId};
use lobstah_core::channel::surface::SurfaceRef;
use lobstah_database::{ChatImport, ImportSurface};
use lobstah_tasks::{SurfaceRow, TaskRecord};

use crate::time::unix_ms;

/// The channel name of every Telegram row, as `lobstah_telegram::ids::CHANNEL` writes it.
const CHANNEL: ChannelName = ChannelName::from_static("telegram");

/// The key of the Go offset in `daemon_state`. Go saves the highest update id plus one, the id to ask for next.
pub const OFFSET_KEY: &str = "telegram_update_offset";

/// One row of the Go `telegram_topics` table, the columns the mapping reads.
#[derive(Clone, Debug, Default)]
pub struct GoTopic {
    pub task_id: String,
    pub chat_id: Option<i64>,
    pub thread_id: Option<i64>,
    pub title: String,
    pub created_at: String,
    pub updated_at: String,
    pub closed_at: Option<String>,
    pub topic_deleted_at: Option<String>,
}

/// What the Telegram rows of the Go file become.
#[derive(Debug)]
pub struct ChatPlan {
    pub rows: ChatImport,
    /// Go topic rows that make no surface.
    pub skipped: usize,
    /// The Go file has no topic row and no offset row: print nothing about Telegram.
    pub silent: bool,
    /// The cursor text to carry, or why it is not carried.
    pub offset: Result<String, String>,
}

impl ChatPlan {
    /// The plan of an import that leaves the chat data out: no surface, no cursor, nothing to print.
    pub fn left_out() -> Self {
        Self { rows: ChatImport::default(), skipped: 0, silent: true, offset: Err("left out".to_owned()) }
    }

    /// The number of surfaces to write.
    pub fn surfaces(&self) -> usize {
        self.rows.surfaces.len()
    }
}

fn set(text: &Option<String>) -> bool {
    text.as_deref().is_some_and(|t| !t.is_empty())
}

/// The surface of one topic row, or `None` when the row makes none. Go columns that have no Rust meaning are not read:
/// `status_message_id` is a pinned status message the Rust code has no field for (`header_ref` has no reader),
/// and `icon_custom_emoji_id` is a Telegram emoji id while `icon` holds a state code, so both keep their defaults.
fn surface(t: &GoTopic, imported: &HashSet<&str>) -> Option<ImportSurface> {
    let (chat, thread) = (t.chat_id.filter(|n| *n != 0)?, t.thread_id.filter(|n| *n != 0)?);
    if set(&t.topic_deleted_at) || !imported.contains(t.task_id.as_str()) {
        return None;
    }
    let created_at = unix_ms(&t.created_at)?;
    let surface =
        SurfaceRef { channel: CHANNEL, area: AreaId::from_number(chat), thread: ThreadId::from_number(thread) };
    let row = SurfaceRow { surface, title: t.title.clone(), closed: set(&t.closed_at), created_at, recreate_ok_at: 0 };
    Some(ImportSurface { task_id: t.task_id.clone(), row, updated_at: unix_ms(&t.updated_at).unwrap_or(created_at) })
}

/// The cursor text of the Go offset. Both builds store the next update id to ask for, as decimal text.
fn cursor(offset: Option<&str>) -> Result<String, String> {
    let Some(text) = offset else { return Err("the Go file has no offset row".to_owned()) };
    match text.trim().parse::<i64>() {
        Ok(n) if n > 0 => Ok(format!("{n}")),
        _ => Err(format!("the Go offset is not a positive number: {text:?}")),
    }
}

/// Plans the Telegram rows for the tasks that the import writes.
pub fn plan(topics: &[GoTopic], offset: Option<&str>, tasks: &[TaskRecord]) -> ChatPlan {
    let imported: HashSet<&str> = tasks.iter().map(|t| t.id.as_str()).collect();
    let surfaces: Vec<ImportSurface> = topics.iter().filter_map(|t| surface(t, &imported)).collect();
    let silent = topics.is_empty() && offset.is_none();
    let offset = cursor(offset);
    let cursor = offset.as_ref().ok().map(|c| (CHANNEL, c.clone()));
    ChatPlan { skipped: topics.len() - surfaces.len(), silent, rows: ChatImport { surfaces, cursor }, offset }
}
