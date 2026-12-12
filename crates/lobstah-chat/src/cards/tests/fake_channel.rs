//! A channel that records the buttons it clears and rejects a message of another channel.

use std::sync::{Arc, Mutex};

use lobstah_core::channel::icon::Icon;
use lobstah_core::channel::ids::ChannelName;
use lobstah_core::channel::surface::{MessageRef, SurfaceRef};
use lobstah_core::channel::{Outgoing, Title};
use lobstah_delivery::{Channel, CommandSpec, DeliveryError, FileRef, Limits, Outbound, Urgency};

use super::fakes::{lock, name};

/// A channel that records the buttons it clears. It rejects any message of another channel, like a real adapter.
pub(super) struct FakeChannel {
    pub own: ChannelName,
    pub cleared: Mutex<Vec<(String, bool)>>,
    pub fail: bool,
}

impl FakeChannel {
    pub fn new(own: &'static str, fail: bool) -> Arc<Self> {
        Arc::new(Self { own: name(own), cleared: Mutex::new(Vec::new()), fail })
    }
}

fn refused<T>() -> Result<T, DeliveryError> {
    Err(DeliveryError::Rejected("not used".to_owned()))
}

impl Channel for FakeChannel {
    fn name(&self) -> ChannelName {
        self.own.clone()
    }
    fn limits(&self) -> &Limits {
        const LIMITS: Limits = Limits {
            max_text: 100,
            max_title: 10,
            max_caption: 10,
            max_file_bytes: 1,
            max_action_id: 64,
            min_send_gap_ms: 0,
            typing: false,
            state_icon: false,
            command_menu: false,
            edit: false,
            files_in: false,
            files_out: false,
        };
        &LIMITS
    }
    fn open_surface(&self, _: &Title, _: Icon) -> Result<SurfaceRef, DeliveryError> {
        refused()
    }
    fn send(&self, _: &SurfaceRef, _: &Outbound) -> Result<MessageRef, DeliveryError> {
        refused()
    }
    fn edit(&self, _: &MessageRef, _: &Outbound) -> Result<(), DeliveryError> {
        refused()
    }
    fn clear_buttons(&self, at: &MessageRef, urgency: Urgency) -> Result<(), DeliveryError> {
        if at.surface.channel != self.own || self.fail {
            return Err(DeliveryError::Gone);
        }
        lock(&self.cleared).push((at.id.as_str().to_owned(), urgency == Urgency::Quick));
        Ok(())
    }
    fn set_state(&self, _: &SurfaceRef, _: &Title, _: Icon) -> Result<(), DeliveryError> {
        refused()
    }
    fn retitle(&self, _: &SurfaceRef, _: &Title) -> Result<(), DeliveryError> {
        refused()
    }
    fn close(&self, _: &SurfaceRef) -> Result<(), DeliveryError> {
        refused()
    }
    fn reopen(&self, _: &SurfaceRef) -> Result<(), DeliveryError> {
        refused()
    }
    fn typing(&self, _: &SurfaceRef) -> Result<(), DeliveryError> {
        refused()
    }
    fn sync_commands(&self, _: &[CommandSpec]) -> Result<(), DeliveryError> {
        refused()
    }
    fn answer_tap(&self, _: &str, _: &Outgoing) -> Result<(), DeliveryError> {
        refused()
    }
    fn fetch_file(&self, _: &FileRef, _: u64) -> Result<Vec<u8>, DeliveryError> {
        refused()
    }
    fn identity(&self) -> Result<String, DeliveryError> {
        refused()
    }
    fn send_file(
        &self,
        _: &SurfaceRef,
        _: &Outgoing,
        _: &str,
        _: &[u8],
        _: &Outgoing,
    ) -> Result<MessageRef, DeliveryError> {
        refused()
    }
}
