//! Limits, drops, credentials, marks, alerts and direct replies.

use lobstah_core::channel::Outgoing;
use lobstah_delivery::{ActionId, Button, Card, DeliveryError};

use super::fakes::*;
use crate::sender::{CardSend, MAX_AGE_MS, MAX_ATTEMPTS, OutRow, RowKind};

#[test]
fn the_attempt_limit_and_the_age_limit_drop_a_row_with_one_id_only_log_line() {
    let old = OutRow { attempts: MAX_ATTEMPTS, ..row(1, "A", 1, "SECRET TEXT") };
    let r = drive(Setup { surfaces: vec![("A", 5)], ..setup(vec![old]) });
    assert!(r.sends().is_empty());
    assert_eq!(r.logs, ["fake: row 1 of task A dropped: limit reached"]);
    let s = Setup { start_ms: MAX_AGE_MS + 1, surfaces: vec![("A", 5)], ..setup(vec![row(1, "A", 1, "SECRET TEXT")]) };
    let r = drive(s);
    assert!(r.sends().is_empty());
    assert_eq!(r.queued(), 0);
    assert!(r.logs.iter().all(|l| !l.contains("SECRET")));
}

#[test]
fn a_rejection_drops_the_chunk_and_the_rest_of_its_message_only() {
    let s = Setup {
        script: vec![("send", Err(DeliveryError::Rejected("Bot API code 400".to_owned())))],
        surfaces: vec![("A", 5)],
        ..setup(vec![row(1, "A", 1, "c1"), row(2, "A", 1, "c2"), row(3, "A", 1, "c3"), row(4, "A", 4, "next")])
    };
    let r = drive(s);
    let texts: Vec<String> = r.sends().into_iter().map(|(t, _, _)| t).collect();
    assert_eq!(texts, ["c1", "next"]);
    assert_eq!(r.logs[0], "fake: row 1 of task A dropped: rejected: Bot API code 400");
}

#[test]
fn one_gone_surface_gives_one_new_surface_for_all_waiting_rows() {
    let s = Setup {
        script: vec![gone()],
        surfaces: vec![("A", 5)],
        ..setup(vec![row(1, "A", 1, "m1"), row(2, "A", 2, "m2"), row(3, "A", 3, "m3")])
    };
    let r = drive(s);
    assert_eq!(r.creates(), 1);
    let threads: Vec<i64> = r.sends().into_iter().map(|(_, t, _)| t).collect();
    assert_eq!(threads, [5, 101, 101, 101]);
    assert_eq!(r.store.surface_of("A").unwrap().surface, at(101));
}

#[test]
fn refused_credentials_stop_the_loop_for_good_with_one_log_line() {
    let s = Setup {
        script: vec![("send", Err(DeliveryError::Auth))],
        surfaces: vec![("A", 5), ("B", 6)],
        ..setup(vec![row(1, "A", 1, "x"), row(2, "B", 2, "y")])
    };
    let r = drive(s);
    assert_eq!(r.logs, ["fake: credentials refused by the channel, sending stopped"]);
    assert_eq!(r.sends().len(), 1);
    assert!(r.naps.is_empty());
}

#[test]
fn a_set_stop_flag_makes_no_call() {
    let s = Setup { stopped: true, ..setup(vec![row(1, "A", 1, "x")]) };
    assert!(drive(s).methods().is_empty());
}

#[test]
fn a_failed_mark_leads_to_one_resend_after_a_wait() {
    let s = Setup { surfaces: vec![("A", 5)], mark_failures: 1, ..setup(vec![row(1, "A", 1, "x")]) };
    let r = drive(s);
    assert_eq!(r.sends().len(), 2);
    let t = r.times("send");
    assert!(t[1] - t[0] >= 1000);
    assert_eq!(r.queued(), 0);
}

#[test]
fn only_an_alert_row_is_not_silent() {
    let alert = OutRow { alert: true, ..row(2, "A", 2, "loud") };
    let s = Setup { surfaces: vec![("A", 5)], ..setup(vec![row(1, "A", 1, "quiet"), alert]) };
    let flags: Vec<bool> = drive(s).sends().into_iter().map(|(_, _, silent)| silent).collect();
    assert_eq!(flags, [true, false]);
}

fn direct(card: Option<CardSend>) -> Run {
    let place = Some(at(7));
    let reply = OutRow { place, ..row(1, "", 1, "Run it?") };
    drive(Setup { cards: card.map(|c| (1, c)).into_iter().collect(), ..setup(vec![reply]) })
}

fn yes() -> Card {
    Card { rows: vec![vec![Button { label: Outgoing::new("Yes"), action: ActionId::parse("r:1:0").unwrap() }]] }
}

#[test]
fn a_direct_reply_goes_to_its_place_with_no_surface_and_one_card_is_recorded() {
    let r = direct(Some(CardSend { card_id: 3, card: Some(yes()) }));
    assert_eq!(r.methods(), ["send"]);
    assert_eq!((r.calls[0].thread, r.calls[0].card), (7, true));
    assert_eq!(r.store.card_msgs_len(), 1);
    assert_eq!(r.queued(), 0);
}

#[test]
fn a_card_that_does_not_parse_is_not_recorded_but_an_empty_card_is() {
    let none = direct(Some(CardSend { card_id: 3, card: None }));
    assert_eq!((none.calls[0].card, none.store.card_msgs_len()), (false, 0));
    assert!(none.logs.is_empty());
    let empty = direct(Some(CardSend { card_id: 3, card: Some(Card { rows: Vec::new() }) }));
    assert_eq!((empty.calls[0].card, empty.store.card_msgs_len()), (false, 1));
    assert!(empty.logs.is_empty());
    let plain = direct(None);
    assert_eq!((plain.methods(), plain.store.card_msgs_len()), (vec!["send"], 0));
}

#[test]
fn a_gone_place_drops_a_direct_reply_and_a_row_with_no_place_is_dropped() {
    let place = Some(at(7));
    let reply = OutRow { place, ..row(1, "", 1, "x") };
    let r = drive(Setup { script: vec![gone()], ..setup(vec![reply]) });
    assert_eq!((r.creates(), r.queued()), (0, 0));
    assert_eq!(r.logs, ["fake: row 1 of thread 7 dropped: the surface or message is gone"]);
    let lost = OutRow { kind: RowKind::Message, ..row(1, "", 1, "x") };
    let r = drive(setup(vec![lost]));
    assert!(r.methods().is_empty());
    assert_eq!(r.logs, ["fake: row 1 of no place dropped: no place to send to"]);
}
