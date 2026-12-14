//! The `bet.*` methods.

use super::*;

fn open(s: &State, claim: &str, confidence: f64) -> Value {
    let params = json!({"claim": claim, "domain": "risk", "confidence": confidence, "resolves": "the log"});
    ask(s, "bet.open", &params).result.unwrap()
}

#[test]
fn open_returns_the_view_with_the_opening_forecast() {
    let s = state_with(&["one"]);
    let bet = open(&s, "  it   breaks ", 0.7);
    assert_eq!(
        (bet["claim"].as_str(), bet["domain"].as_str(), bet["resolves"].as_str()),
        (Some("it breaks"), Some("risk"), Some("the log"))
    );
    assert_eq!(bet["forecasts"].as_array().map(Vec::len), Some(1));
    assert!(bet.get("outcome").is_none());
}

#[test]
fn bad_input_maps_to_invalid_request() {
    let s = state_with(&[]);
    for params in [
        json!({"claim": "", "domain": "risk", "confidence": 0.5}),
        json!({"claim": "x", "domain": "luck", "confidence": 0.5}),
        json!({"claim": "x", "domain": "risk", "confidence": 1.0}),
    ] {
        assert_eq!(code(&ask(&s, "bet.open", &params)), Some(ErrorCode::InvalidRequest));
    }
}

#[test]
fn update_then_settle_then_a_second_settle_is_refused() {
    let s = state_with(&[]);
    let id = open(&s, "x", 0.6)["id"].as_str().unwrap().to_owned();
    let up = ask(&s, "bet.update", &json!({"id": id, "confidence": 0.8, "reason": "saw it"})).result.unwrap();
    assert_eq!(up["forecasts"].as_array().map(Vec::len), Some(2));
    let done = ask(&s, "bet.settle", &json!({"id": id, "held": true, "note": "yes"})).result.unwrap();
    assert_eq!(done["outcome"], true);
    let again = ask(&s, "bet.settle", &json!({"id": id, "held": false}));
    assert_eq!(code(&again), Some(ErrorCode::AlreadyResolved));
    let list = ask(&s, "bet.list", &json!({"all": true})).result.unwrap();
    assert_eq!(list["bets"][0]["outcome"], true);
    assert_eq!(list["calibrations"][0]["resolved"], 1);
}

#[test]
fn withdraw_hides_the_bet_and_unknown_ids_are_not_found() {
    let s = state_with(&[]);
    let id = open(&s, "x", 0.6)["id"].as_str().unwrap().to_owned();
    assert!(ask(&s, "bet.withdraw", &json!({"id": id, "reason": "typo"})).error.is_none());
    let list = ask(&s, "bet.list", &json!({"all": true})).result.unwrap();
    assert_eq!(list["bets"].as_array().map(Vec::len), Some(0));
    assert_eq!(code(&ask(&s, "bet.withdraw", &json!({"id": "nope"}))), Some(ErrorCode::TaskNotFound));
    assert_eq!(code(&ask(&s, "bet.nope", &json!({}))), Some(ErrorCode::UnknownMethod));
}
