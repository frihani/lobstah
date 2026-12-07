//! Removes likely secrets from text before it is written to a task folder.
//!
//! Pure and hand written, with no regex. It follows the rules of the Go `redact.String`: private key
//! blocks, bearer tokens, authorization headers, AWS ids and secrets, `sk-` keys, GitHub and Slack tokens,
//! Telegram bot tokens, password assignments and credentials in URLs. It is a safety net, not a guarantee.

use alloc::string::String;
use alloc::vec::Vec;

/// What replaces a removed value.
pub const PLACEHOLDER: &str = "[redacted]";

/// Returns the byte range to replace for a match that starts at `i`.
type Rule = fn(&[u8], usize) -> Option<(usize, usize)>;

fn at(b: &[u8], i: usize) -> u8 {
    b.get(i).copied().unwrap_or(0)
}

fn word(c: u8) -> bool {
    c.is_ascii_alphanumeric() || c == b'_'
}

/// The relaxed boundary of the short or common prefixes: only a letter or a digit before `i` blocks a match.
/// `_` and `-` before `i` do not, so `MY_sk-...` and `x_password=...` are caught but `task-...` is not.
fn soft_boundary(b: &[u8], i: usize) -> bool {
    i == 0 || !at(b, i - 1).is_ascii_alphanumeric()
}

/// True when only whitespace follows `i`: the text ends there, as when a length limit cut a token.
fn blank_to_end(b: &[u8], i: usize) -> bool {
    b.get(i..).is_none_or(|s| s.iter().all(u8::is_ascii_whitespace))
}

fn starts_ci(b: &[u8], i: usize, text: &str) -> bool {
    text.bytes().enumerate().all(|(k, t)| at(b, i + k).eq_ignore_ascii_case(&t)) && i + text.len() <= b.len()
}

fn starts(b: &[u8], i: usize, text: &str) -> bool {
    text.bytes().enumerate().all(|(k, t)| at(b, i + k) == t) && i + text.len() <= b.len()
}

/// The end of the run of bytes that pass `ok`, starting at `i`, when the run is at least `min` long.
fn run(b: &[u8], i: usize, min: usize, ok: impl Fn(u8) -> bool) -> Option<usize> {
    let len = b.get(i..)?.iter().take_while(|c| ok(**c)).count();
    (len >= min).then_some(i + len)
}

fn skip_ws(b: &[u8], i: usize) -> usize {
    i + b.get(i..).map_or(0, |s| s.iter().take_while(|c| c.is_ascii_whitespace()).count())
}

fn token_char(c: u8) -> bool {
    c.is_ascii_alphanumeric() || b"._~+/=-".contains(&c)
}

fn dash_word(c: u8) -> bool {
    c.is_ascii_alphanumeric() || c == b'_' || c == b'-'
}

fn private_block(b: &[u8], i: usize) -> Option<(usize, usize)> {
    if !starts(b, i, "-----BEGIN") {
        return None;
    }
    let tail = b.get(i..)?;
    let key = tail.windows(16).position(|w| w == b"PRIVATE KEY-----")?;
    // The label between BEGIN and PRIVATE KEY holds only capitals and spaces.
    let label = tail.get(10..key)?;
    if !label.iter().all(|c| c.is_ascii_uppercase() || *c == b' ') {
        return None;
    }
    let end_mark = tail.get(key + 16..)?.windows(9).position(|w| w == b"-----END ")?;
    let after = key + 16 + end_mark + 9;
    let close = tail.get(after..)?.windows(16).position(|w| w == b"PRIVATE KEY-----")?;
    Some((i, i + after + close + 16))
}

fn private_marker(b: &[u8], i: usize) -> Option<(usize, usize)> {
    if !starts_ci(b, i, "-----BEGIN") {
        return None;
    }
    let tail = b.get(i + 10..)?;
    let label = tail.iter().take_while(|c| c.is_ascii_alphabetic() || **c == b' ').count();
    let rest = tail.get(label..)?;
    let end = i + 10 + label + 5;
    (label >= 11 && starts_ci(b, i + 10 + label - 11, "PRIVATE KEY") && rest.starts_with(b"-----")).then_some((i, end))
}

fn bearer(b: &[u8], i: usize) -> Option<(usize, usize)> {
    if !soft_boundary(b, i) || !starts_ci(b, i, "bearer") {
        return None;
    }
    let start = skip_ws(b, i + 6);
    (start > i + 6).then_some(())?;
    Some((start, run(b, start, 16, token_char)?))
}

/// `authorization` ws* [:=] ws* an optional quote. Returns the index after those.
fn after_authorization(b: &[u8], i: usize) -> Option<usize> {
    if !starts_ci(b, i, "authorization") {
        return None;
    }
    let sep = skip_ws(b, i + 13);
    (at(b, sep) == b':' || at(b, sep) == b'=').then_some(())?;
    let v = skip_ws(b, sep + 1);
    Some(if at(b, v) == b'"' || at(b, v) == b'\'' { v + 1 } else { v })
}

fn authz_scheme(b: &[u8], i: usize) -> Option<(usize, usize)> {
    let v = after_authorization(b, i)?;
    let scheme = ["basic", "bearer", "token", "digest"].iter().find(|s| starts_ci(b, v, s))?;
    let start = skip_ws(b, v + scheme.len());
    (start > v + scheme.len()).then_some(())?;
    Some((start, run(b, start, 1, |c| !c.is_ascii_whitespace())?))
}

fn authz(b: &[u8], i: usize) -> Option<(usize, usize)> {
    let v = after_authorization(b, i)?;
    Some((v, run(b, v, 8, |c| !c.is_ascii_whitespace() && !b"\"';".contains(&c))?))
}

fn upper_digit(c: u8) -> bool {
    c.is_ascii_digit() || c.is_ascii_uppercase()
}

/// Two or more glued `AKIA` ids that end a run of capitals and digits, found once at the start of the run.
/// The ids are read from the right end of the run in blocks of 20. A word byte after the run means no match.
fn aws_chain(b: &[u8], i: usize) -> Option<(usize, usize)> {
    if !upper_digit(at(b, i)) || (i > 0 && upper_digit(at(b, i - 1))) {
        return None;
    }
    let end = run(b, i, 40, upper_digit)?;
    (!word(at(b, end))).then_some(())?;
    let block =
        |k: &usize| k.checked_mul(20).and_then(|d| end.checked_sub(d)).is_some_and(|s| s >= i && starts(b, s, "AKIA"));
    let blocks = (1usize..).take_while(block).count();
    (blocks >= 2).then_some((end.saturating_sub(blocks.saturating_mul(20)), end))
}

fn aws_single(b: &[u8], i: usize) -> Option<(usize, usize)> {
    let anywhere = starts(b, i, "AKIA");
    if !anywhere && !(["ASIA", "ABIA", "ACCA"].iter().any(|p| starts(b, i, p)) && soft_boundary(b, i)) {
        return None;
    }
    let from = i.saturating_add(4);
    // Counting stops at 17: only a body of exactly 16 is an id, so a longer run is never rescanned.
    let len = b.get(from..)?.iter().take(17).take_while(|c| upper_digit(**c)).count();
    let end = from.saturating_add(len);
    let exact = len == 16 && !word(at(b, end));
    // An id cut by a length limit sits at the end of the text, so a short body there counts for AKIA.
    let cut = anywhere && (1..16).contains(&len) && blank_to_end(b, end);
    (exact || cut).then_some((i, end))
}

/// A lone id, or a chain of glued ids in one pass. Each call costs a fixed amount, except at the start of a run.
fn aws_id(b: &[u8], i: usize) -> Option<(usize, usize)> {
    aws_chain(b, i).or_else(|| aws_single(b, i))
}

fn aws_secret(b: &[u8], i: usize) -> Option<(usize, usize)> {
    if !starts_ci(b, i, "aws_secret_access_key") {
        return None;
    }
    let sep = skip_ws(b, i + 21);
    (at(b, sep) == b':' || at(b, sep) == b'=').then_some(())?;
    let v = skip_ws(b, sep + 1);
    Some((v, run(b, v, 1, |c| !c.is_ascii_whitespace())?))
}

/// A distinctive prefix, found anywhere, with no boundary before it. The body needs `min` bytes, or at least one
/// byte when it runs to the end of the text.
fn prefixed(b: &[u8], i: usize, prefix: &str, min: usize, ok: fn(u8) -> bool) -> Option<(usize, usize)> {
    if !starts(b, i, prefix) {
        return None;
    }
    let from = i.saturating_add(prefix.len());
    let len = b.get(from..)?.iter().take_while(|c| ok(**c)).count();
    let end = from.saturating_add(len);
    (len >= min || (len >= 1 && blank_to_end(b, end))).then_some((i, end))
}

/// The short `sk-` prefix: the relaxed boundary, a body of 20 and no end-of-text rule.
fn sk_key(b: &[u8], i: usize) -> Option<(usize, usize)> {
    if !soft_boundary(b, i) || !starts(b, i, "sk-") {
        return None;
    }
    Some((i, run(b, i.saturating_add(3), 20, dash_word)?))
}

fn anthropic(b: &[u8], i: usize) -> Option<(usize, usize)> {
    prefixed(b, i, "sk-ant-", 16, dash_word)
}

fn github(b: &[u8], i: usize) -> Option<(usize, usize)> {
    ["ghp_", "gho_", "ghu_", "ghs_", "ghr_", "github_pat_"].iter().find_map(|p| prefixed(b, i, p, 16, word))
}

fn slack(b: &[u8], i: usize) -> Option<(usize, usize)> {
    let ok: fn(u8) -> bool = |c| c.is_ascii_alphanumeric() || c == b'-';
    ["xoxa-", "xoxb-", "xoxo-", "xoxp-", "xoxr-", "xoxs-"].iter().find_map(|p| prefixed(b, i, p, 10, ok))
}

fn telegram(b: &[u8], i: usize) -> Option<(usize, usize)> {
    if i > 0 && at(b, i - 1).is_ascii_digit() {
        return None;
    }
    let digits = run(b, i, 8, |c| c.is_ascii_digit())?;
    (digits - i <= 10 && at(b, digits) == b':').then_some(())?;
    Some((i, run(b, digits + 1, 30, dash_word)?))
}

fn password(b: &[u8], i: usize) -> Option<(usize, usize)> {
    if !soft_boundary(b, i) {
        return None;
    }
    let names = ["password", "passwd", "pwd", "secret", "api_key", "api-key", "apikey"];
    let more = ["access_token", "access-token", "accesstoken", "auth_token", "auth-token", "authtoken"];
    let name = names.iter().chain(more.iter()).find(|n| starts_ci(b, i, n))?;
    let sep = skip_ws(b, i + name.len());
    (at(b, sep) == b':' || at(b, sep) == b'=').then_some(())?;
    let v = skip_ws(b, sep + 1);
    let v = if at(b, v) == b'"' || at(b, v) == b'\'' { v + 1 } else { v };
    Some((v, run(b, v, 4, |c| !c.is_ascii_whitespace() && !b"\"';,)".contains(&c))?))
}

fn url_password(b: &[u8], i: usize) -> Option<(usize, usize)> {
    if !soft_boundary(b, i) || !at(b, i).is_ascii_alphabetic() {
        return None;
    }
    let scheme = run(b, i, 1, |c| c.is_ascii_alphanumeric() || b"+.-".contains(&c))?;
    (starts(b, scheme, "://")).then_some(())?;
    let user = run(b, scheme + 3, 1, |c| !c.is_ascii_whitespace() && !b":/@".contains(&c))?;
    (at(b, user) == b':').then_some(())?;
    let pass = run(b, user + 1, 1, |c| !c.is_ascii_whitespace() && !b"/@".contains(&c))?;
    (at(b, pass) == b'@').then_some((user + 1, pass))
}

fn replace_all(text: &str, rule: Rule) -> String {
    let b = text.as_bytes();
    let ranges: Vec<(usize, usize)> = (0..b.len()).filter_map(|i| rule(b, i)).collect();
    let mut out = String::new(); // no-mut: built piece by piece
    let mut last = 0; // no-mut: end of the text copied so far
    for (start, end) in ranges {
        if start < last || end <= start {
            continue;
        }
        out.push_str(text.get(last..start).unwrap_or(""));
        out.push_str(PLACEHOLDER);
        last = end;
    }
    out.push_str(text.get(last..).unwrap_or(""));
    out
}

/// The most passes one rule makes. A rule that still changes the text after this many passes leaves the
/// rest as it is, so a single rule never costs more than `MAX_PASSES` scans of the text.
const MAX_PASSES: usize = 4;

/// Runs a rule again until it changes nothing, or `MAX_PASSES` times.
/// Each pass that changes the text removes at least one match.
fn replace_until_stable(text: &str, rule: Rule) -> String {
    let steps = core::iter::successors(Some(String::from(text)), |t| Some(replace_all(t, rule)).filter(|n| n != t));
    steps.take(MAX_PASSES + 1).last().unwrap_or_default()
}

/// The text with likely secrets replaced by [`PLACEHOLDER`].
#[must_use]
pub fn redact(text: &str) -> String {
    // Rule order. A rule that takes a longer span runs before a rule for a shorter prefix inside it.
    // 1 private_block: the longest span, and its text holds other prefixes.
    // 2-4 bearer, authz_scheme, authz: header values can hold a token prefix.
    // 5-8 aws_secret, telegram, password, url_password: their values can hold a token prefix.
    // 9 anthropic: its body holds `_` and `-`, so it is taken before sk and github.
    // 10 sk_key: its body holds `_`, so it is taken before github.
    // 11 github: it runs before slack, since a Slack body stops at `_`.
    // 12 slack: the last of the token prefixes.
    // 13 aws_id: it needs a non-word byte after the id, so a token glued behind it goes first.
    // 14 private_marker: it takes a lone marker, once a whole block is gone.
    let rules: [Rule; 14] = [
        private_block,
        bearer,
        authz_scheme,
        authz,
        aws_secret,
        telegram,
        password,
        url_password,
        anthropic,
        sk_key,
        github,
        slack,
        aws_id,
        private_marker,
    ];
    rules.iter().fold(String::from(text), |t, rule| replace_until_stable(&t, *rule))
}

#[cfg(test)]
#[path = "redact_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "redact_pair_tests.rs"]
mod pair_tests;
