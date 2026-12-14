//! The tmux adapter for the `Tmux` port in `lobstah-tasks`.

mod capture;
mod client;
mod clients;
mod list;
mod paste;
mod wait;

pub use capture::{capture_args, capture_pane};
pub use client::*;
pub use clients::{activity_args, client_activity};
pub use list::{RUNTIME_TAG, TASK_TAG, list_tagged_args, read_list, tag_args, tag_calls};
pub use paste::{
    PASTE_SETTLE, delete_buffer_args, enter_args, key_args, line_ok, load_buffer_args, paste_buffer_args, paste_text,
    paste_text_buffer_args, send_key, send_line,
};
