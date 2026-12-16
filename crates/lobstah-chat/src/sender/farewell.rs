//! The farewell of a deleted task: tell the surface, retitle it, close it.
//! The row holds the place, so the delete of the task does not remove it. A gone surface ends it quietly.
//! A surface that refuses the close, such as a topic in a private chat, is deleted. Nothing here creates a surface.

use lobstah_core::channel::{Outgoing, Title};
use lobstah_delivery::DeliveryError;

use super::surface::{gone_again, settled};
use super::{FAREWELL_TEXT, Fail, OutRow, SendLoop};

impl SendLoop<'_> {
    /// Runs the calls of the row that are not done. `step` counts them: 0 message, 1 retitle, 2 close.
    pub(super) fn farewell(&self, row: &OutRow) -> Result<(), Fail> {
        let to = row.place.as_ref().ok_or(Fail::NoPlace)?;
        if row.step == 0 {
            let said = self.put(to, &Outgoing::new(FAREWELL_TEXT), false, None);
            match said {
                // The message is a courtesy: a surface that refuses it is still retitled and closed.
                Err(DeliveryError::Rejected(_)) => self.note(&format!("farewell {} not said", row.id)),
                other => {
                    other.map(|_| ()).map_err(gone_again)?;
                }
            }
            self.progress(row, 1);
        }
        if row.step <= 1 {
            let title = Title::deleted_within(&row.text, self.channel.limits().max_title);
            settled(self.channel.retitle(to, &title)).map_err(gone_again)?;
            self.progress(row, 2);
        }
        match settled(self.channel.close(to)) {
            // A closed topic keeps its history. Delete only where close is refused.
            Err(DeliveryError::Rejected(_)) => match self.channel.delete(to) {
                Ok(()) | Err(DeliveryError::Gone) => Ok(()),
                Err(e) => Err(Fail::Delivery(e)),
            },
            other => other.map_err(gone_again),
        }
    }

    fn progress(&self, row: &OutRow, step: u32) {
        if self.outbox.set_step(row.id, step).is_err() {
            self.note(&format!("the step of farewell {} was not saved, a call may repeat", row.id));
        }
    }
}
