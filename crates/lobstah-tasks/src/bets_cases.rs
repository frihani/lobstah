//! The prediction use cases (PARITY C5): open, update, settle, withdraw and list.
//!
//! Lock order: the one `changing` lock, then the store's own lock. List does not take `changing`.
//! The id check is exact: a bet is found by its full id only.

use crate::bets::{BetError, BetItem, BetRow, Change};
use crate::tasks::Tasks;
use lobstah_core::bet::{self, Calibration, Domain, Forecast, Scored};
use lobstah_core::ids::BetId;

/// What `bet.open` takes.
pub struct NewBet<'a> {
    pub claim: &'a str,
    pub domain: &'a str,
    pub confidence: f64,
    pub resolves: &'a str,
    pub selector: &'a str,
    /// RFC 3339 time, or empty for none.
    pub due_at: &'a str,
}

/// The listed bets and the score of each domain.
#[derive(Clone, Debug, PartialEq)]
pub struct BetList {
    pub items: Vec<BetItem>,
    pub calibrations: Vec<Calibration>,
}

fn invalid(text: &str) -> BetError {
    BetError::Invalid(text.to_owned())
}

fn need_id(id: &str) -> Result<&str, BetError> {
    if id.trim().is_empty() { Err(invalid("no bet id")) } else { Ok(id) }
}

/// The failure of a write that changed nothing. `Done` is never passed here.
fn refused(found: Change, id: &str, tail: &str) -> Result<(), BetError> {
    match found {
        Change::Done => Ok(()),
        Change::NoSuch => Err(BetError::NoSuch(format!("db: no such bet: {id}"))),
        Change::Settled => Err(BetError::Closed(format!("db: that bet is already settled: {id}{tail}"))),
        Change::Withdrawn => Err(BetError::Closed(format!("db: that bet was withdrawn: {id}"))),
    }
}

const SETTLED_TAIL: &str = ", so it counts; withdrawal is for predictions that were never real judgments";

impl Tasks {
    /// Records a prediction. The claim is cleaned of extra space and held to 500 characters.
    /// A selector that names no task still stores the bet, with no task.
    ///
    /// # Errors
    ///
    /// Fails with [`BetError::Invalid`] for an empty or long claim, an unknown domain or a confidence outside 0 to 1.
    pub fn open_bet(&self, new: &NewBet<'_>) -> Result<BetItem, BetError> {
        let claim = bet::collapse(new.claim);
        if claim.is_empty() {
            return Err(invalid("no claim"));
        }
        if claim.chars().count() > bet::MAX_CLAIM_CHARS {
            let max = bet::MAX_CLAIM_CHARS;
            return Err(BetError::Invalid(format!("a claim over {max} characters is too vague to settle later")));
        }
        let domain = Domain::parse(new.domain).ok_or_else(|| {
            let names: Vec<&str> = Domain::ALL.iter().map(|d| d.as_str()).collect();
            BetError::Invalid(format!("unknown domain {:?}, want one of {}", new.domain, names.join(", ")))
        })?;
        if !bet::valid_confidence(new.confidence) {
            return Err(invalid("confidence must sit between 0 and 1; certainty is not a prediction"));
        }
        let _changing = self.guard()?;
        let task_id = if new.selector.trim().is_empty() {
            String::new()
        } else {
            self.get_task(new.selector).map(|t| t.id.to_string()).unwrap_or_default()
        };
        let row = BetRow {
            id: BetId::from_bytes(self.ids.uuid_bytes()).to_string(),
            claim,
            domain: domain.as_str().to_owned(),
            confidence: new.confidence,
            task_id,
            opened_at: self.clock.now(),
            due_at: new.due_at.to_owned(),
            resolved_at: String::new(),
            outcome: None,
            note: String::new(),
            withdrawn_at: String::new(),
            resolves: bet::collapse(new.resolves),
        };
        self.store.insert_bet(&row)?;
        self.bet_item(&row.id)
    }

    /// Revises the confidence of an open bet. A reason is required.
    ///
    /// # Errors
    ///
    /// Fails with [`BetError::Invalid`] for a blank id, a confidence outside 0 to 1 or a blank reason,
    /// [`BetError::NoSuch`] for an unknown id and [`BetError::Closed`] for a settled or withdrawn bet.
    pub fn update_bet(&self, id: &str, confidence: f64, reason: &str) -> Result<BetItem, BetError> {
        let id = need_id(id)?;
        if !bet::valid_confidence(confidence) {
            return Err(invalid("confidence must sit between 0 and 1; certainty is not a forecast"));
        }
        let reason = bet::collapse(reason);
        if reason.is_empty() {
            return Err(invalid("say what moved it; an unexplained revision cannot be told apart from drift"));
        }
        let _changing = self.guard()?;
        let found = self.store.add_forecast(id, confidence, &reason, &self.clock.now())?;
        refused(found, id, "")?;
        self.bet_item(id)
    }

    /// Records how a bet turned out. A bet settles once.
    ///
    /// # Errors
    ///
    /// Fails with [`BetError::Invalid`] for a blank id, [`BetError::NoSuch`] and [`BetError::Closed`].
    pub fn settle_bet(&self, id: &str, held: bool, note: &str) -> Result<BetItem, BetError> {
        let id = need_id(id)?;
        let _changing = self.guard()?;
        let found = self.store.settle_bet(id, held, &bet::collapse(note), &self.clock.now())?;
        refused(found, id, "")?;
        self.bet_item(id)
    }

    /// Takes an open bet back without an outcome. A settled bet counts and cannot be withdrawn.
    ///
    /// # Errors
    ///
    /// Fails with [`BetError::Invalid`] for a blank id, [`BetError::NoSuch`] and [`BetError::Closed`].
    pub fn withdraw_bet(&self, id: &str, reason: &str) -> Result<(), BetError> {
        let id = need_id(id)?;
        let _changing = self.guard()?;
        let found = self.store.withdraw_bet(id, &bet::collapse(reason), &self.clock.now())?;
        refused(found, id, SETTLED_TAIL)
    }

    /// Open bets, and settled ones when `all`, with the path of each and the score of each domain.
    /// The score always covers every settled bet.
    ///
    /// # Errors
    ///
    /// Fails with the store error.
    pub fn list_bets(&self, all: bool) -> Result<BetList, BetError> {
        let items =
            self.store.list_bets(all)?.into_iter().map(|row| self.item_of(row)).collect::<Result<Vec<_>, _>>()?;
        let scored: Vec<BetItem> = if all { items.clone() } else { self.every_bet()? };
        let scored: Vec<Scored> = scored.iter().filter_map(scored_of).collect();
        Ok(BetList { items, calibrations: bet::calibrations(&scored) })
    }

    fn every_bet(&self) -> Result<Vec<BetItem>, BetError> {
        self.store.list_bets(true)?.into_iter().map(|row| self.item_of(row)).collect()
    }

    fn item_of(&self, row: BetRow) -> Result<BetItem, BetError> {
        let forecasts = self.store.bet_forecasts(&row.id)?;
        Ok(BetItem { row, forecasts })
    }

    fn bet_item(&self, id: &str) -> Result<BetItem, BetError> {
        let row = self.store.get_bet(id)?.ok_or_else(|| BetError::NoSuch(format!("db: no such bet: {id}")))?;
        self.item_of(row)
    }
}

/// The scoring input of one bet. A row with a time that cannot be read is left out of the score.
fn scored_of(item: &BetItem) -> Option<Scored> {
    let row = &item.row;
    let domain = Domain::parse(&row.domain)?;
    let opened_at = bet::seconds(&row.opened_at)?;
    let forecasts = item
        .forecasts
        .iter()
        .map(|f| Some(Forecast { confidence: f.confidence, at: bet::seconds(&f.stated_at)? }))
        .collect::<Option<Vec<_>>>()?;
    Some(Scored {
        domain,
        confidence: row.confidence,
        held: row.outcome,
        opened_at,
        resolved_at: bet::seconds(&row.resolved_at),
        forecasts,
    })
}
