//! The allowlist on neutral events. Ported from the Telegram `decide` test and the Telegram `classify` table.

use lobstah_core::channel::ids::{AreaId, ChannelName, ThreadId, UserRef};
use lobstah_core::channel::surface::SurfaceRef;
use lobstah_delivery::{InEvent, InKind};

use super::{Admit, Allow};

const USER: i64 = 11;
const AREA: i64 = 22;

pub(super) fn allow(user: i64, area: i64) -> Allow {
    let some = |n: i64| (n != 0).then_some(n);
    Allow { user: some(user).map(UserRef::from_number), area: some(area).map(AreaId::from_number) }
}

pub(super) fn place(area: i64, thread: &str) -> SurfaceRef {
    SurfaceRef {
        channel: ChannelName::from_static("fake"),
        area: AreaId::from_number(area),
        thread: ThreadId::parse(thread).unwrap(),
    }
}

fn event(from: Option<i64>, bot: bool, area: Option<i64>, kind: InKind) -> InEvent {
    InEvent {
        key: "1".to_owned(),
        from: from.map(UserRef::from_number),
        bot,
        surface: area.map(|a| place(a, "0")),
        kind,
        after: None,
    }
}

fn text() -> InKind {
    InKind::Text { text: "x".to_owned() }
}

/// Old `admit_drops_an_unknown_or_foreign_update_and_accepts_the_allowed_sender`: a text maps to `InKind::Text`, a
/// service message to `InKind::Ignored`, both with the sender and the chat as `from` and `surface`.
#[test]
fn admit_drops_a_foreign_sender_and_accepts_the_allowed_one() {
    let a = allow(USER, AREA);
    let got = |e: InEvent| a.decide(&e);
    assert_eq!(got(event(Some(USER), false, Some(AREA), text())), Admit::Accept);
    assert_eq!(got(event(Some(99), false, Some(AREA), text())), Admit::Drop("sender not allowed"));
    assert_eq!(got(event(Some(USER), false, Some(AREA), InKind::Ignored)), Admit::Accept);
    assert_eq!(got(event(Some(99), false, Some(AREA), InKind::Ignored)), Admit::Drop("sender not allowed"));
    let unset = allow(0, AREA).decide(&event(Some(USER), false, Some(AREA), text()));
    assert_eq!(unset, Admit::Drop("user_id or chat_id is not set"));
}

/// The old `classify` table, row by row, in the same order of checks.
#[test]
fn every_kind_passes_the_same_sender_and_area_checks() {
    let a = allow(USER, AREA);
    let tap = || InKind::Tap {
        action: lobstah_core::channel::ids::ActionId::parse("r:1:0").unwrap(),
        on: lobstah_core::channel::surface::MessageRef {
            surface: place(AREA, "0"),
            id: lobstah_core::channel::ids::MessageId::from_number(1),
        },
        token: "q".to_owned(),
    };
    let kinds = [text(), InKind::Unsupported, InKind::Ignored, tap()];
    for kind in kinds {
        let k = |from, bot, area| a.decide(&event(from, bot, area, kind.clone()));
        assert_eq!(k(Some(USER), false, Some(AREA)), Admit::Accept, "{kind:?}");
        assert_eq!(k(Some(12), false, Some(AREA)), Admit::Drop("sender not allowed"), "{kind:?}");
        assert_eq!(k(Some(USER), false, Some(23)), Admit::Drop("chat not allowed"), "{kind:?}");
        assert_eq!(k(Some(USER), false, Some(USER)), Admit::Drop("chat not allowed"), "{kind:?}");
        assert_eq!(k(Some(USER), true, Some(AREA)), Admit::Drop("bot sender"), "{kind:?}");
        assert_eq!(k(None, false, Some(AREA)), Admit::Drop("no sender"), "{kind:?}");
        assert_eq!(k(Some(USER), false, None), Admit::Drop("no chat"), "{kind:?}");
    }
}

#[test]
fn an_edit_and_an_item_with_no_sender_or_place_are_not_handled() {
    let a = allow(USER, AREA);
    let edited = event(Some(USER), false, Some(AREA), InKind::Edited);
    assert_eq!(a.decide(&edited), Admit::Drop("kind not handled"));
    let other = event(None, false, None, InKind::Ignored);
    assert_eq!(a.decide(&other), Admit::Drop("kind not handled"));
    let foreign_edit = event(Some(99), false, Some(AREA), InKind::Edited);
    assert_eq!(a.decide(&foreign_edit), Admit::Drop("kind not handled"));
}

/// A zero id in the config accepts nothing, and the check comes before every other one.
#[test]
fn a_zero_id_admits_nothing() {
    let e = event(Some(0), false, Some(0), text());
    assert_eq!(allow(0, 0).decide(&e), Admit::Drop("user_id or chat_id is not set"));
    let ok = event(Some(USER), false, Some(AREA), text());
    assert_eq!(allow(USER, 0).decide(&ok), Admit::Drop("user_id or chat_id is not set"));
    assert_eq!(allow(0, AREA).decide(&ok), Admit::Drop("user_id or chat_id is not set"));
    let edited = event(Some(USER), false, Some(AREA), InKind::Edited);
    assert_eq!(allow(0, AREA).decide(&edited), Admit::Drop("user_id or chat_id is not set"));
}

#[test]
fn a_negative_group_id_matches_exactly() {
    let e = |area| event(Some(USER), false, Some(area), text());
    assert_eq!(allow(USER, -1_001_234).decide(&e(-1_001_234)), Admit::Accept);
    assert_eq!(allow(USER, -1_001_235).decide(&e(-1_001_234)), Admit::Drop("chat not allowed"));
    assert_eq!(allow(USER, AREA).decide(&e(-1_001_234)), Admit::Drop("chat not allowed"));
}
