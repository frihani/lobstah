//! The tmux adapter for the `Tmux` port in `lobstah-tasks`.

mod client;
mod paste;

pub use client::*;
pub use paste::{
    delete_buffer_args, enter_args, key_args, line_ok, load_buffer_args, paste_buffer_args, send_key, send_line,
};
