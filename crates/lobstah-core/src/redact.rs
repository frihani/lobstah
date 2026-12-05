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

/// True when `i` starts a word: the byte before is not a word byte.
fn boundary(b: &[u8], i: usize) -> bool {
    i == 0 || !word(at(b, i - 1))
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
    if !boundary(b, i) || !starts_ci(b, i, "bearer") {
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

fn aws_id(b: &[u8], i: usize) -> Option<(usize, usize)> {
    let prefix = ["AKIA", "ASIA", "ABIA", "ACCA"].iter().any(|p| starts(b, i, p));
    let end = run(b, i + 4, 16, |c| c.is_ascii_digit() || c.is_ascii_uppercase())?;
    (prefix && boundary(b, i) && end == i + 20 && !word(at(b, end))).then_some((i, end))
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

fn prefixed(b: &[u8], i: usize, prefix: &str, min: usize, ok: fn(u8) -> bool) -> Option<(usize, usize)> {
    if !boundary(b, i) || !starts(b, i, prefix) {
        return None;
    }
    Some((i, run(b, i + prefix.len(), min, ok)?))
}

fn anthropic(b: &[u8], i: usize) -> Option<(usize, usize)> {
    prefixed(b, i, "sk-ant-", 16, dash_word)
}

fn sk_key(b: &[u8], i: usize) -> Option<(usize, usize)> {
    prefixed(b, i, "sk-", 20, dash_word)
}

fn github(b: &[u8], i: usize) -> Option<(usize, usize)> {
    ["ghp_", "gho_", "ghu_", "ghs_", "ghr_", "github_pat_"].iter().find_map(|p| prefixed(b, i, p, 16, word))
}

fn slack(b: &[u8], i: usize) -> Option<(usize, usize)> {
    let kind = b"abposr".contains(&at(b, i + 3));
    if !boundary(b, i) || !starts(b, i, "xox") || !kind || at(b, i + 4) != b'-' {
        return None;
    }
    Some((i, run(b, i + 5, 10, |c| c.is_ascii_alphanumeric() || c == b'-')?))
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
    if !boundary(b, i) {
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
    if !boundary(b, i) || !at(b, i).is_ascii_alphabetic() {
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

/// The text with likely secrets replaced by [`PLACEHOLDER`].
#[must_use]
pub fn redact(text: &str) -> String {
    let rules: [Rule; 14] = [
        private_block,
        bearer,
        authz_scheme,
        authz,
        aws_id,
        aws_secret,
        anthropic,
        sk_key,
        github,
        slack,
        telegram,
        password,
        url_password,
        private_marker,
    ];
    rules.iter().fold(String::from(text), |t, rule| replace_all(&t, *rule))
}

#[cfg(test)]
mod tests {
    use super::*;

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
}
