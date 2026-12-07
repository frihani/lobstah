//! Tests of the redactor.

use super::*;
use alloc::{format, vec, vec::Vec};

#[test]
fn each_class_is_removed_and_the_context_stays() {
    let cases = [
        ("use Bearer abcdefghijklmnopqrst1234 now", "use Bearer [redacted] now"),
        ("Authorization: Basic dXNlcjpwYXNzd29yZA==", "Authorization: Basic [redacted]"),
        ("key AKIAABCDEFGHIJKLMNOP end", "key [redacted] end"),
        ("aws_secret_access_key = wJalrXUtnFEMI/K7MDENG", "aws_secret_access_key = [redacted]"),
        ("x sk-ant-abcdefghijklmnop1234 y", "x [redacted] y"),
        ("x sk-abcdefghijklmnopqrstuvwx y", "x [redacted] y"),
        ("t ghp_abcdefghijklmnop1234 z", "t [redacted] z"),
        ("t xoxb-1234567890-abc z", "t [redacted] z"),
        ("bot 1234567890:ABCDEFGHIJKLMNOPQRSTUVWXYZabcdef/getMe", "bot [redacted]/getMe"),
        ("password = \"hunter22\" ok", "password = \"[redacted]\" ok"),
        ("api_key: abcd1234", "api_key: [redacted]"),
        ("git clone https://bob:s3cret@host/x", "git clone https://bob:[redacted]@host/x"),
    ];
    for (input, want) in cases {
        assert_eq!(redact(input), want, "{input}");
    }
}

#[test]
fn a_private_key_block_goes_whole() {
    let text = "a\n-----BEGIN RSA PRIVATE KEY-----\nMIIB\nzz\n-----END RSA PRIVATE KEY-----\nb";
    assert_eq!(redact(text), "a\n[redacted]\nb");
    assert_eq!(redact("x -----BEGIN PRIVATE KEY----- y"), "x [redacted] y");
}

#[test]
fn plain_text_and_non_ascii_pass_unchanged() {
    for text in ["", "Fix the login bug.", "naïve café 日本語 password", "short Bearer abc", "sk-short"] {
        assert_eq!(redact(text), text);
    }
    assert_eq!(redact("pwd=日本語日本語 é"), "pwd=[redacted] é");
}

fn join(parts: &[&str]) -> String {
    parts.concat()
}

/// A row of the rule table: the head, the part of it that stays, the body minimum, and the boundary rule.
struct Row {
    head: String,
    keep: &'static str,
    min: usize,
    edge: Edge,
    fixed: bool,
}

#[derive(Clone, Copy, PartialEq)]
enum Edge {
    Anywhere,
    Soft,
}

fn row(head: String, keep: &'static str, min: usize, edge: Edge, fixed: bool) -> Row {
    Row { head, keep, min, edge, fixed }
}

fn rows() -> Vec<Row> {
    let mut rows = Vec::new(); // no-mut: filled row by row
    for p in ["gh", "gh", "gh", "gh", "gh"].iter().zip(["p_", "o_", "u_", "s_", "r_"]) {
        rows.push(row(join(&[p.0, p.1]), "", 16, Edge::Anywhere, false));
    }
    rows.push(row(join(&["github", "_pat_"]), "", 16, Edge::Anywhere, false));
    rows.push(row(join(&["sk-", "ant-"]), "", 16, Edge::Anywhere, false));
    for kind in ["b", "p", "a", "r", "s", "o"] {
        rows.push(row(join(&["xo", "x", kind, "-"]), "", 10, Edge::Anywhere, false));
    }
    for id in ["AK", "AS", "AB", "AC"].iter().zip(["IA", "IA", "IA", "CA"]) {
        rows.push(row(join(&[id.0, id.1]), "", 16, if *id.0 == "AK" { Edge::Anywhere } else { Edge::Soft }, true));
    }
    rows.push(row(String::from("sk-"), "", 20, Edge::Soft, false));
    rows.push(row(String::from("bearer "), "bearer ", 16, Edge::Soft, false));
    rows.push(row(String::from("password="), "password=", 4, Edge::Soft, false));
    rows
}

const BEFORE: [&str; 11] = ["", "_", "-", "a", "7", " ", "=", ":", "\"", "'", "("];

#[test]
fn the_rule_table_holds_in_every_context() {
    for r in rows() {
        let mut bodies = vec![(r.min, true), (r.min - 1, false)]; // no-mut: a long body is pushed below
        if !r.fixed {
            bodies.push((r.min + 30, true));
        }
        for pre in BEFORE {
            let blocked = r.edge == Edge::Soft && (pre == "a" || pre == "7");
            for (len, hit) in &bodies {
                let body: String = core::iter::repeat_n('Q', *len).collect();
                let input = format!("{pre}{}{body} and more", r.head);
                let want =
                    if *hit && !blocked { format!("{pre}{}{PLACEHOLDER} and more", r.keep) } else { input.clone() };
                let got = redact(&input);
                assert_eq!(got, want, "{input}");
                assert_eq!(redact(&got), got, "idempotent: {input}");
            }
        }
    }
}

#[test]
fn a_glued_token_loses_only_its_own_span() {
    let ghp = join(&["gh", "p_"]);
    let body = "aB3dE6gH9jK2mN5pQ8sT1vW4yZ7bC0eF3hJ6";
    assert_eq!(redact(&format!("token_{ghp}{body}")), "token_[redacted]");
    assert_eq!(redact(&format!("x{ghp}{body}.")), "x[redacted].");
    assert_eq!(redact(&format!("MYKEY_{}abcdefghijklmnop1234", join(&["sk-", "ant-"]))), "MYKEY_[redacted]");
    assert_eq!(redact(&format!("abc{}1234567890-abc", join(&["xo", "xb-"]))), "abc[redacted]");
    assert_eq!(redact("MY_sk-abcdefghijklmnopqrstuvwx"), "MY_[redacted]");
    assert_eq!(redact("x_password=hunter22 ok"), "x_password=[redacted] ok");
    assert_eq!(redact("auth-bearer abcdefghijklmnopqrst1234"), "auth-bearer [redacted]");
}

#[test]
fn a_token_cut_at_the_end_of_the_text_is_removed_even_when_short() {
    for head in ["gh", "gh", "gh", "gh", "gh"].iter().zip(["p_", "o_", "u_", "s_", "r_"]) {
        let p = join(&[head.0, head.1]);
        assert_eq!(redact(&format!("fix {p}a")), "fix [redacted]", "{p}");
        assert_eq!(redact(&format!("fix {p}abc  ")), "fix [redacted]  ", "{p}");
        assert_eq!(redact(&format!("fix {p}")), format!("fix {p}"), "no body: {p}");
        assert_eq!(redact(&format!("fix {p}ab and more words")), format!("fix {p}ab and more words"), "{p}");
    }
    assert_eq!(redact(&format!("a {}Qx", join(&["github", "_pat_"]))), "a [redacted]");
    assert_eq!(redact(&format!("a {}Q", join(&["sk-", "ant-"]))), "a [redacted]");
    assert_eq!(redact(&format!("a {}Q", join(&["xo", "xb-"]))), "a [redacted]");
    assert_eq!(redact(&format!("a {}QQQ", join(&["AK", "IA"]))), "a [redacted]");
    assert_eq!(redact("a sk-abc"), "a sk-abc");
    assert_eq!(redact("a password=ab"), "a password=ab");
}

#[test]
fn a_token_next_to_multibyte_text_is_removed_without_a_panic() {
    let p = join(&["gh", "p_"]);
    let body = "Q".repeat(20);
    assert_eq!(redact(&format!("é{p}{body}é")), "é[redacted]é");
    assert_eq!(redact(&format!("😀{p}{body}😀")), "😀[redacted]😀");
    assert_eq!(redact(&format!("café {p}Q")), "café [redacted]");
    assert_eq!(redact("日本語_sk-abcdefghijklmnopqrstuvwx 日本語"), "日本語_[redacted] 日本語");
}

#[test]
fn ordinary_text_is_not_hit() {
    let texts = [
        "the bearer of news",
        "Bearer of bad news arrived today",
        "disk-space is low on this host",
        "ask-me-anything sessions",
        "risk-assessment-of-the-long-hyphenated-words-here",
        "task-12345678901234567890",
        "ghp is a word and so is akia",
        "Akia and akia and ghp_",
        "deadbeefdeadbeefdeadbeefdeadbeef",
        "123e4567-e89b-12d3-a456-426614174000",
        "/home/user/code/lobstah/crates/lobstah-core/src/redact.rs",
        "8734973a1b2c3d4e5f60718293a4b5c6d7e8f901",
        "workspace 3:web output HDMI-1 floating",
        "see https://example.com/path/to/page?q=1#top",
        "keypass and passwordless login",
    ];
    for text in texts {
        assert_eq!(redact(text), text, "{text}");
    }
}

fn fake(parts: &[&str]) -> String {
    parts.concat()
}

#[test]
fn an_enclosing_secret_is_taken_whole() {
    let g = fake(&["ghp_", &"a".repeat(20)]);
    let cases = [
        (fake(&["123456789:AAEh", "ghp_", &"a".repeat(30)]), String::from("[redacted]")),
        (fake(&["password=abc", &g, "xyz"]), String::from("password=[redacted]")),
        (fake(&["Authorization: Bearer abc_", &g]), String::from("Authorization: Bearer [redacted]")),
        (fake(&["aws_secret_access_key=abc", &g, "xyz"]), String::from("aws_secret_access_key=[redacted]")),
        (fake(&["https://bob:abc", &g, "xyz@host/x"]), String::from("https://bob:[redacted]@host/x")),
        (fake(&["sk-abcdefghij", &g]), String::from("[redacted]")),
        (fake(&["sk-ant-abc", &g]), String::from("[redacted]")),
    ];
    for (input, want) in cases {
        assert_eq!(redact(&input), want);
    }
}

fn ids(n: usize) -> String {
    (0..n).map(|k| format!("AKIA{k:016}")).collect::<Vec<_>>().concat()
}

#[test]
fn glued_aws_ids_go_in_one_redact_and_stay_stable() {
    for n in [3, 10, 200] {
        let once = redact(&ids(n));
        assert!(!once.contains("AKIA"), "{n} ids: {once}");
        assert_eq!(once, PLACEHOLDER);
        assert_eq!(redact(&once), once);
    }
    assert_eq!(redact(&format!("k {} end", ids(5))), "k [redacted] end");
}

#[test]
fn a_64_kib_chain_of_glued_ids_is_fully_redacted() {
    let text = ids(65536 / 20);
    let once = redact(&text);
    assert!(!once.contains("AKIA"));
    assert_eq!(redact(&once), once);
}

#[test]
fn a_64_kib_text_with_no_valid_id_is_unchanged() {
    let repeated = format!("{}x", "AKIA".repeat(16384));
    assert_eq!(redact(&repeated), repeated);
    let capitals = "Q".repeat(65536);
    assert_eq!(redact(&capitals), capitals);
    let tail = format!("{}x", ids(5));
    assert_eq!(redact(&tail), tail);
}
