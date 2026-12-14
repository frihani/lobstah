//! The hook event the use case reads.

use lobstah_core::ids::ClaudeSessionId;

/// The parts of a Claude hook event that the use case reads.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct HookEvent {
    /// The `hook_event_name` field.
    pub name: String,
    /// The `session_id` field, `None` when it is absent or not a UUID.
    pub session_id: Option<ClaudeSessionId>,
    /// The prompt text of a `UserPromptSubmit`, already bounded. Never stored or logged.
    pub prompt: Option<String>,
    /// The last reply of a `Stop`, already bounded. Stored for the run offer. Never logged or listed.
    pub reply: Option<String>,
    /// The `source` field of a `SessionStart`: `startup`, `resume`, `compact` or `fork`.
    pub source: Option<String>,
    /// The `session_title` field of a `SessionStart`. Never logged.
    pub session_title: Option<String>,
}

/// The text fields show only their size, so a log or an error message never holds a prompt or a reply.
impl std::fmt::Debug for HookEvent {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let size = |t: &Option<String>| t.as_ref().map(String::len);
        f.debug_struct("HookEvent")
            .field("name", &self.name)
            .field("session_id", &self.session_id)
            .field("prompt_bytes", &size(&self.prompt))
            .field("reply_bytes", &size(&self.reply))
            .field("source", &self.source)
            .field("title_bytes", &size(&self.session_title))
            .finish()
    }
}
