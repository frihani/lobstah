use super::*;
use crate::bets::Change;
use lobstah_core::bet::Domain;

impl BetStore for Mem {
    fn insert_bet(&self, bet: &BetRow) -> Result<(), AppError> {
        self.bets.insert_bet(bet)
    }
    fn get_bet(&self, id: &str) -> Result<Option<BetRow>, AppError> {
        self.bets.get_bet(id)
    }
    fn list_bets(&self, all: bool) -> Result<Vec<BetRow>, AppError> {
        self.bets.list_bets(all)
    }
    fn bet_forecasts(&self, id: &str) -> Result<Vec<ForecastRow>, AppError> {
        self.bets.bet_forecasts(id)
    }
    fn settle_bet(&self, id: &str, held: bool, note: &str, now: &str) -> Result<Change, AppError> {
        self.bets.settle_bet(id, held, note, now)
    }
    fn withdraw_bet(&self, id: &str, reason: &str, now: &str) -> Result<Change, AppError> {
        self.bets.withdraw_bet(id, reason, now)
    }
    fn add_forecast(&self, id: &str, confidence: f64, reason: &str, now: &str) -> Result<Change, AppError> {
        self.bets.add_forecast(id, confidence, reason, now)
    }
}

/// A clock the test moves.
struct Moving(Arc<Mutex<String>>);

impl Clock for Moving {
    fn now(&self) -> String {
        self.0.lock().unwrap().clone()
    }
}

fn app() -> (Tasks, Arc<Mutex<String>>) {
    let now = Arc::new(Mutex::new("2026-09-01T00:00:00Z".to_owned()));
    let tasks = Tasks::new(
        Box::new(Mem::default()),
        Box::new(FakeTmux::default()),
        Box::new(Moving(Arc::clone(&now))),
        Box::new(Seq::default()),
        launch(),
    );
    (tasks, now)
}

fn at(now: &Arc<Mutex<String>>, stamp: &str) {
    stamp.clone_into(&mut now.lock().unwrap());
}

fn new<'a>(claim: &'a str, domain: &'a str, confidence: f64) -> NewBet<'a> {
    NewBet { claim, domain, confidence, resolves: "", selector: "", due_at: "" }
}

fn message(e: &BetError) -> String {
    format!("{e}")
}

#[test]
fn open_stores_a_collapsed_claim_a_lowercase_domain_and_the_opening_forecast() {
    let (app, _) = app();
    let made = app.open_bet(&NewBet { resolves: " the  log\ndecides ", ..new("  a  b\n c ", " RISK ", 0.7) }).unwrap();
    assert_eq!((made.row.claim.as_str(), made.row.domain.as_str()), ("a b c", "risk"));
    assert_eq!(made.row.resolves, "the log decides");
    assert_eq!(made.forecasts.len(), 1);
    assert_eq!((made.forecasts[0].confidence, made.forecasts[0].reason.as_str()), (0.7, ""));
    assert_eq!(made.forecasts[0].stated_at, made.row.opened_at);
    assert!(lobstah_core::ids::BetId::parse(&made.row.id).is_ok(), "the id is a UUID: {}", made.row.id);
}

#[test]
fn open_refuses_a_bad_claim_domain_and_confidence_with_the_texts_of_go() {
    let (app, _) = app();
    let err = |claim: &str, domain: &str, c: f64| message(&app.open_bet(&new(claim, domain, c)).unwrap_err());
    assert_eq!(err("  \n ", "risk", 0.5), "no claim");
    assert_eq!(err(&"x".repeat(501), "risk", 0.5), "a claim over 500 characters is too vague to settle later");
    assert_eq!(err("x", "vibes", 0.5), "unknown domain \"vibes\", want one of architecture, effort, risk");
    let certain = "confidence must sit between 0 and 1; certainty is not a prediction";
    assert_eq!(
        (err("x", "risk", 0.0), err("x", "risk", 1.0), err("x", "risk", -0.5)),
        (certain.into(), certain.into(), certain.into())
    );
    assert!(app.list_bets(true).unwrap().items.is_empty(), "nothing was written");
}

#[test]
fn a_claim_of_500_characters_counted_in_runes_is_accepted() {
    let (app, _) = app();
    assert!(app.open_bet(&new(&"\u{e9}".repeat(500), "effort", 0.5)).is_ok());
    assert!(app.open_bet(&new(&format!("{}  {}", "a".repeat(250), "b".repeat(249)), "effort", 0.5)).is_ok());
    assert!(app.open_bet(&new(&"\u{e9}".repeat(501), "effort", 0.5)).is_err());
}

#[test]
fn a_selector_resolves_a_task_and_one_that_does_not_stores_the_bet_without_a_task() {
    let mem = Mem::default();
    let tasks = make(&mem, &FakeTmux::default());
    let id = tasks.create_task(&input("/w/p")).unwrap().task_id;
    let linked = tasks.open_bet(&NewBet { selector: id.as_str(), ..new("x", "risk", 0.5) }).unwrap();
    assert_eq!(linked.row.task_id, id.as_str());
    let lost = tasks.open_bet(&NewBet { selector: "no such task anywhere", ..new("y", "risk", 0.5) }).unwrap();
    assert_eq!(lost.row.task_id, "");
}

#[test]
fn update_needs_a_reason_and_moves_the_standing_confidence() {
    let (app, now) = app();
    let id = app.open_bet(&new("x", "effort", 0.6)).unwrap().row.id;
    let why = "say what moved it; an unexplained revision cannot be told apart from drift";
    assert_eq!(message(&app.update_bet(&id, 0.7, "  \n").unwrap_err()), why);
    assert_eq!(
        message(&app.update_bet(&id, 1.0, "r").unwrap_err()),
        "confidence must sit between 0 and 1; certainty is not a forecast"
    );
    assert_eq!(message(&app.update_bet(" ", 0.7, "r").unwrap_err()), "no bet id");
    at(&now, "2026-09-03T00:00:00Z");
    let moved = app.update_bet(&id, 0.7, " late  index change ").unwrap();
    assert_eq!(moved.row.confidence, 0.7);
    assert_eq!(moved.forecasts.len(), 2);
    assert_eq!(
        (moved.forecasts[1].reason.as_str(), moved.forecasts[1].stated_at.as_str()),
        ("late index change", "2026-09-03T00:00:00Z")
    );
}

#[test]
fn update_of_a_settled_withdrawn_or_unknown_bet_fails_with_the_sentinel_text() {
    let (app, _) = app();
    let done = app.open_bet(&new("a", "risk", 0.5)).unwrap().row.id;
    let gone = app.open_bet(&new("b", "risk", 0.5)).unwrap().row.id;
    app.settle_bet(&done, true, "").unwrap();
    app.withdraw_bet(&gone, "typo").unwrap();
    assert_eq!(
        message(&app.update_bet(&done, 0.9, "r").unwrap_err()),
        format!("db: that bet is already settled: {done}")
    );
    assert_eq!(message(&app.update_bet(&gone, 0.9, "r").unwrap_err()), format!("db: that bet was withdrawn: {gone}"));
    assert_eq!(message(&app.update_bet("nope", 0.9, "r").unwrap_err()), "db: no such bet: nope");
}

#[test]
fn settle_twice_fails_and_the_first_verdict_stays() {
    let (app, now) = app();
    let id = app.open_bet(&new("x", "effort", 0.6)).unwrap().row.id;
    at(&now, "2026-09-08T00:00:00Z");
    let first = app.settle_bet(&id, true, " measured  over a week ").unwrap();
    assert_eq!((first.row.outcome, first.row.note.as_str()), (Some(true), "measured over a week"));
    assert_eq!(first.row.resolved_at, "2026-09-08T00:00:00Z");
    let err = app.settle_bet(&id, false, "changed my mind").unwrap_err();
    assert_eq!(message(&err), format!("db: that bet is already settled: {id}"));
    assert!(matches!(err, BetError::Closed(_)));
    let kept = app.list_bets(true).unwrap().items.remove(0);
    assert_eq!((kept.row.outcome, kept.row.note.as_str()), (Some(true), "measured over a week"));
    assert_eq!(message(&app.settle_bet("nope", true, "").unwrap_err()), "db: no such bet: nope");
    assert_eq!(message(&app.settle_bet("", true, "").unwrap_err()), "no bet id");
}

#[test]
fn withdraw_of_a_settled_bet_fails_and_a_withdrawn_bet_is_not_listed_scored_or_settled() {
    let (app, _) = app();
    let real = app.open_bet(&new("real", "risk", 0.9)).unwrap().row.id;
    let junk = app.open_bet(&new("junk", "risk", 0.9)).unwrap().row.id;
    app.settle_bet(&real, true, "").unwrap();
    let tail = ", so it counts; withdrawal is for predictions that were never real judgments";
    assert_eq!(
        message(&app.withdraw_bet(&real, "second thoughts").unwrap_err()),
        format!("db: that bet is already settled: {real}{tail}")
    );
    app.withdraw_bet(&junk, "was a test").unwrap();
    assert_eq!(message(&app.withdraw_bet(&junk, "").unwrap_err()), format!("db: that bet was withdrawn: {junk}"));
    assert_eq!(message(&app.settle_bet(&junk, true, "").unwrap_err()), format!("db: that bet was withdrawn: {junk}"));
    assert_eq!(message(&app.withdraw_bet("nope", "").unwrap_err()), "db: no such bet: nope");
    let all = app.list_bets(true).unwrap();
    assert_eq!(all.items.len(), 1);
    let risk = all.calibrations.iter().find(|c| c.domain == Domain::Risk).unwrap();
    assert_eq!((risk.resolved, risk.open), (1, 0), "the withdrawn bet is not scored");
    assert!((risk.brier - 0.01).abs() < 1e-9);
}

#[test]
fn list_hides_settled_bets_without_all_and_keeps_the_score() {
    let (app, now) = app();
    let old = app.open_bet(&new("old", "risk", 0.8)).unwrap().row.id;
    at(&now, "2026-09-02T00:00:00Z");
    app.open_bet(&new("new", "risk", 0.5)).unwrap();
    app.settle_bet(&old, false, "").unwrap();
    let open = app.list_bets(false).unwrap();
    assert_eq!(open.items.iter().map(|i| i.row.claim.as_str()).collect::<Vec<_>>(), ["new"]);
    let both = app.list_bets(true).unwrap();
    assert_eq!(both.items.iter().map(|i| i.row.claim.as_str()).collect::<Vec<_>>(), ["new", "old"], "open first");
    assert_eq!(open.calibrations, both.calibrations, "the score covers settled bets either way");
    assert_eq!(open.calibrations[0].resolved, 1);
}
