//! The Telegram step of `setup` (SPEC 60). It polls in this process, never in the daemon.
//!
//! The ids change only after a local `y`. No message goes to anyone. The token reaches no output.
//! A typed token stays in memory until that `y`. Then the token file is written first, and `config.yaml` second.
//! If the second write fails, a token file stays and `enabled` is unchanged, which is harmless.

use std::error::Error;
use std::fs;
use std::io::{BufRead, Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use lobstah_core::config;
use lobstah_telegram::{
    API_BASE_ENV, BaseUrl, BotClient, GET_UPDATES_TIMEOUT, TelegramError, Token, UPDATES_LIMIT, UPDATES_LIMIT_ONE,
    UreqTransport, load_token,
};

use crate::doctor_telegram::{TOKEN_FILE_ENV, token_path};
use crate::find_cmd::{Highlight, clean};
use crate::output;
use crate::setup_telegram_config::{edit_checked, write_keep_mode};
use crate::setup_telegram_rules as rules;
use crate::setup_telegram_write::write_token;

const POLL_SECS: u64 = 5;
const PING_LIMIT: Duration = Duration::from_secs(2);

/// Everything the step reads from the environment.
pub struct Env {
    pub config_dir: PathBuf,
    pub socket: Option<PathBuf>,
    pub home: Option<String>,
    pub uid: u32,
    pub token_env: Option<String>,
    pub base_env: Option<String>,
    pub window_env: Option<String>,
    pub tty_env: Option<String>,
}

impl Env {
    /// True when stdin is a terminal, or a loopback test run says so (rule r1).
    #[must_use]
    pub fn interactive(&self) -> bool {
        use std::io::IsTerminal;
        rules::interactive(std::io::stdin().is_terminal(), self.tty_env.as_deref(), self.base_env.as_deref())
    }

    #[must_use]
    pub fn from_process(config_dir: PathBuf, socket: Option<PathBuf>) -> Self {
        let get = |n: &str| std::env::var(n).ok();
        Self {
            config_dir,
            socket,
            home: get("HOME"),
            uid: rustix::process::getuid().as_raw(),
            token_env: get(TOKEN_FILE_ENV),
            base_env: get(API_BASE_ENV),
            window_env: get(rules::WINDOW_ENV),
            tty_env: get(rules::TTY_ENV),
        }
    }
}

/// Runs the step for an install, unless `--non-interactive`. A missing tool refuses before any prompt.
///
/// # Errors
///
/// Fails with the tool error when `tools` is an error.
pub fn gate(
    out: &mut impl Write,
    stdin: &mut impl Read,
    non_interactive: bool,
    tools: Result<(), impl Error + 'static>,
) -> Result<(), Box<dyn Error>> {
    if !non_interactive {
        tools?;
        step(out, stdin);
    }
    Ok(())
}

/// Runs the step when setup is interactive. A failure goes to stderr and never stops the rest of setup (rule r4).
pub fn step(out: &mut impl Write, stdin: &mut impl Read) {
    let result = (|| -> Result<(), Box<dyn Error>> {
        let dirs = crate::paths::Dirs::resolve(|n| std::env::var_os(n), |p| p.is_dir())?;
        let env = Env::from_process(dirs.config.clone(), dirs.socket().ok());
        if !env.interactive() {
            return Ok(());
        }
        run(out, &mut std::io::BufReader::new(stdin), &env)
    })();
    if let Err(e) = result {
        let _ = output::line(&mut std::io::stderr(), &format!("lobstah: Telegram setup did not finish: {e}"));
    }
}

fn read_answer(input: &mut impl BufRead) -> Option<String> {
    let mut line = String::new(); // no-mut: read_line appends
    match input.read_line(&mut line) {
        Ok(0) | Err(_) => None,
        Ok(_) => Some(line.trim().to_owned()),
    }
}

/// The first `/start` from a person inside the window. Updates before it are confirmed to Telegram, and so is the match.
fn detect<T: lobstah_telegram::BotTransport>(
    client: &BotClient<T>,
    bot: &str,
    window: Duration,
) -> Result<Option<(i64, i64)>, TelegramError> {
    let start = Instant::now();
    let mut offset = 0_i64; // no-mut: moves past each batch
    while start.elapsed() < window {
        let secs = window.saturating_sub(start.elapsed()).as_secs().min(POLL_SECS);
        let batch = client.get_updates(offset, secs, UPDATES_LIMIT)?;
        if let Some(top) = batch.updates.iter().map(|u| u.update_id).max() {
            offset = top.saturating_add(1);
        }
        if let Some(found) = rules::pick_identity(&batch.incoming, bot) {
            let _ = client.get_updates(offset, 0, UPDATES_LIMIT_ONE);
            return Ok(Some(found));
        }
        if secs == 0 {
            std::thread::sleep(Duration::from_millis(100));
        }
    }
    Ok(None)
}

/// True when the daemon polls Telegram now: the daemon's own start conditions, then the ping last.
fn polling_now(t: &config::Telegram, token_loads: impl FnOnce() -> bool, ping: impl FnOnce() -> bool) -> bool {
    t.enabled && t.poll && t.user_id != 0 && t.chat_id != 0 && token_loads() && ping()
}

fn daemon_pings(env: &Env) -> bool {
    let Some(socket) = env.socket.as_deref() else { return false };
    lobstah_rpc::call_timeout(socket, "daemon.ping", &serde_json::json!({}), PING_LIMIT).is_ok()
}

fn bot_name(raw: Option<&str>) -> String {
    clean(raw.unwrap_or("(no username)"), Highlight::Off).chars().take(64).collect()
}

fn dir_writable(dir: &Path) -> bool {
    fs::metadata(dir).is_ok_and(|m| m.is_dir() && m.permissions().mode() & 0o200 != 0)
}

/// Runs the step. Every refusal that needs no ids runs before the token prompt, the rest before the first write.
///
/// # Errors
///
/// Fails when the config cannot be read or edited, the token is refused, Telegram cannot be reached, no `/start`
/// arrives in the window or a file cannot be written.
pub fn run(out: &mut impl Write, input: &mut impl BufRead, env: &Env) -> Result<(), Box<dyn Error>> {
    let path = env.config_dir.join(crate::folders::FILE_NAME);
    let text = match crate::setup_io::read_existing(&path) {
        Ok(t) => t.unwrap_or_default(),
        Err(_) => return Err("config.yaml cannot be read; fix it first".into()),
    };
    let parsed = config::parse(&text).map_err(|_| "config.yaml has an error; fix it first")?;
    let t = parsed.telegram;
    output::line(out, rules::HEADING)?;
    let tpath = token_path(&t, env.token_env.clone(), env.home.as_deref());
    if polling_now(&t, || load_token(&tpath, env.uid).is_ok(), || daemon_pings(env)) {
        output::line(out, rules::DAEMON_POLLING)?;
        return Ok(());
    }
    if t.user_id != 0 && t.chat_id != 0 {
        output::text(out, &rules::ask_change(t.user_id, t.chat_id))?;
        out.flush()?;
        let answer = read_answer(input).ok_or(rules::INPUT_ENDED)?;
        if !rules::confirmed(Some(&answer)) {
            output::line(out, "")?;
            output::line(out, rules::KEPT)?;
            return Ok(());
        }
    }
    if !dir_writable(&env.config_dir) {
        return Err(rules::NO_DIR.into());
    }
    edit_checked(&text, 1, 1).map_err(|_| rules::CANNOT_EDIT_EARLY)?;
    let existing = fs::symlink_metadata(&tpath).is_ok();
    flow(out, input, env, (&path, &text), (&tpath, existing))
}

fn flow(
    out: &mut impl Write,
    input: &mut impl BufRead,
    env: &Env,
    (path, text): (&Path, &str),
    (tpath, existing): (&Path, bool),
) -> Result<(), Box<dyn Error>> {
    let base = BaseUrl::from_env_value(env.base_env.as_deref()).map_err(|_| "the API base setting is refused")?;
    let loopback = !base.is_default();
    let (token, secret): (Token, Option<String>) = if existing {
        output::line(out, &format!("  Using the token file at {}.", tpath.display()))?;
        (load_token(tpath, env.uid).map_err(|e| e.to_string())?, None)
    } else {
        output::text(out, rules::PROMPT_TOKEN)?;
        out.flush()?;
        let secret = read_answer(input).ok_or(rules::INPUT_ENDED)?;
        if secret.is_empty() {
            output::line(out, "")?;
            output::line(out, rules::SKIPPED)?;
            return Ok(());
        }
        (Token::from_typed(&secret).map_err(|_| rules::TOKEN_REFUSED)?, Some(secret))
    };
    let client = BotClient::new(UreqTransport::new(token, base, GET_UPDATES_TIMEOUT));
    let me = client.get_me().map_err(|e| match e {
        TelegramError::TokenRejected => rules::TOKEN_REFUSED,
        _ => rules::NO_REACH,
    })?;
    let name = bot_name(me.username.as_deref());
    output::line(out, &rules::connected(&name))?;
    if !me.has_topics_enabled {
        rules::TOPICS_OFF.iter().try_for_each(|l| output::line(out, l))?;
    }
    output::text(out, &rules::send_start(&name))?;
    out.flush()?;
    read_answer(input).ok_or(rules::INPUT_ENDED)?;
    let window = Duration::from_millis(rules::window_ms(env.window_env.as_deref(), loopback));
    let found = detect(&client, me.username.as_deref().unwrap_or_default(), window)
        .map_err(|e| rules::detect_error(&e))?
        .ok_or(rules::NO_START)?;
    output::line(out, &rules::detected(found.0, found.1))?;
    output::text(out, rules::PROMPT_CONFIRM)?;
    out.flush()?;
    let answer = read_answer(input).ok_or(rules::INPUT_ENDED)?;
    if !rules::confirmed(Some(&answer)) {
        output::line(out, "")?;
        output::line(out, rules::NOT_AUTHORIZED)?;
        return Ok(());
    }
    let new = edit_checked(text, found.0, found.1).map_err(|_| rules::cannot_edit(path, found.0, found.1))?;
    if let Some(secret) = &secret {
        write_token(tpath, secret)?;
    }
    if new != text {
        write_keep_mode(path, &new)?;
    }
    output::line(out, &format!("  Authorized user {} in chat {}. Telegram is enabled.", found.0, found.1))?;
    if !config::parse(&new).is_ok_and(|c| c.telegram.poll) {
        output::line(out, rules::NO_POLL)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::output::sink::Sink;
    use crate::testdir::TestDir;

    fn env(dir: &TestDir) -> Env {
        Env {
            config_dir: dir.0.clone(),
            socket: None,
            home: Some(dir.0.display().to_string()),
            uid: 0,
            token_env: Some(dir.0.join("token").display().to_string()),
            base_env: Some("http://127.0.0.1:9".to_owned()),
            window_env: None,
            tty_env: None,
        }
    }

    fn files(dir: &TestDir) -> Vec<String> {
        // no-mut: sorted in place
        let mut names: Vec<String> = fs::read_dir(&dir.0)
            .map(|d| d.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect())
            .unwrap_or_default();
        names.sort();
        names
    }

    const SET_UP: &str = "telegram:\n  enabled: true\n  user_id: 7\n  chat_id: 22\n";

    fn typed() -> String {
        format!("123456:{}", "a".repeat(35))
    }

    #[test]
    fn r2_end_of_input_at_the_token_prompt_changes_nothing() {
        let dir = TestDir::new();
        fs::write(dir.0.join("config.yaml"), "telegram:\n  enabled: true\n").unwrap();
        let sink = Sink::default();
        let result = run(&mut &sink, &mut "".as_bytes(), &env(&dir));
        assert!(result.is_err());
        assert_eq!(fs::read_to_string(dir.0.join("config.yaml")).unwrap(), "telegram:\n  enabled: true\n");
        assert_eq!(files(&dir), ["config.yaml"]);
    }

    #[test]
    fn r3_an_empty_token_answer_on_an_enabled_config_writes_nothing() {
        let dir = TestDir::new();
        fs::write(dir.0.join("config.yaml"), "telegram:\n  enabled: true\n").unwrap();
        let sink = Sink::default();
        run(&mut &sink, &mut "\n".as_bytes(), &env(&dir)).unwrap();
        assert!(sink.text().contains(rules::SKIPPED));
        assert_eq!(fs::read_to_string(dir.0.join("config.yaml")).unwrap(), "telegram:\n  enabled: true\n");
    }

    #[test]
    fn r3_a_set_up_machine_asks_first_and_keeps_everything_on_enter_or_end_of_input() {
        for input in ["\n", "n\n", "yep\n"] {
            let dir = TestDir::new();
            fs::write(dir.0.join("config.yaml"), SET_UP).unwrap();
            let sink = Sink::default();
            run(&mut &sink, &mut input.as_bytes(), &env(&dir)).unwrap();
            assert!(sink.text().contains("user 7 in chat 22. Change it? [y/N]: "), "{}", sink.text());
            assert!(sink.text().contains(rules::KEPT));
            assert_eq!(fs::read_to_string(dir.0.join("config.yaml")).unwrap(), SET_UP);
            assert_eq!(files(&dir), ["config.yaml"]);
        }
        let dir = TestDir::new();
        fs::write(dir.0.join("config.yaml"), SET_UP).unwrap();
        let sink = Sink::default();
        assert!(run(&mut &sink, &mut "".as_bytes(), &env(&dir)).is_err());
        assert_eq!(fs::read_to_string(dir.0.join("config.yaml")).unwrap(), SET_UP);
    }

    #[test]
    fn a_typed_token_that_fails_before_y_leaves_no_file_and_no_directory() {
        let dir = TestDir::new();
        fs::write(dir.0.join("config.yaml"), "telegram:\n  enabled: true\n").unwrap();
        // no-mut: the token path field is replaced
        let mut e = env(&dir);
        e.token_env = Some(dir.0.join("sub").join("token").display().to_string());
        let sink = Sink::default();
        let input = format!("{}\n", typed());
        assert!(run(&mut &sink, &mut input.as_bytes(), &e).is_err());
        assert_eq!(files(&dir), ["config.yaml"]);
        assert!(!sink.text().contains(&typed()));
    }

    #[test]
    fn a_flow_style_block_is_refused_before_the_token_prompt() {
        let dir = TestDir::new();
        let src = "telegram: {enabled: true}\n";
        fs::write(dir.0.join("config.yaml"), src).unwrap();
        let sink = Sink::default();
        assert!(run(&mut &sink, &mut "".as_bytes(), &env(&dir)).is_err());
        assert!(!sink.text().contains("Bot token"), "{}", sink.text());
        assert_eq!(files(&dir), ["config.yaml"]);
    }

    #[test]
    fn the_polling_decision_pings_only_for_an_enabled_polling_config() {
        let on = config::Telegram { enabled: true, poll: true, user_id: 7, chat_id: 22, ..Default::default() };
        let zero = config::Telegram { enabled: true, poll: true, ..Default::default() };
        let off = config::Telegram { enabled: true, user_id: 7, chat_id: 22, ..Default::default() };
        assert!(polling_now(&on, || true, || true));
        assert!(!polling_now(&on, || true, || false));
        assert!(!polling_now(&on, || false, || panic!("no ping when the token file fails")));
        assert!(!polling_now(&zero, || panic!("no read for zero ids"), || panic!("no ping for zero ids")));
        assert!(!polling_now(&off, || true, || panic!("no ping when poll is off")));
        assert!(!polling_now(&config::Telegram::default(), || true, || panic!("no ping when disabled")));
    }

    #[test]
    fn a_409_has_its_own_text() {
        let conflict = TelegramError::Api { code: 409, description: String::new(), retry_after: None };
        assert_eq!(rules::detect_error(&conflict), rules::CONFLICT);
        assert_eq!(rules::detect_error(&TelegramError::Timeout), rules::NO_REACH);
    }
}
