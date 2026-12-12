//! The flows that run beside the send loop: the typing sweep, the state icon sweep, the command menu install and the recovery summary.
//!
//! Each works over `&dyn Channel`. Values only one channel has (the place check, the pacing, the fixed lines) are passed in.

mod icon;
mod menu;
mod summary;
mod typing;

#[cfg(test)]
mod fake;

use lobstah_delivery::SurfaceRef;

pub use icon::{IconPace, IconStore, Icons};
pub use menu::install_menu;
pub use summary::{HEAD, Summary, SummaryPort, summary_text, window_start};
pub use typing::{Typing, WorkingStore};

/// True when the channel can use this place. A place it cannot use is skipped before any call.
pub type Usable = fn(&SurfaceRef) -> bool;
