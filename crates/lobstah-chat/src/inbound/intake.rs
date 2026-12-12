//! The neutral inbound handler: the allowlist first, then the routing of one event by its kind.
//!
//! It reads `InEvent` only. What is a use case or wire work stays behind `Flows`, which the tool implements.
//! A reply is a fixed line the channel passes in as `Lines`. No log line holds message text: ids and fixed words only.

use lobstah_core::channel::ids::ActionId;
use lobstah_core::channel::passes_to_claude;
use lobstah_core::channel::surface::{MessageRef, SurfaceRef};
use lobstah_core::channel::{Command, Name, parse_command};
use lobstah_delivery::{InEvent, InKind};

use super::{Admit, Allow, EventHandler};

/// The task lookup of a place failed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LookupFailed;

/// The two fixed replies and the one fixed log line the routing itself uses. The channel owns the words.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Lines {
    /// For content the flows cannot use.
    pub unsupported: &'static str,
    /// For slash text no flow owns, in a place that does not pass it to Claude.
    pub unknown: &'static str,
    /// The log line when the task lookup of a place fails. The channel names its own kind of place.
    pub lookup_failed: &'static str,
}

/// What the routing needs from the tool. Each method is one use case or one wire call.
pub trait Flows {
    /// The place is the top level of the area (no thread). Taken from the channel, because only it knows the form.
    fn top_level(&self, at: &SurfaceRef) -> bool;
    /// The id of the task that owns `at`. `Ok(None)` means no task owns it.
    ///
    /// # Errors
    /// Fails when the store lookup fails.
    fn task_at(&self, at: &SurfaceRef) -> Result<Option<String>, LookupFailed>;
    /// The bot name for an `@suffix` check. The channel asks its platform only when the command word has an `@`.
    fn bot_name(&self, text: &str) -> Option<String>;
    /// Queues one fixed line as a reply in `at`.
    fn reply(&self, at: &SurfaceRef, line: &str);
    /// Sends `text` to the task as typed, and answers the refusals in `at`.
    fn send_text(&self, task: &str, text: &str, at: &SurfaceRef);
    /// Makes a task from `text`. With `adopt` the task takes over that existing place.
    fn start_task(&self, text: &str, adopt: Option<&SurfaceRef>);
    /// Runs one known command for a place. The commands are not neutral yet.
    fn run_command(&self, at: &SurfaceRef, name: Name, args: &str);
    /// Routes one tap. `action` is `None` when the button id could not be read: the tap is only answered.
    fn tap(&self, at: &SurfaceRef, on: &MessageRef, action: Option<&ActionId>, token: &str);
}

/// The allowlist and the routing of one channel.
pub struct Intake<'a> {
    /// The channel name. It starts each log line.
    pub label: &'a str,
    /// The allowlist.
    pub allow: Allow,
    /// The fixed replies.
    pub lines: Lines,
    /// The use cases.
    pub flows: &'a dyn Flows,
    /// One id-only line at a time. Never message text.
    pub log: &'a dyn Fn(&str),
}

impl EventHandler for Intake<'_> {
    fn admit(&self, event: &InEvent) -> Admit {
        self.allow.decide(event)
    }

    fn handle(&self, event: &InEvent) {
        self.say(&format!("update {} accepted", event.key));
        let Some(at) = &event.surface else { return };
        match &event.kind {
            InKind::Text { text } => self.text(at, text),
            InKind::Command { name, args } => self.text(at, format!("/{name} {args}").trim_end()),
            InKind::Tap { action, on, token } => self.flows.tap(at, on, Some(action), token),
            InKind::BadTap { on, token } => self.flows.tap(at, on, None, token),
            InKind::Unsupported | InKind::Attachment { .. } => self.flows.reply(at, self.lines.unsupported),
            InKind::Edited | InKind::Ignored => {}
        }
    }
}

impl Intake<'_> {
    fn say(&self, what: &str) {
        (self.log)(&format!("{}: {what}", self.label));
    }

    /// A text: a slash command first, then a new task at the top level, or input for the task of the place.
    fn text(&self, at: &SurfaceRef, text: &str) {
        match parse_command(text, self.flows.bot_name(text).as_deref()) {
            Command::NotACommand => {}
            Command::OtherBot => return,
            Command::Unknown => return self.unknown_slash(at, text),
            Command::Known(name, args) => return self.flows.run_command(at, name, args),
        }
        if self.flows.top_level(at) {
            return self.flows.start_task(text, None);
        }
        match self.flows.task_at(at) {
            Ok(Some(task)) => self.flows.send_text(&task, text, at),
            Ok(None) => self.flows.start_task(text, Some(at)),
            Err(LookupFailed) => self.say(self.lines.lookup_failed),
        }
    }

    /// Slash text with no name Lobstah handles. A task place sends it to Claude, except `/delete` and `/purge`.
    /// The top level and a place with no task get the fixed line and no task.
    fn unknown_slash(&self, at: &SurfaceRef, text: &str) {
        if self.flows.top_level(at) {
            return self.flows.reply(at, self.lines.unknown);
        }
        match self.flows.task_at(at) {
            Ok(Some(task)) if passes_to_claude(text, self.flows.bot_name(text).as_deref()) => {
                self.flows.send_text(&task, text, at);
            }
            Ok(_) => self.flows.reply(at, self.lines.unknown),
            Err(LookupFailed) => self.say(self.lines.lookup_failed),
        }
    }
}
