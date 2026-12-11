//! Surface calls of the send loop: create, replace a gone surface, rename, close and reopen.
//!
//! A gone surface is replaced at most once per attempt. A replacement is trusted only after a send, a retitle, a close
//! or a reopen is confirmed, and then not before `RECREATE_GAP_MS` after it was created. A first surface is trusted at
//! once. A surface-state trigger may replace an untrusted replacement once more after that gap. Text never does.

use lobstah_core::channel::{DONE_PREFIX, Outgoing, Phase, Title};
use lobstah_delivery::{Card, DeliveryError, Icon, MessageRef, Outbound, SurfaceRef};
use lobstah_tasks::SurfaceRow;

use super::{Fail, OutRow, RECREATE_GAP_MS, SendLoop};

/// A call that asks for the state the surface has is done.
pub(super) fn settled(r: Result<(), DeliveryError>) -> Result<(), DeliveryError> {
    match r {
        Err(DeliveryError::Unchanged) => Ok(()),
        other => other,
    }
}

/// A gone surface after one was made in this attempt means: stop, make nothing more.
pub(super) fn gone_again(e: DeliveryError) -> Fail {
    if e == DeliveryError::Gone { Fail::Gone } else { Fail::Delivery(e) }
}

/// Whether a surface is the first of its task or a replacement.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Born {
    First,
    Replacement,
}

impl SendLoop<'_> {
    /// A title cut to the limit of this channel.
    fn title(&self, raw: &str, phase: Phase) -> Title {
        Title::within(raw, phase, self.channel.limits().max_title)
    }

    /// Sends one message, as one call. The channel rejects text over its limit and the row drops.
    pub(super) fn put(
        &self,
        to: &SurfaceRef,
        text: &Outgoing,
        alert: bool,
        card: Option<&Card>,
    ) -> Result<Option<MessageRef>, DeliveryError> {
        let out = Outbound { text: text.clone(), card: card.cloned(), alert };
        self.channel.send(to, &out).map(Some)
    }

    /// A reply that has no task: it goes to the place the row holds.
    fn send_direct(&self, row: &OutRow) -> Result<(), Fail> {
        let to = row.place.as_ref().ok_or(Fail::NoPlace)?;
        let text = Outgoing::new(&row.text);
        let Some(found) = self.outbox.card_of(row.id).map_err(|_| Fail::Store)? else {
            self.put(to, &text, row.alert, None)?;
            return Ok(());
        };
        if found.card.is_none() {
            self.note(&format!("row {} has buttons that do not parse, sent without them", row.id));
            self.put(to, &text, row.alert, None)?;
            return Ok(());
        }
        if let Some(message) = self.put(to, &text, row.alert, found.card.as_ref())?
            && self.outbox.card_sent(found.card_id, &message).is_err()
        {
            self.note(&format!("card {} message id not saved", found.card_id));
        }
        Ok(())
    }

    pub(super) fn send_text(&self, row: &OutRow) -> Result<(), Fail> {
        if row.task_id.is_empty() {
            return self.send_direct(row);
        }
        let task = row.task_id.as_str();
        let text = Outgoing::new(&row.text);
        let (found, made) = match self.surfaces.surface(task).map_err(|_| Fail::Store)? {
            Some(s) => (s, false),
            None => {
                let (title, phase) = self.surfaces.task_title(task).map_err(|_| Fail::Store)?.ok_or(Fail::Missing)?;
                (self.create(task, &self.title(&title, phase), Born::First)?, true)
            }
        };
        let used = match self.put(&found.surface, &text, row.alert, None) {
            Err(DeliveryError::Gone) => {
                if made {
                    return Err(Fail::Gone);
                }
                let fresh = self.recreate(task, &found, &self.title(&found.title, Phase::Active), false)?;
                if found.closed && self.channel.close(&fresh.surface).is_ok() {
                    self.surfaces.set_closed(task, true).map_err(|_| Fail::Store)?;
                }
                self.put(&fresh.surface, &text, row.alert, None).map_err(gone_again)?;
                fresh
            }
            other => {
                other.map_err(Fail::from)?;
                found
            }
        };
        self.confirm(task, &used);
        Ok(())
    }

    fn create(&self, task: &str, title: &Title, born: Born) -> Result<SurfaceRow, Fail> {
        if !self.state.may_create(task, self.rest.now_ms()) {
            return Err(Fail::Wait);
        }
        let at = self.channel.open_surface(title, Icon::Default)?;
        self.state.note_create(task, self.rest.now_ms());
        let row = SurfaceRow {
            surface: at,
            title: title.as_str().to_owned(),
            closed: false,
            created_at: self.rest.now_ms(),
            recreate_ok_at: if born == Born::First { 0 } else { -1 },
        };
        self.surfaces.save_surface(task, &row).map_err(|_| Fail::Store)?;
        self.state.note_saved(task);
        Ok(row)
    }

    /// One new surface for a gone one, or `Fail::NoReplace` when the rule refuses. A trusted surface needs its time to
    /// pass. An untrusted replacement is replaced only by a surface-state `trigger`, and only 60 s after it was made.
    fn recreate(&self, task: &str, old: &SurfaceRow, title: &Title, trigger: bool) -> Result<SurfaceRow, Fail> {
        let now = self.rest.now_ms();
        let ok_at = old.recreate_ok_at;
        let allowed =
            if ok_at >= 0 { now >= ok_at } else { trigger && now >= old.created_at.saturating_add(RECREATE_GAP_MS) };
        if !allowed {
            return Err(Fail::NoReplace);
        }
        self.create(task, title, Born::Replacement)
    }

    /// A send or a retitle to the surface worked: a replacement may now be replaced once the gap has passed.
    fn confirm(&self, task: &str, surface: &SurfaceRow) {
        if surface.recreate_ok_at >= 0 {
            return;
        }
        let at = surface.created_at.saturating_add(RECREATE_GAP_MS);
        if self.surfaces.set_recreate_ok_at(task, at).is_err() {
            self.note(&format!("the confirm of the surface of task {task} was not saved"));
        }
    }

    fn flip(&self, at: &SurfaceRef, close: bool) -> Result<(), DeliveryError> {
        settled(if close { self.channel.close(at) } else { self.channel.reopen(at) })
    }

    /// Says in a new surface that it replaces a gone one. A failure only logs the task id.
    fn announce(&self, task: &str, surface: &SurfaceRow) {
        match self.put(&surface.surface, &Outgoing::new(self.replaced_notice), false, None) {
            Ok(_) => self.confirm(task, surface),
            Err(_) => self.note(&format!("the new surface of task {task} was not told why")),
        }
    }

    /// Creates, renames, closes or reopens the surface so it matches the row. Each store write follows the reply.
    pub(super) fn sync_surface(&self, row: &OutRow, phase: Phase) -> Result<(), Fail> {
        let task = row.task_id.as_str();
        let want = self.title(&row.text, phase);
        // no-mut: replaced after a gone-surface replacement
        let (mut cur, mut made) = match self.surfaces.surface(task).map_err(|_| Fail::Store)? {
            Some(s) => (s, false),
            None => (self.create(task, &want, Born::First)?, true),
        };
        if cur.title != want.as_str() {
            match settled(self.channel.retitle(&cur.surface, &want)) {
                Ok(()) => {
                    self.surfaces.set_title(task, want.as_str()).map_err(|_| Fail::Store)?;
                    want.as_str().clone_into(&mut cur.title);
                    self.confirm(task, &cur);
                }
                Err(DeliveryError::Gone) => {
                    if made {
                        return Err(Fail::Gone);
                    }
                    // A reopen drops the tick or the closed flag, so the retitle comes first and the flip is skipped.
                    let reopen =
                        !phase.closed() && (cur.closed || (cur.title.starts_with(DONE_PREFIX) && !phase.has_tick()));
                    cur = self.recreate(task, &cur, &want, true)?;
                    made = true;
                    if reopen {
                        self.announce(task, &cur);
                    }
                }
                Err(e) => return Err(e.into()),
            }
        }
        if cur.closed != phase.closed() {
            match self.flip(&cur.surface, phase.closed()) {
                Ok(()) => self.confirm(task, &cur),
                Err(DeliveryError::Gone) => {
                    if made {
                        return Err(Fail::Gone);
                    }
                    let fresh = self.recreate(task, &cur, &want, true)?;
                    if phase.closed() {
                        self.flip(&fresh.surface, true).map_err(gone_again)?;
                    } else {
                        self.announce(task, &fresh);
                    }
                }
                Err(e) => return Err(e.into()),
            }
            self.surfaces.set_closed(task, phase.closed()).map_err(|_| Fail::Store)?;
        }
        Ok(())
    }
}
