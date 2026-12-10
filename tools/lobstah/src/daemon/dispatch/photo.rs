//! `task.send_photo` (SPEC 79.2). The daemon reads the file, not the client (rule 8: only the path goes over RPC).
//!
//! The caption passes redaction and the 1024 unit cut. The photo bytes are not text and never pass redaction.
//! Every check runs before the network call. No lock is held during the file read or the network call.
//! No path, caption or file name is logged. The path appears only in the error returned to the caller.

use std::io::Read;

use lobstah_core::channel::Outgoing;
use lobstah_core::channel::paths::{base_name, is_absolute};
use lobstah_tasks::{ChannelSurfaces, SurfaceRow};
use lobstah_telegram::ids;
use lobstah_telegram::photo_rules::{MAX_PHOTO_BYTES, caption, over_limit};

use super::*;

#[derive(Deserialize)]
struct PhotoParams {
    selector: String,
    path: String,
    #[serde(default)]
    caption: Option<String>,
}

fn invalid(id: &str, text: &str) -> Response {
    Response::fail(id, ErrorCode::InvalidRequest, text)
}

#[derive(Clone, Copy)]
enum Kind {
    Dir,
    Regular,
    Other,
}

fn kind_of(meta: &std::fs::Metadata) -> Kind {
    if meta.is_dir() {
        Kind::Dir
    } else if meta.is_file() {
        Kind::Regular
    } else {
        Kind::Other
    }
}

/// The refusal for what stat found, or `None` when the file may be read. SPEC 79.2 rule 4.
fn stat_refusal(path: &str, kind: Kind, len: u64) -> Option<String> {
    if matches!(kind, Kind::Dir) {
        Some(format!("{path} is a directory"))
    } else if matches!(kind, Kind::Other) {
        Some(format!("{path} is not a regular file"))
    } else if over_limit(len) {
        Some(format!("{path} is {len} bytes, over the {MAX_PHOTO_BYTES} byte photo limit"))
    } else {
        None
    }
}

/// Reads the file. The size comes from metadata first, and at most limit plus one byte is read.
fn read_photo(path: &str) -> Result<Vec<u8>, String> {
    let meta = std::fs::metadata(path).map_err(|e| format!("{path} cannot be read: {}", e.kind()))?;
    if let Some(why) = stat_refusal(path, kind_of(&meta), meta.len()) {
        return Err(why);
    }
    let file = std::fs::File::open(path).map_err(|e| format!("{path} cannot be read: {}", e.kind()))?;
    read_bounded(file, path, MAX_PHOTO_BYTES)
}

/// Reads at most `limit` plus one byte. More than `limit` is refused, never returned cut short.
fn read_bounded(reader: impl Read, path: &str, limit: u64) -> Result<Vec<u8>, String> {
    let mut data = Vec::new(); // no-mut: read_to_end fills it
    reader
        .take(limit.saturating_add(1))
        .read_to_end(&mut data)
        .map_err(|e| format!("{path} cannot be read: {}", e.kind()))?;
    let len = u64::try_from(data.len()).unwrap_or(u64::MAX);
    if len > limit {
        return Err(format!("{path} is {len} bytes, over the {limit} byte photo limit"));
    }
    Ok(data)
}

/// The chat and thread of a stored topic row. Both come from the row, never from the config.
fn target(row: &SurfaceRow) -> Option<(i64, i64)> {
    ids::ids_of(&row.surface).filter(|&(_, thread)| thread > 0)
}

/// The name sent to Telegram: the base name through redaction, `photo` when nothing is left.
fn sent_name(base: &str) -> String {
    let redacted = Outgoing::new(base);
    if redacted.as_str().trim().is_empty() { "photo".to_owned() } else { redacted.as_str().to_owned() }
}

pub(super) fn photo_response(state: &State, id: &str, params: &Value) -> Response {
    let Ok(p) = serde_json::from_value::<PhotoParams>(params.clone()) else {
        return invalid(id, "invalid params: selector and path are required");
    };
    // Rule 2.
    let Some(wire) = state.photo.get() else { return invalid(id, "telegram is not connected") };
    let task = match state.tasks.get_task(&p.selector) {
        Ok(t) => t,
        Err(e) => return Response::fail(id, code_for(&e), &e.to_string()),
    };
    // Rules 3 and 9: the thread id is read now, and a missing topic is never created here.
    let (chat, thread) = match wire.store.surface(&ids::CHANNEL, task.id.as_str()).map(|r| r.as_ref().and_then(target))
    {
        Ok(Some(pair)) => pair,
        Ok(None) => return invalid(id, "task has no telegram topic yet: no topic is recorded"),
        Err(e) => return invalid(id, &format!("task has no telegram topic yet: {e}")),
    };
    if !is_absolute(&p.path) {
        return invalid(id, "the path must be absolute");
    }
    // Rules 4 and 5.
    let data = match read_photo(&p.path) {
        Ok(d) => d,
        Err(why) => return invalid(id, &why),
    };
    let text = caption(p.caption.as_deref().unwrap_or(""));
    // Rules 6, 7 and 10: one call, no retry, and the Telegram error comes back as it is.
    let original = base_name(&p.path);
    match wire.client.send_photo(chat, thread, text.as_ref(), &sent_name(&original), &original, &data) {
        Ok(sent) => Response::ok(id, json!({"message_id": sent.message_id})),
        Err(e) => Response::fail(id, ErrorCode::Internal, &e.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(chat_id: i64, thread_id: i64) -> SurfaceRow {
        SurfaceRow {
            surface: ids::surface(chat_id, thread_id),
            title: String::new(),
            closed: false,
            created_at: 0,
            recreate_ok_at: 0,
        }
    }

    #[test]
    fn the_target_is_the_chat_and_thread_of_the_row() {
        assert_eq!(target(&row(-100_222, 9)), Some((-100_222, 9)));
        assert_eq!(target(&row(-100_222, 0)), None);
    }

    #[test]
    fn a_secret_in_the_file_name_is_redacted() {
        let secret = format!("{}{}", "ghp_", "abcdefghijklmnop1234");
        let name = sent_name(&format!("{secret}.png"));
        assert!(name.contains("[redacted]"), "{name}");
        assert!(!name.contains("abcdefghijklmnop1234"));
        assert_eq!(sent_name("shot.png"), "shot.png");
        assert_eq!(sent_name(""), "photo");
    }

    #[test]
    fn a_character_device_is_refused_before_any_read() {
        assert_eq!(read_photo("/dev/zero").unwrap_err(), "/dev/zero is not a regular file");
    }

    #[test]
    fn the_bounded_read_refuses_more_than_the_limit() {
        let err = read_bounded(std::io::repeat(0), "/p", 8).unwrap_err();
        assert_eq!(err, "/p is 9 bytes, over the 8 byte photo limit");
        assert_eq!(read_bounded(std::io::repeat(0).take(8), "/p", 8).unwrap().len(), 8);
    }

    #[test]
    fn stat_refusals() {
        assert_eq!(stat_refusal("/d", Kind::Dir, 0).unwrap(), "/d is a directory");
        assert_eq!(stat_refusal("/s", Kind::Other, 0).unwrap(), "/s is not a regular file");
        assert!(stat_refusal("/f", Kind::Regular, 10_485_760).is_none());
        assert_eq!(
            stat_refusal("/f", Kind::Regular, 10_485_761).unwrap(),
            "/f is 10485761 bytes, over the 10485760 byte photo limit"
        );
    }
}
