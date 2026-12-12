//! The Telegram checks of `doctor`: the token file, the ids and one `getMe` call.
//!
//! The call runs only when the earlier checks pass. No line holds the token, a URL or a reply body.
//! The private topic mode and the topic rights are not checked in this version.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use lobstah_core::config::{self, Telegram};
use lobstah_telegram::{
    API_BASE_ENV, BaseUrl, BotClient, GET_ME_TIMEOUT, TelegramError, TokenError, UreqTransport, load_token,
};

use crate::doctor_checks::Check;
use crate::doctor_config::Fact as ConfigFact;
use crate::find_cmd::{Highlight, clean};

/// The longest bot username shown, after cleaning.
const MAX_NAME_CHARS: usize = 64;
const NAME: &str = "telegram";
const DEFAULT_TOKEN_FILE: &str = "~/.config/lobstah/telegram.token";
pub(crate) const TOKEN_FILE_ENV: &str = "LOBSTAH_TELEGRAM_TOKEN_FILE";

/// What the `getMe` step found.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Api {
    NotRun,
    /// The base URL setting was refused. The text never holds the value.
    Refused(String),
    /// The bot's username, already cleaned for the terminal.
    Bot(String),
    Failed(TelegramError),
}

/// The facts of an enabled block.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct On {
    pub path: PathBuf,
    pub token: Result<(), TokenError>,
    pub user_set: bool,
    pub chat_set: bool,
    pub poll: bool,
    pub cards: bool,
    pub api: Api,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Fact {
    Off,
    /// Enabled only by default: no `enabled` key, no token file, no ids.
    NotSetUp,
    /// The config file has an error, so the block cannot be read.
    Unread,
    On(On),
}

fn expand(path: &str, home: Option<&str>) -> PathBuf {
    match (path.strip_prefix("~/"), home) {
        (Some(rest), Some(h)) => PathBuf::from(h).join(rest),
        _ => PathBuf::from(path),
    }
}

pub(crate) fn token_path(t: &Telegram, env: Option<String>, home: Option<&str>) -> PathBuf {
    let chosen = env.filter(|e| !e.trim().is_empty()).or_else(|| t.token_file.clone());
    expand(chosen.as_deref().unwrap_or(DEFAULT_TOKEN_FILE), home)
}

/// The username cleaned for the terminal and cut to 64 characters.
fn bot_name(raw: Option<&str>) -> String {
    clean(raw.unwrap_or("(no username)"), Highlight::Off).chars().take(MAX_NAME_CHARS).collect()
}

fn call(path: &Path, uid: u32, base_env: Option<&str>) -> (Result<(), TokenError>, Api) {
    let token = match load_token(path, uid) {
        Ok(t) => t,
        Err(e) => return (Err(e), Api::NotRun),
    };
    let api = match BaseUrl::from_env_value(base_env) {
        Err(e) => Api::Refused(e.to_string()),
        Ok(base) => match BotClient::new(UreqTransport::new(token, base, GET_ME_TIMEOUT)).get_me() {
            Ok(me) => Api::Bot(bot_name(me.username.as_deref())),
            Err(e) => Api::Failed(e),
        },
    };
    (Ok(()), api)
}

/// True when the `telegram:` block of the text has an `enabled:` key.
fn has_enabled_key(text: &str) -> bool {
    text.lines()
        .skip_while(|l| l.trim_end() != "telegram:")
        .skip(1)
        .take_while(|l| l.is_empty() || l.starts_with([' ', '\t']))
        .any(|l| l.trim_start().starts_with("enabled:"))
}

/// Reads the block, the token file and, when everything before it passes, calls `getMe` once.
pub fn gather(config: &ConfigFact, lookup: impl Fn(&str) -> Option<OsString>, uid: u32) -> Fact {
    let Some(text) = config.doc.text.as_deref() else { return Fact::Off };
    let Ok(parsed) = config::parse(text) else { return Fact::Unread };
    let t = parsed.telegram;
    if !t.enabled {
        return Fact::Off;
    }
    let env = |n: &str| lookup(n).and_then(|v| v.into_string().ok());
    let path = token_path(&t, env(TOKEN_FILE_ENV), config.home.as_deref());
    if !has_enabled_key(text) && !path.exists() && t.user_id == 0 && t.chat_id == 0 {
        return Fact::NotSetUp;
    }
    let (user_set, chat_set) = (t.user_id != 0, t.chat_id != 0);
    let (token, api) = if user_set && chat_set {
        call(&path, uid, env(API_BASE_ENV).as_deref())
    } else {
        (load_token(&path, uid).map(|_| ()), Api::NotRun)
    };
    Fact::On(On { path, token, user_set, chat_set, poll: t.poll, cards: t.permission_cards, api })
}

fn token_check(on: &On) -> Check {
    let p = on.path.display();
    match &on.token {
        Ok(()) => Check::ok(NAME, format!("token file {p} mode 0600")),
        Err(TokenError::Missing(_)) => Check::fail(
            NAME,
            format!("token file {p} does not exist"),
            format!("write the bot token to {p} and run `chmod 600 {p}`, or set telegram.token_file"),
        ),
        Err(e @ TokenError::Mode { .. }) => Check::fail(NAME, e.to_string(), format!("run `chmod 600 {p}`")),
        Err(e) => {
            Check::fail(NAME, e.to_string(), format!("replace {p} with a regular file that holds only the bot token"))
        }
    }
}

fn ids_check(on: &On) -> Check {
    let missing: Vec<&str> = [(on.user_set, "telegram.user_id"), (on.chat_set, "telegram.chat_id")]
        .iter()
        .filter(|(s, _)| !s)
        .map(|(_, n)| *n)
        .collect();
    if missing.is_empty() {
        return Check::ok(NAME, "user_id and chat_id are set".to_owned());
    }
    Check::fail(
        NAME,
        format!("{} not set", missing.join(" and ")),
        "set it in config.yaml under telegram: (a whole number, not zero)".to_owned(),
    )
}

fn api_check(on: &On) -> Check {
    match &on.api {
        Api::NotRun => Check::skip(NAME, "token valid: not checked, an earlier check failed"),
        Api::Bot(name) => Check::ok(NAME, format!("token valid, bot {name}")),
        Api::Refused(why) => Check::fail(NAME, why.clone(), format!("unset {API_BASE_ENV}")),
        Api::Failed(TelegramError::TokenRejected) => Check::fail(
            NAME,
            "token rejected by Telegram".to_owned(),
            format!("get a new token from BotFather and write it to {}", on.path.display()),
        ),
        Api::Failed(TelegramError::Unreachable) => Check::fail(
            NAME,
            "Telegram is not reachable".to_owned(),
            "check the network, then run doctor again".to_owned(),
        ),
        Api::Failed(e) => {
            Check::fail(NAME, e.to_string(), "run doctor again; if it repeats, check the bot token".to_owned())
        }
    }
}

fn poll_check(on: &On) -> Check {
    let state = if on.poll { "on" } else { "off, the daemon does not poll" };
    Check::ok(NAME, format!("poll {state} (telegram.poll, default on)"))
}

fn cards_check(on: &On) -> Check {
    let state = if on.cards { "on" } else { "off, the terminal asks" };
    Check::ok(NAME, format!("permission cards {state} (telegram.permission_cards, default on)"))
}

/// The report lines of the Telegram block, in report order.
pub fn checks(fact: &Fact) -> Vec<Check> {
    match fact {
        Fact::Off => vec![Check::skip(NAME, "disabled")],
        Fact::NotSetUp => vec![Check::skip(NAME, "Telegram is not set up")],
        Fact::Unread => vec![Check::skip(NAME, "not checked, config.yaml has an error")],
        Fact::On(on) => vec![
            token_check(on),
            ids_check(on),
            api_check(on),
            poll_check(on),
            cards_check(on),
            Check::skip(NAME, "private topic mode and topic rights are not checked in this version"),
        ],
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::os::unix::fs::{MetadataExt, PermissionsExt};

    use super::*;
    use crate::doctor_checks::Status;
    use crate::doctor_facts::{Doc, Node};

    const TOKEN: &str = "123456:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";

    fn dir(name: &str) -> PathBuf {
        let d = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/doctor-telegram-unit").join(name);
        fs::create_dir_all(&d).unwrap();
        d
    }

    fn cfg(text: &str) -> ConfigFact {
        let doc = Doc { node: Node::File { mode: 0o600 }, text: Some(text.to_owned()) };
        ConfigFact { path: None, doc, home: None, root: Node::Missing }
    }

    fn run(name: &str, mode: u32, ids: &str, base: Option<&str>) -> Vec<Check> {
        let d = dir(name);
        let file = d.join("token");
        fs::write(&file, format!("{TOKEN}\n")).unwrap();
        fs::set_permissions(&file, fs::Permissions::from_mode(mode)).unwrap();
        let uid = fs::metadata(&file).unwrap().uid();
        let text = format!("telegram:\n  enabled: true\n  {ids}\n");
        let (f, b) = (file.into_os_string(), base.map(OsString::from));
        let lookup = move |n: &str| match n {
            TOKEN_FILE_ENV => Some(f.clone()),
            API_BASE_ENV => b.clone(),
            _ => None,
        };
        checks(&gather(&cfg(&text), lookup, uid))
    }

    fn lines(list: &[Check]) -> String {
        list.iter()
            .map(|c| format!("{} {} {}", c.status.word(), c.detail, c.fix.clone().unwrap_or_default()))
            .collect::<Vec<_>>()
            .join("\n")
    }

    const IDS: &str = "user_id: 1\n  chat_id: 2";

    #[test]
    fn disabled_or_absent_is_one_skip_line() {
        let off = |t: &str| checks(&gather(&cfg(t), |_| None, 0));
        let list = off("telegram:\n  enabled: false\n");
        assert_eq!((list.len(), list[0].status, list[0].detail.as_str()), (1, Status::Skip, "disabled"));
        assert_eq!(off("telegram:\n  user_id: x\n")[0].detail, "not checked, config.yaml has an error");
    }

    #[test]
    fn a_loose_mode_fails_with_path_and_mode_and_makes_no_call() {
        let list = run("mode", 0o644, IDS, Some("http://127.0.0.1:1"));
        assert_eq!(list[0].status, Status::Fail);
        assert!(list[0].detail.contains("token") && list[0].detail.contains("0644"), "{}", list[0].detail);
        assert_eq!(list[2].status, Status::Skip);
        assert!(!lines(&list).contains(TOKEN));
    }

    #[test]
    fn missing_ids_fail_and_make_no_call() {
        let list = run("ids", 0o600, "user_id: 1", Some("http://127.0.0.1:1"));
        assert_eq!((list[0].status, list[1].status, list[2].status), (Status::Ok, Status::Fail, Status::Skip));
        assert!(list[1].detail.contains("telegram.chat_id"));
    }

    #[test]
    fn a_refused_base_and_a_closed_port_fail_without_the_token_or_the_url() {
        let refused = run("refused", 0o600, IDS, Some("http://example.com"));
        assert_eq!(refused[2].status, Status::Fail);
        assert!(!lines(&refused).contains("example.com") && !lines(&refused).contains(TOKEN));
        let closed = run("closed", 0o600, IDS, Some("http://127.0.0.1:1"));
        assert_eq!(closed[2].detail, "Telegram is not reachable");
        assert!(!lines(&closed).contains(TOKEN) && !lines(&closed).contains("127.0.0.1"));
        let topic = closed.iter().find(|c| c.detail.contains("private topic mode")).unwrap();
        assert_eq!(topic.status, Status::Skip);
    }

    #[test]
    fn a_missing_file_is_actionable() {
        let uid = 0;
        let text = "telegram:\n  enabled: true\n  user_id: 1\n  chat_id: 2\n  token_file: /nonexistent-dir/t\n";
        let list = checks(&gather(&cfg(text), |_| None, uid));
        assert_eq!(list[0].status, Status::Fail);
        assert!(list[0].fix.as_deref().unwrap_or("").contains("/nonexistent-dir/t"));
    }

    #[test]
    fn a_long_username_is_cut_to_64_characters() {
        let long = "a".repeat(200);
        assert_eq!(bot_name(Some(&long)).chars().count(), 64);
        assert!(!bot_name(Some("x\u{1b}[31my")).contains('\u{1b}'));
        assert_eq!(bot_name(None), "(no username)");
    }

    #[test]
    fn the_poll_line_shows_the_setting() {
        let on = run("poll_on", 0o600, "user_id: 1\n  chat_id: 2\n  poll: true", Some("http://127.0.0.1:1"));
        let off = run("poll_off", 0o600, "user_id: 1\n  chat_id: 2\n  poll: false", Some("http://127.0.0.1:1"));
        let default = run("poll_default", 0o600, IDS, Some("http://127.0.0.1:1"));
        let poll = |l: &[Check]| {
            l.iter().find(|c| c.detail.starts_with("poll ")).map(|c| c.detail.clone()).unwrap_or_default()
        };
        assert!(poll(&on).starts_with("poll on"), "{}", poll(&on));
        assert!(poll(&off).starts_with("poll off"), "{}", poll(&off));
        assert!(poll(&default).starts_with("poll on"), "{}", poll(&default));
    }

    #[test]
    fn the_default_with_no_key_no_token_and_no_ids_is_one_not_set_up_line() {
        let list = checks(&gather(&cfg("version: 1\n"), |_| None, 0));
        assert_eq!((list.len(), list[0].status, list[0].detail.as_str()), (1, Status::Skip, "Telegram is not set up"));
        let block = checks(&gather(&cfg("telegram:\n  poll: true\n"), |_| None, 0));
        assert_eq!((block.len(), block[0].detail.as_str()), (1, "Telegram is not set up"));
    }

    #[test]
    fn an_explicit_enabled_key_is_checked_even_with_nothing_set() {
        for text in ["telegram:\n  enabled: true\n", "telegram:\n  poll: true\n  enabled: true\n"] {
            let list = checks(&gather(&cfg(text), |_| None, 0));
            assert_eq!(list.len(), 6, "{text}");
            assert_eq!(list[0].status, Status::Fail, "{text}");
        }
        let list = checks(&gather(&cfg("telegram:\n  enabled: false\n"), |_| None, 0));
        assert_eq!((list.len(), list[0].detail.as_str()), (1, "disabled"));
    }

    #[test]
    fn any_one_of_token_user_id_or_chat_id_runs_the_checks_without_an_enabled_key() {
        for text in ["telegram:\n  user_id: 1\n", "telegram:\n  chat_id: 2\n"] {
            assert_eq!(checks(&gather(&cfg(text), |_| None, 0)).len(), 6, "{text}");
        }
        let d = dir("default_token");
        let file = d.join("token");
        fs::write(&file, format!("{TOKEN}\n")).unwrap();
        fs::set_permissions(&file, fs::Permissions::from_mode(0o600)).unwrap();
        let uid = fs::metadata(&file).unwrap().uid();
        let f = file.into_os_string();
        let lookup = move |n: &str| (n == TOKEN_FILE_ENV).then(|| f.clone());
        let list = checks(&gather(&cfg("version: 1\n"), lookup, uid));
        assert_eq!((list.len(), list[0].status), (6, Status::Ok));
    }

    #[test]
    fn the_enabled_key_is_read_only_inside_the_telegram_block() {
        assert!(has_enabled_key("telegram:\n  enabled: true\n"));
        assert!(!has_enabled_key("other:\n  enabled: true\ntelegram:\n  poll: true\n"));
        assert!(!has_enabled_key("telegram:\n  poll: true\nother:\n  enabled: true\n"));
    }
}
