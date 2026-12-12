//! The `/recover` command on Telegram: the topic lookup, and the calls into the neutral recover flow of `lobstah-chat`.
//!
//! The list, the card, the tap and every line are neutral, in `cards`. This file holds what is Telegram or wiring.
use lobstah_chat::cards::{NONE_LINE, NOT_NEEDED, RecoverList, RecoverOffered, recover_list};
use lobstah_core::channel::Outgoing;
use lobstah_tasks::{ChannelSurfaces, TaskRecord};
use lobstah_telegram::ids;

use crate::telegram_command::{FAILED, list_title};
use crate::telegram_handler::{GENERAL, Handler, NO_TASK, To};

/// The footer of the list, as the Telegram user reads it.
pub const LIST_FOOT: &str = "Open a task's topic and send /recover to review it.";

/// The text of the list with the Telegram footer.
pub(crate) fn list_text(lines: &[Outgoing], total: usize) -> Outgoing {
    lobstah_chat::cards::list_text(lines, total, LIST_FOOT)
}

/// One redacted line per task, at most the list cap. The title is shaped as in `/tasks`.
pub(crate) fn list_lines(tasks: &[TaskRecord]) -> Vec<Outgoing> {
    let pairs: Vec<(String, String)> = tasks.iter().map(list_pair).collect();
    lobstah_chat::cards::list_lines(&pairs)
}

/// The short id and the shaped title of a task, the one mapping of every recover list.
pub(crate) fn list_pair(t: &TaskRecord) -> (String, String) {
    (t.short_id.to_string(), list_title(&t.title))
}

impl Handler {
    /// `/recover`: the list in General, the card or a plain line in a task topic.
    pub(crate) fn recover_command(&self, thread: Option<i64>, unlinked: bool) {
        let to = To::Thread(thread.unwrap_or(GENERAL));
        match thread {
            Some(thread) if !unlinked => self.recover_card(&to, thread),
            _ => self.recover_list(&to),
        }
    }

    fn recover_list(&self, to: &To<'_>) {
        match recover_list(self, LIST_FOOT) {
            RecoverList::Failed => self.say(to, FAILED),
            RecoverList::Empty => self.say(to, NONE_LINE),
            RecoverList::Text(text) => self.say_redacted(to, &text),
        }
    }

    pub(crate) fn recover_card(&self, to: &To<'_>, thread: i64) {
        let at = ids::surface(self.chat_id, thread);
        let id = match self.store.task_of_thread(&at) {
            Ok(Some(id)) => id,
            Ok(None) => return self.say(to, NO_TASK),
            Err(_) => return (self.log)("telegram: the topic lookup failed"),
        };
        match self.menu().offer_recover(self, &at, &id) {
            RecoverOffered::Queued => {}
            RecoverOffered::NotNeeded => self.say(to, NOT_NEEDED),
            RecoverOffered::Failed => self.say(to, FAILED),
        }
    }
}

#[cfg(test)]
mod tests {
    use lobstah_chat::cards::recover_keyboard;

    use super::*;
    use crate::telegram_permission::side::Telegram;

    #[test]
    fn the_recover_buttons_keep_their_callback_data_and_labels_byte_for_byte() {
        let text = recover_keyboard(&Telegram, 4);
        let parsed = lobstah_telegram::parse_keyboard(&text).unwrap();
        let got: Vec<(&str, &str)> =
            parsed.iter().flatten().map(|b| (b.text.as_str(), b.callback_data.as_str())).collect();
        assert_eq!(got, [("Recover & Continue", "c:4:0"), ("Leave Paused", "c:4:1"), ("Mark Done", "c:4:2")]);
        let old = lobstah_telegram::keyboard_json(&[
            lobstah_telegram::Button { text: "Recover & Continue".into(), callback_data: "c:4:0".into() },
            lobstah_telegram::Button { text: "Leave Paused".into(), callback_data: "c:4:1".into() },
            lobstah_telegram::Button { text: "Mark Done".into(), callback_data: "c:4:2".into() },
        ]);
        assert_eq!(text, old, "the stored keyboard is the one the tool stored before");
    }

    fn task(n: u8, title: &str) -> TaskRecord {
        use lobstah_core::ids::{ClaudeSessionId, SessionName, TaskId};
        use lobstah_core::state::{Recovery, Runtime, Turn};
        use lobstah_core::task::Lifecycle;
        let id = TaskId::from_bytes([n; 16]);
        TaskRecord {
            short_id: id.short_id(),
            tmux_session: SessionName::parse(&format!("lb-{}", id.short_id())).unwrap(),
            id,
            title: title.to_owned(),
            slug: "s".to_owned(),
            origin: "desktop".to_owned(),
            cwd: "/w".to_owned(),
            lifecycle: Lifecycle::Open,
            runtime: Runtime::Starting,
            turn: Turn::New,
            runtime_id: None,
            claude_session_id: ClaudeSessionId::parse("00000000-0000-4000-8000-000000000011").unwrap(),
            created_at: "a".to_owned(),
            updated_at: "a".to_owned(),
            completed_at: None,
            recovery: Recovery::InterruptedWork,
            claude_started: false,
            launch_args: Vec::new(),
        }
    }

    #[test]
    fn the_list_lines_shape_each_title_as_the_task_list_does() {
        assert_eq!(list_lines(&[]).len(), 0);
        let long = task(1, &"x".repeat(60));
        let secret = task(2, &format!("{} ghp_{}", "f".repeat(29), "aB3dE6gH9jK2mN5pQ8sT1vW4yZ7bC0eF3hJ6"));
        let lines = list_lines(&[long.clone(), secret.clone()]);
        let got: Vec<&str> = lines.iter().map(Outgoing::as_str).collect();
        let want = [
            format!("{}  {}", long.short_id, "x".repeat(40)),
            format!("{}  {}", secret.short_id, list_title(&secret.title)),
        ];
        assert_eq!(got, want);
        assert!(!got[1].contains("ghp") && got[1].contains("redacted"), "{}", got[1]);
        assert_eq!(list_pair(&long), (long.short_id.to_string(), "x".repeat(40)));
        let one = [Outgoing::new("a1  title")];
        assert_eq!(
            list_text(&one, 1).as_str(),
            "1 task(s) need recovery:\na1  title\nOpen a task's topic and send /recover to review it."
        );
    }

    #[test]
    fn the_list_footer_is_plain_and_short() {
        let line = LIST_FOOT;
        assert!(!line.contains('\u{2014}') && !line.contains('\u{b7}'), "{line}");
        assert!(line.split(['.', ':']).all(|s| s.split_whitespace().count() <= 20), "{line}");
    }
}
