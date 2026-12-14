//! Use cases and the port traits that adapters implement.

mod adopt;
mod attach;
mod bets;
mod bets_cases;
mod bets_memory;
mod channel_store;
mod commands;
mod create;
mod delayed;
mod deliver;
mod errors;
mod esc;
mod firing;
mod folder;
mod history;
mod hook_event;
mod hooks;
mod idle;
mod inputs;
mod interactions;
mod keep;
mod launch;
mod lifecycle;
mod mirror;
mod moveplan;
mod moves;
mod notify;
mod pending_title;
mod star;
mod ports;
mod purge;
mod recover;
mod reminders;
mod search;
mod send;
mod sweep;
mod sync;
mod tasks;
#[cfg(test)]
mod tests;
mod turns;

pub use bets::{BetError, BetItem, BetRow, BetStore, Change, ForecastRow};
pub use bets_cases::{BetList, NewBet};
pub use bets_memory::MemoryBets;
pub use channel_store::{
    CardRow, ChannelCards, ChannelInteractionEnds, ChannelInteractions, ChannelOutbox, ChannelState, ChannelStore,
    ChannelSurfaces, Enqueued, IconDue, InteractionRow, NewInteraction, NewRows, OutboxRow, RowCard, SurfaceRow,
    Target,
};
pub use commands::{DEFAULT_OFFER, MAX_OFFER, REPLIES_KEPT};
pub use create::FirstPrompt;
pub use delayed::{START_SETTLE, STOP_SETTLE, Scheduled};
pub use deliver::Sent;
pub use errors::{AppError, PasteError};
pub use esc::EscOutcome;
pub use firing::{FIRE_BATCH_MAX, FireReport};
pub use folder::FolderPlan;
pub use folder::{Log, MoveCfg};
pub use history::{HISTORY_BUDGET_BYTES, HISTORY_DEFAULT_LIMIT, HISTORY_MAX_LIMIT, History, PANE_LINES, recent_turns};
pub use idle::{
    ActivityStore, ClientProbe, IDLE_BATCH_MAX, IDLE_DEFAULT_SECS, IdleConfig, IdleStopped, MemoryActivity, StoreParts,
    idle_secs,
};
pub use inputs::{DELIVERED_KEPT, InputStore, MarkerRow, MemoryInputs, QueuedInput};
pub use keep::{FolderDisk, Kept, Probe};
pub use launch::{HELP_VERSION, flag_name, owned_advice, owned_flag};
pub use lifecycle::{Closed, Deleted};
pub use moves::{MoveFail, MoveReq, Parents};
pub use notify::{NoNotifier, Notifier, Opened, Outcome};
pub use ports::{
    Attached, Clock, Created, Force, HookEvent, IdSource, Key, LaunchConfig, LiveSession, Moved, NewTask, RuntimeInfo,
    SessionSpec, TaskRecord, TaskStore, Tmux,
};
pub use purge::{Prompted, Purged, eligible};
pub use recover::{RecoverAction, Recovered};
pub use reminders::{MemoryReminders, NewReminder, ReminderError, ReminderItem, ReminderRow, ReminderStore};
pub use search::{
    Delta, DocMeta, DocRows, DocSource, Found, IndexState, Queried, Reindexed, Search, SearchError, SearchStore,
    StoreFail, TURN_BATCH, TurnData, TurnSource,
};
pub use send::RunSource;
pub use sync::SyncReport;
pub use tasks::Tasks;
pub use turns::{MemoryTurns, TURN_TEXT_MAX, TurnRow, TurnState, in_flight};
