//! Every ordered pair of token kinds, joined five ways, redacts once and stays redacted.

use super::*;
use alloc::{format, vec, vec::Vec};

/// A kind: its minimal valid text, a 6-byte piece of its body, and whether its prefix needs a soft boundary.
struct Kind {
    text: String,
    piece: String,
    soft: bool,
    id: bool,
}

fn kind(n: usize, soft: bool, build: impl Fn(&str) -> String) -> Kind {
    let piece = format!("QX{n:02}KW");
    Kind { text: build(&piece), piece, soft, id: false }
}

fn id(k: Kind) -> Kind {
    Kind { id: true, ..k }
}

fn kinds() -> Vec<Kind> {
    let pad = |n: usize| "a".repeat(n);
    vec![
        kind(0, false, |p| format!("-----BEGIN PRIVATE KEY-----\n{p}\n-----END PRIVATE KEY-----")),
        Kind {
            text: String::from("-----BEGIN PRIVATE KEY-----"),
            piece: String::from("BEGIN "),
            soft: false,
            id: false,
        },
        kind(2, true, |p| format!("Bearer {p}{}", pad(10))),
        kind(3, false, |p| format!("Authorization: Basic {p}x")),
        kind(4, false, |p| format!("Authorization: {p}ab")),
        id(kind(5, false, |p| format!("AKIA{p}ABCDEFGHIJ"))),
        id(kind(6, true, |p| format!("ASIA{p}ABCDEFGHIJ"))),
        kind(7, false, |p| format!("aws_secret_access_key={p}x")),
        kind(8, false, |p| format!("sk-ant-{p}{}", pad(10))),
        kind(9, true, |p| format!("sk-{p}{}", pad(14))),
        kind(10, false, |p| format!("ghp_{p}{}", pad(10))),
        kind(11, false, |p| format!("xoxb-{p}abcd")),
        kind(12, false, |p| format!("123456789:{p}{}", pad(24))),
        kind(13, true, |p| format!("password={p}x")),
        kind(14, true, |p| format!("https://bob:{p}@host")),
    ]
}

/// Runs that no rule order fixes: a greedy body eats the head of the next token. See "Known gaps" in DESIGN.md.
fn known_gap(a: usize, b: usize, joint: &str) -> bool {
    match (a, b) {
        (2, 3 | 4 | 12 | 14) => matches!(joint, "" | "_" | "-"),
        (3, 4) | (12, 12..=14) => matches!(joint, "" | "_" | "-"),
        (10, 11) => matches!(joint, "" | "_"),
        _ => false,
    }
}

/// An AWS id followed by a word byte is not an id, by design.
fn id_before_word(a: &Kind, once: &str) -> bool {
    a.id && once.starts_with(&a.text) && once.as_bytes().get(a.text.len()).is_some_and(|c| word(*c))
}

#[test]
fn every_ordered_pair_is_idempotent_and_hides_both_bodies() {
    let all = kinds();
    let mut ran = 0; // no-mut: counts the runs
    let mut checked = 0; // no-mut: counts the runs that reached the body checks
    for (ia, a) in all.iter().enumerate() {
        for (ib, b) in all.iter().enumerate() {
            for joint in ["", "_", "-", " ", "\n"] {
                let input = format!("{}{joint}{}", a.text, b.text);
                let once = redact(&input);
                assert_eq!(redact(&once), once, "not idempotent: {input:?}");
                ran += 1;
                // A soft prefix glued behind a letter or digit is outside the boundary rule, by design.
                let glued_soft =
                    b.soft && joint.is_empty() && a.text.bytes().last().is_some_and(|c| c.is_ascii_alphanumeric());
                let gap = known_gap(ia, ib, joint);
                if glued_soft || gap || id_before_word(a, &once) {
                    continue;
                }
                checked += 1;
                assert!(!once.contains(&a.piece), "{} visible: {input:?}", a.piece);
                assert!(!once.contains(&b.piece), "{} visible: {input:?}", b.piece);
            }
        }
    }
    assert_eq!(ran, 15 * 15 * 5);
    // Measured: 1001 runs reach the body checks. A lower count means the skip logic hides runs.
    assert!(checked >= 1001, "only {checked} runs were checked");
}
