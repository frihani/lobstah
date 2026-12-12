//! The store calls of the card flows. Any `ChannelStore` implements `CardStore`.

use lobstah_core::channel::Outgoing;
use lobstah_core::channel::ids::ChannelName;
use lobstah_core::channel::surface::SurfaceRef;
use lobstah_tasks::{
    AppError, ChannelInteractionEnds, ChannelInteractions, ChannelOutbox, ChannelSurfaces, InteractionRow,
    NewInteraction, Target,
};

/// The keyboard builder of a new card: the stored form of the buttons for the new interaction id.
pub type KeyboardOf<'a> = Box<dyn FnOnce(i64) -> String + 'a>;

pub trait CardStore: Send + Sync {
    /// The surface of the task in the channel. A read fault counts as none.
    fn surface_of(&self, channel: &ChannelName, task_id: &str) -> Option<SurfaceRef>;
    /// Opens a permission interaction and queues its card in one write. Returns the interaction id.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Storage`].
    fn open_permission(
        &self,
        new: &NewInteraction<'_>,
        text: &Outgoing,
        keyboard: KeyboardOf<'_>,
    ) -> Result<i64, AppError>;
    /// Opens a question interaction and queues its card in one write. `payload` is the options JSON and stays local.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Storage`].
    fn open_question(
        &self,
        new: &NewInteraction<'_>,
        payload: &str,
        text: &Outgoing,
        keyboard: KeyboardOf<'_>,
    ) -> Result<i64, AppError>;
    /// Records a question shown in the terminal and queues one note, with no buttons.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Storage`].
    fn note_question(&self, new: &NewInteraction<'_>, text: &Outgoing) -> Result<i64, AppError>;
    /// Opens a plan interaction and queues its card in one write.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Storage`].
    fn open_plan(&self, new: &NewInteraction<'_>, text: &Outgoing, keyboard: KeyboardOf<'_>) -> Result<i64, AppError>;
    /// Records a plan shown in the terminal and queues one note, with no buttons.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Storage`].
    fn note_plan(&self, new: &NewInteraction<'_>, text: &Outgoing) -> Result<i64, AppError>;
    /// The number of stored options of a question row. `None` for another kind, a missing row or no payload.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Storage`].
    fn option_count(&self, id: i64) -> Result<Option<i64>, AppError>;
    /// Resolves a pending question with the option at `index`. An index outside the options loses. True when this call won.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Storage`].
    fn resolve_choice(&self, id: i64, index: i64, by: &str, now_ms: i64) -> Result<bool, AppError>;
    /// Resolves a pending plan with `allow` or `deny`. Any other answer loses. True when this call won.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Storage`].
    fn resolve_plan(&self, id: i64, answer: &str, by: &str, now_ms: i64) -> Result<bool, AppError>;
    /// Records a request shown in the terminal and queues one note, with no buttons.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Storage`].
    fn note_permission(&self, new: &NewInteraction<'_>, text: &Outgoing) -> Result<i64, AppError>;
    /// The interaction of the channel, in any state. A row of another channel is not found.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Storage`].
    fn row(&self, channel: &ChannelName, id: i64) -> Result<Option<InteractionRow>, AppError>;
    /// The chosen option of a resolved question.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Storage`].
    fn choice_of(&self, id: i64) -> Result<Option<i64>, AppError>;
    /// Resolves a pending interaction. True when this call won.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Storage`].
    fn resolve(&self, id: i64, answer: &str, by: &str, now_ms: i64) -> Result<bool, AppError>;
    /// Marks the pending interactions of the channel past their expiry `expired`.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Storage`].
    fn expire(&self, channel: &ChannelName, now_ms: i64) -> Result<usize, AppError>;
    /// The task, session and creation time (ms) of a pending card of the channel.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Storage`].
    fn pending_of(&self, channel: &ChannelName, id: i64) -> Result<Option<(String, String, i64)>, AppError>;
    /// Moves one pending interaction to the terminal. True when this call won.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Storage`].
    fn hand_over(&self, id: i64, now_ms: i64) -> Result<bool, AppError>;
    /// Takes the ended cards of the channel that still show buttons. Each row comes once.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Storage`].
    fn take_ended(&self, channel: &ChannelName, now_ms: i64) -> Result<Vec<InteractionRow>, AppError>;
    /// Queues one plain line for a place.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Storage`].
    fn enqueue_direct(&self, to: &Target, text: &Outgoing, now_ms: i64) -> Result<(), AppError>;
}

impl<T: ChannelSurfaces + ChannelInteractions + ChannelInteractionEnds + ChannelOutbox + Send + Sync> CardStore for T {
    fn surface_of(&self, channel: &ChannelName, task_id: &str) -> Option<SurfaceRef> {
        ChannelSurfaces::surface_thread(self, channel, task_id).ok().flatten()
    }
    fn open_permission(
        &self,
        new: &NewInteraction<'_>,
        text: &Outgoing,
        keyboard: KeyboardOf<'_>,
    ) -> Result<i64, AppError> {
        self.interaction_open_permission(new, text, keyboard)
    }
    fn note_permission(&self, new: &NewInteraction<'_>, text: &Outgoing) -> Result<i64, AppError> {
        self.interaction_note_permission(new, text)
    }
    fn open_question(
        &self,
        new: &NewInteraction<'_>,
        payload: &str,
        text: &Outgoing,
        keyboard: KeyboardOf<'_>,
    ) -> Result<i64, AppError> {
        self.interaction_open_question(new, payload, text, keyboard)
    }
    fn note_question(&self, new: &NewInteraction<'_>, text: &Outgoing) -> Result<i64, AppError> {
        self.interaction_note_question(new, text)
    }
    fn open_plan(&self, new: &NewInteraction<'_>, text: &Outgoing, keyboard: KeyboardOf<'_>) -> Result<i64, AppError> {
        self.interaction_open_plan(new, text, keyboard)
    }
    fn note_plan(&self, new: &NewInteraction<'_>, text: &Outgoing) -> Result<i64, AppError> {
        self.interaction_note_plan(new, text)
    }
    fn option_count(&self, id: i64) -> Result<Option<i64>, AppError> {
        self.interaction_option_count(id)
    }
    fn resolve_choice(&self, id: i64, index: i64, by: &str, now_ms: i64) -> Result<bool, AppError> {
        self.interaction_resolve_choice(id, index, by, now_ms)
    }
    fn resolve_plan(&self, id: i64, answer: &str, by: &str, now_ms: i64) -> Result<bool, AppError> {
        self.interaction_resolve_plan(id, answer, by, now_ms)
    }
    fn row(&self, channel: &ChannelName, id: i64) -> Result<Option<InteractionRow>, AppError> {
        ChannelInteractions::interaction(self, channel, id)
    }
    fn choice_of(&self, id: i64) -> Result<Option<i64>, AppError> {
        self.interaction_choice(id)
    }
    fn resolve(&self, id: i64, answer: &str, by: &str, now_ms: i64) -> Result<bool, AppError> {
        self.interaction_resolve(id, answer, by, now_ms)
    }
    fn expire(&self, channel: &ChannelName, now_ms: i64) -> Result<usize, AppError> {
        self.interaction_expire_due(channel, now_ms)
    }
    fn pending_of(&self, channel: &ChannelName, id: i64) -> Result<Option<(String, String, i64)>, AppError> {
        self.interaction_pending_card(channel, id)
    }
    fn hand_over(&self, id: i64, now_ms: i64) -> Result<bool, AppError> {
        self.interaction_hand_over(id, now_ms)
    }
    fn take_ended(&self, channel: &ChannelName, now_ms: i64) -> Result<Vec<InteractionRow>, AppError> {
        self.interaction_take_ended(channel, now_ms)
    }
    fn enqueue_direct(&self, to: &Target, text: &Outgoing, now_ms: i64) -> Result<(), AppError> {
        self.outbox_enqueue_direct(to, text, now_ms)
    }
}
