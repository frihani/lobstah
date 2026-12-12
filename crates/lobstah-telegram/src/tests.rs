use std::fs;
use std::os::unix::fs::{MetadataExt, PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

use serde_json::{Value, json};

use super::*;
use crate::base::DEFAULT_BASE;
use crate::envelope::{MAX_BODY_BYTES, MAX_DESCRIPTION_CHARS};

pub(crate) const TOKEN: &str = "123456:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";

static NEXT: AtomicU32 = AtomicU32::new(0);

/// A fresh directory under the build directory, never under /tmp.
pub(crate) fn dir() -> PathBuf {
    let n = NEXT.fetch_add(1, Ordering::SeqCst);
    let d = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/telegram-unit")
        .join(format!("{}-{n}", std::process::id()));
    fs::create_dir_all(&d).unwrap();
    d
}

fn file(content: &str, mode: u32) -> (PathBuf, u32) {
    let path = dir().join("token");
    fs::write(&path, content).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(mode)).unwrap();
    let uid = fs::metadata(&path).unwrap().uid();
    (path, uid)
}

pub(crate) fn token() -> Token {
    let (path, uid) = file(&format!("{TOKEN}\n"), 0o600);
    load_token(&path, uid).unwrap()
}

fn load(content: &str, mode: u32) -> Result<Token, TokenError> {
    let (path, uid) = file(content, mode);
    load_token(&path, uid)
}

#[test]
fn a_good_file_loads_and_the_newline_is_trimmed() {
    for tail in ["", "\n", "\r\n"] {
        let t = load(&format!("{TOKEN}{tail}"), 0o600).unwrap();
        assert!(t.with_text(|s| s == TOKEN));
    }
}

#[test]
fn a_file_with_group_or_other_bits_is_refused_with_path_and_mode() {
    for mode in [0o644, 0o640, 0o604, 0o660] {
        let (path, uid) = file(TOKEN, mode);
        let e = load_token(&path, uid).err().unwrap();
        assert_eq!(e, TokenError::Mode { path: path.clone(), mode });
        let text = e.to_string();
        assert!(text.contains(path.to_str().unwrap()) && text.contains(&format!("{mode:04o}")), "{text}");
        assert!(!text.contains(TOKEN));
    }
}

#[test]
fn a_symlink_a_directory_a_missing_file_and_a_foreign_owner_are_refused() {
    let (real, uid) = file(TOKEN, 0o600);
    let link = real.with_file_name("link");
    symlink(&real, &link).unwrap();
    assert_eq!(load_token(&link, uid).err(), Some(TokenError::Symlink(link)));
    let d = dir();
    assert_eq!(load_token(&d, uid).err(), Some(TokenError::NotRegular(d.clone())));
    let gone = d.join("none");
    assert_eq!(load_token(&gone, uid).err(), Some(TokenError::Missing(gone)));
    assert_eq!(load_token(&real, uid + 1).err(), Some(TokenError::NotOwned(real)));
}

#[test]
fn an_empty_or_malformed_token_is_refused_and_not_printed() {
    let cases = [
        ("", "empty"),
        ("\n", "empty"),
        ("abc:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA", "malformed"),
        ("123456:SHORT", "malformed"),
        ("123456AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA", "malformed"),
        (":AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA", "malformed"),
        ("123456:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA AAAAAAAAA", "malformed"),
        ("123456:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA\nmore", "malformed"),
    ];
    for (content, kind) in cases {
        let e = load(content, 0o600).err().unwrap();
        let ok = match kind {
            "empty" => matches!(e, TokenError::Empty(_)),
            _ => matches!(e, TokenError::Malformed(_)),
        };
        assert!(ok, "{content:?} gave {e}");
        let text = e.to_string();
        assert!(content.trim().is_empty() || !text.contains(content.trim()), "{text}");
    }
}

#[test]
fn the_base_url_policy() {
    let ok = |v: Option<&str>| BaseUrl::from_env_value(v).map(|b| b.as_str().to_owned());
    assert_eq!(ok(None).unwrap(), DEFAULT_BASE);
    assert_eq!(ok(Some("http://127.0.0.1:8080")).unwrap(), "http://127.0.0.1:8080");
    assert_eq!(ok(Some("http://127.0.0.1:8080/")).unwrap(), "http://127.0.0.1:8080");
    assert_eq!(ok(Some("http://[::1]:9")).unwrap(), "http://[::1]:9");
    for bad in [
        "",
        "https://api.telegram.org",
        "http://example.com",
        "http://localhost:1",
        "http://127.0.0.1",
        "http://127.0.0.1:0",
        "http://127.0.0.1:99999",
        "http://127.0.0.1:80/x",
        "http://127.0.0.2:80",
        "https://127.0.0.1:80",
        "http://127.0.0.1:80@evil.com:1",
        "http://user@127.0.0.1:80",
        "http://[::1]",
        "127.0.0.1:80",
    ] {
        assert!(ok(Some(bad)).is_err(), "{bad}");
    }
    assert!(!BaseUrlError.to_string().contains("http://example"));
}

fn envelope(status: u16, body: &str) -> Result<Envelope, TelegramError> {
    Envelope::from_body(status, body.as_bytes(), &token())
}

struct Fake(Result<Envelope, TelegramError>);

impl BotTransport for Fake {
    fn call(&self, method: &str, body: &Value, _timeout: std::time::Duration) -> Result<Envelope, TelegramError> {
        assert_eq!((method, body), ("getMe", &json!({})));
        self.0.clone()
    }
}

fn me(status: u16, body: &str) -> Result<Me, TelegramError> {
    BotClient::new(Fake(envelope(status, body))).get_me()
}

#[test]
fn get_me_reads_the_bot_and_ignores_unknown_fields() {
    let body = r#"{"ok":true,"extra":1,"result":{"id":42,"is_bot":true,"username":"lobstah_bot","new_field":[1]}}"#;
    assert_eq!(
        me(200, body).unwrap(),
        Me { id: 42, username: Some("lobstah_bot".to_owned()), has_topics_enabled: false }
    );
}

#[test]
fn error_mapping() {
    assert_eq!(
        me(401, r#"{"ok":false,"error_code":401,"description":"Unauthorized"}"#),
        Err(TelegramError::TokenRejected)
    );
    assert_eq!(me(404, "<html>Not Found</html>"), Err(TelegramError::TokenRejected));
    assert_eq!(me(200, r#"{"ok":false,"error_code":401,"description":"x"}"#), Err(TelegramError::TokenRejected));
    let busy = r#"{"ok":false,"error_code":429,"description":"Too Many Requests: retry after 7","parameters":{"retry_after":7}}"#;
    let want = TelegramError::Api {
        code: 429,
        description: "Too Many Requests: retry after 7".to_owned(),
        retry_after: Some(7),
    };
    assert_eq!(me(429, busy), Err(want));
    let down = r#"{"ok":false,"error_code":500,"description":"Internal"}"#;
    assert!(matches!(me(500, down), Err(TelegramError::Api { code: 500, .. })));
    assert_eq!(me(500, "oops"), Err(TelegramError::BadResponse));
    assert_eq!(me(200, "not json"), Err(TelegramError::BadResponse));
    assert_eq!(me(200, r#"{"ok":true}"#), Err(TelegramError::BadResponse));
    assert_eq!(me(200, r#"{"ok":true,"result":{"id":"x"}}"#), Err(TelegramError::BadResponse));
    assert_eq!(me(500, r#"{"ok":true,"result":{"id":1}}"#), Err(TelegramError::BadResponse));
    let big = format!(r#"{{"ok":true,"result":{{"id":1}},"pad":"{}"}}"#, "a".repeat(MAX_BODY_BYTES));
    assert_eq!(me(200, &big), Err(TelegramError::TooLarge));
    for status in [400, 429, 500, 503] {
        assert_eq!(me(status, &big), Err(TelegramError::BadResponse), "{status}");
    }
}

#[test]
fn a_description_is_cleaned_capped_and_never_holds_the_token() {
    let body = |d: &str| format!(r#"{{"ok":false,"error_code":400,"description":{}}}"#, json!(d));
    let desc = |d: &str| envelope(400, &body(d)).unwrap().description.unwrap();
    assert_eq!(desc("bad\u{1b}[31m\nline"), "bad [31m line");
    assert_eq!(desc(&"é".repeat(500)).chars().count(), MAX_DESCRIPTION_CHARS);
    assert_eq!(desc(&format!("bot {TOKEN} failed")), "[withheld]");
}

#[test]
fn no_error_text_holds_a_url_or_the_token() {
    let all = [
        TelegramError::Unreachable,
        TelegramError::Timeout,
        TelegramError::Tls,
        TelegramError::TokenRejected,
        TelegramError::Api { code: 400, description: desc_of_bad(), retry_after: None },
        TelegramError::BadResponse,
        TelegramError::TooLarge,
    ];
    for e in all {
        let text = e.to_string();
        assert!(!text.contains(TOKEN) && !text.contains("http") && !text.contains("/bot"), "{text}");
    }
}

fn desc_of_bad() -> String {
    envelope(400, &format!(r#"{{"ok":false,"error_code":400,"description":"{TOKEN}"}}"#)).unwrap().description.unwrap()
}
