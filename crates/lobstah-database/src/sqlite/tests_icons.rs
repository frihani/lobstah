//! The icon sweep query: the SQL wanted code, the closed filter and the limit.

use super::tests_channel_port::{at, tg};
use super::tests_outbox::{open, scratch, task};
use super::*;
use lobstah_tasks::{ChannelSurfaces, IconDue, SurfaceRow};

fn topic(thread_id: i64, closed: bool) -> SurfaceRow {
    SurfaceRow { surface: at(5, thread_id), title: "t".to_owned(), closed, created_at: 1, recreate_ok_at: 0 }
}

#[test]
fn the_icon_sql_and_the_core_rule_agree() {
    use lobstah_core::channel::icon::icon_for;
    use lobstah_core::state::Turn;
    use lobstah_core::task::Lifecycle;
    let s = scratch("icon-agree");
    let (store, id) = open(&s);
    store.save_surface(&id, &topic(7, false), 1).unwrap();
    let turns = [Turn::New, Turn::Working, Turn::Waiting, Turn::Question, Turn::Permission, Turn::Error];
    for l in [Lifecycle::Open, Lifecycle::Done, Lifecycle::Archived] {
        for t in turns {
            let sql = format!("UPDATE tasks SET lifecycle = '{}', turn = '{}'", l.as_str(), t.as_str());
            store.conn.lock().unwrap().execute(&sql, []).unwrap();
            for stored in 0..=6_i64 {
                let set = format!("UPDATE channel_surfaces SET icon = {stored}, closed = 0");
                store.conn.lock().unwrap().execute(&set, []).unwrap();
                let due = !store.icons_due(&tg(), 5).unwrap().is_empty();
                assert_eq!(due, icon_for(l, t).code() != stored, "{l:?} {t:?} {stored}");
                store.conn.lock().unwrap().execute("UPDATE channel_surfaces SET closed = 1", []).unwrap();
                assert_eq!(store.icons_due(&tg(), 5).unwrap(), [], "{l:?} {t:?} {stored} closed");
            }
        }
    }
}

#[test]
fn a_starred_task_wants_the_star_over_every_state_and_unstar_restores_the_rule() {
    use lobstah_core::channel::icon::{Icon, icon_for};
    use lobstah_core::state::Turn;
    use lobstah_core::task::Lifecycle;
    let s = scratch("icon-star");
    let (store, id) = open(&s);
    store.save_surface(&id, &topic(7, false), 1).unwrap();
    let turns = [Turn::New, Turn::Working, Turn::Waiting, Turn::Question, Turn::Permission, Turn::Error];
    for l in [Lifecycle::Open, Lifecycle::Done, Lifecycle::Archived] {
        for t in turns {
            let sql = format!("UPDATE tasks SET lifecycle = '{}', turn = '{}'", l.as_str(), t.as_str());
            store.conn.lock().unwrap().execute(&sql, []).unwrap();
            for stored in 0..=6_i64 {
                let set = format!("UPDATE channel_surfaces SET icon = {stored}, closed = 0");
                store.conn.lock().unwrap().execute(&set, []).unwrap();
                store.conn.lock().unwrap().execute("UPDATE tasks SET starred_at = 'x'", []).unwrap();
                let due = store.icons_due(&tg(), 5).unwrap();
                assert_eq!(!due.is_empty(), stored != 6, "{l:?} {t:?} {stored}");
                assert!(due.iter().all(|d| d.icon == Icon::Star));
                store.conn.lock().unwrap().execute("UPDATE tasks SET starred_at = NULL", []).unwrap();
                let due = store.icons_due(&tg(), 5).unwrap();
                assert_eq!(!due.is_empty(), icon_for(l, t).code() != stored, "{l:?} {t:?} {stored} unstarred");
            }
        }
    }
}

#[test]
fn the_only_due_topic_is_found_past_the_limit_of_rows_that_match() {
    use lobstah_core::channel::icon::Icon;
    let s = scratch("icon-limit");
    let (store, first) = open(&s);
    let mut ids = vec![first]; // no-mut: filled below
    for n in 2..=4_u8 {
        let t = task(n);
        store.insert_provisional(&t).unwrap();
        ids.push(t.id.as_str().to_owned());
    }
    for (i, id) in ids.iter().enumerate() {
        store.save_surface(id, &topic(10 + i64::try_from(i).unwrap(), false), 1).unwrap();
    }
    for id in &ids[..3] {
        store.set_icon(&tg(), id, Icon::Default).unwrap();
    }
    let due = store.icons_due(&tg(), 2).unwrap();
    let want = IconDue { task_id: ids[3].clone(), surface: at(5, 13), icon: Icon::Default, unknown: true };
    assert_eq!(due, [want]);
}
