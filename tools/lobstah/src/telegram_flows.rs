//! The Telegram side of the neutral inbound handler: each seam of `lobstah_chat::inbound::Flows` over `Handler`.
//!
//! Every seam maps a neutral place to the thread number the use cases take. Thread 0 is General.

use lobstah_chat::commands::Dispatch;
use lobstah_chat::inbound::{Flows, LookupFailed};
use lobstah_core::channel::Name;
use lobstah_core::channel::ids::ActionId;
use lobstah_core::channel::surface::{MessageRef, SurfaceRef};
use lobstah_tasks::ChannelSurfaces;
use lobstah_telegram::{CallbackFacts, ids};

use crate::telegram_command::WORDS;
use crate::telegram_handler::{GENERAL, Handler, To};

/// The topic number of a place. `None` for General, or for a thread that is not a number.
pub(crate) fn thread_of(at: &SurfaceRef) -> Option<i64> {
    ids::thread_id(&at.thread).filter(|t| *t != 0)
}

pub(crate) fn to(at: &SurfaceRef) -> To<'static> {
    To::Thread(thread_of(at).unwrap_or(GENERAL))
}

impl Flows for Handler {
    fn top_level(&self, at: &SurfaceRef) -> bool {
        thread_of(at).is_none()
    }

    fn task_at(&self, at: &SurfaceRef) -> Result<Option<String>, LookupFailed> {
        self.store.task_of_thread(at).map_err(|_| LookupFailed)
    }

    fn bot_name(&self, text: &str) -> Option<String> {
        self.username(text)
    }

    fn reply(&self, at: &SurfaceRef, line: &str) {
        self.say(&to(at), line);
    }

    fn send_text(&self, task: &str, text: &str, at: &SurfaceRef) {
        self.deliver(task, text, &to(at));
    }

    fn start_task(&self, text: &str, adopt: Option<&SurfaceRef>) {
        self.new_task_in(text, adopt.and_then(thread_of));
    }

    fn run_command(&self, at: &SurfaceRef, name: Name, args: &str) {
        let channel = ids::CHANNEL;
        let dispatch = Dispatch { label: channel.as_str(), words: &WORDS, flows: self, cases: self, log: &*self.log };
        dispatch.run(at, name, args);
    }

    fn tap(&self, at: &SurfaceRef, on: &MessageRef, action: Option<&ActionId>, token: &str) {
        let (Some(chat_id), Some(message_id)) = (ids::chat_id(&on.surface.area), ids::message_id(&on.id)) else {
            return;
        };
        let data = action.map(|a| a.as_str().to_owned());
        let facts = CallbackFacts { query_id: token.to_owned(), data, chat_id, message_id, thread_id: thread_of(at) };
        self.callback(&facts);
    }
}
