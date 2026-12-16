//! A fake Telegram Bot API server on `127.0.0.1`, for the tests only. Plain HTTP/1.1, one thread, no new dependency.
//! It records each call with the token masked and answers from a script. It stops when dropped.

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::Duration;

/// One recorded call. `path` has the token replaced by `<token>`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Call {
    /// When the request was read.
    pub at: std::time::Instant,
    pub method: String,
    pub path: String,
    pub body: String,
    /// The body bytes as received, for a multipart upload.
    pub raw: Vec<u8>,
}

/// The scripted reply for one Bot API method.
#[derive(Clone, Debug)]
pub struct Reply {
    pub api_method: String,
    pub status: u16,
    pub body: String,
    /// How many calls this reply answers. `None` means every call.
    pub times: Option<usize>,
    /// How long the server waits before it answers, like a long poll.
    pub hold: Duration,
    /// The `message_thread_id` the call must carry. `None` means any call of the method.
    pub thread: Option<i64>,
}

impl Reply {
    pub fn new(api_method: &str, status: u16, body: &str) -> Self {
        Self {
            api_method: api_method.to_owned(),
            status,
            body: body.to_owned(),
            times: None,
            hold: Duration::ZERO,
            thread: None,
        }
    }

    /// Answers the next `n` calls of the method, then the next reply in the script takes over.
    #[must_use]
    pub fn times(self, n: usize) -> Self {
        Self { times: Some(n), ..self }
    }

    /// Answers only the calls whose body has this `message_thread_id`.
    #[must_use]
    pub fn thread(self, id: i64) -> Self {
        Self { thread: Some(id), ..self }
    }

    /// Waits `ms` milliseconds before the answer. A stopped server ends the wait.
    #[must_use]
    pub fn held(self, ms: u64) -> Self {
        Self { hold: Duration::from_millis(ms), ..self }
    }
}

#[derive(Debug)]
pub struct FakeBot {
    port: u16,
    calls: Arc<Mutex<Vec<Call>>>,
    script: Arc<Mutex<Vec<Reply>>>,
    stop: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
}

fn header_end(buf: &[u8]) -> Option<usize> {
    buf.windows(4).position(|w| w == b"\r\n\r\n")
}

fn read_request(s: &mut TcpStream) -> Vec<u8> {
    let mut buf = Vec::new(); // no-mut: filled by read
    let mut chunk = [0_u8; 8192]; // no-mut: read needs &mut
    let mut wanted: Option<usize> = None; // no-mut: set once the header is complete
    loop {
        let n = s.read(&mut chunk).unwrap_or(0);
        buf.extend_from_slice(&chunk[..n]);
        if let (None, Some(at)) = (wanted, header_end(&buf)) {
            let head = String::from_utf8_lossy(&buf[..at]).into_owned();
            let len = head
                .lines()
                .find_map(|l| {
                    l.to_ascii_lowercase().strip_prefix("content-length:").and_then(|v| v.trim().parse::<usize>().ok())
                })
                .unwrap_or(0);
            wanted = Some(at + 4 + len);
        }
        if n == 0 || wanted.is_some_and(|w| buf.len() >= w) {
            return buf;
        }
    }
}

/// `/bot<token>/getMe` becomes `/bot<token>/getMe` with the token masked, and the method is the last segment.
fn parse(raw_request: &[u8]) -> Call {
    let request = &String::from_utf8_lossy(raw_request).into_owned();
    let bytes = header_end(raw_request).map(|at| raw_request[at + 4..].to_vec()).unwrap_or_default();
    let first = request.lines().next().unwrap_or("");
    let mut parts = first.split(' '); // no-mut: next needs &mut
    let _verb = parts.next();
    let raw = parts.next().unwrap_or("");
    let segments: Vec<&str> = raw.split('/').collect();
    let masked: Vec<&str> =
        segments.iter().map(|s| if s.starts_with("bot") && s.len() > 3 { "bot<token>" } else { *s }).collect();
    let body = request.split_once("\r\n\r\n").map_or("", |(_, b)| b).to_owned();
    Call {
        at: std::time::Instant::now(),
        method: segments.last().copied().unwrap_or("").to_owned(),
        path: masked.join("/"),
        body,
        raw: bytes,
    }
}

fn answer(s: &mut TcpStream, status: u16, body: &str) {
    let head = format!(
        "HTTP/1.1 {status} Fake\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    let _ = s.write_all(head.as_bytes());
    let _ = s.write_all(body.as_bytes());
}

/// The first reply for the method with uses left. A reply with a count loses one use.
fn pick(script: &Mutex<Vec<Reply>>, method: &str, body: &str) -> Option<Reply> {
    let thread = serde_json::from_str::<serde_json::Value>(body).ok().and_then(|b| b["message_thread_id"].as_i64());
    let mut replies = script.lock().unwrap_or_else(PoisonError::into_inner); // no-mut: a count goes down
    let found = replies
        .iter_mut()
        .find(|r| r.api_method == method && r.times != Some(0) && r.thread.is_none_or(|t| Some(t) == thread))?;
    let out = found.clone();
    found.times = found.times.map(|n| n - 1);
    Some(out)
}

fn wait(hold: Duration, stop: &AtomicBool) {
    let until = std::time::Instant::now() + hold;
    while std::time::Instant::now() < until && !stop.load(Ordering::SeqCst) {
        thread::sleep(Duration::from_millis(10));
    }
}

/// The default sticker list: working, needs you, error and done. Each id is made up.
pub const ICON_STICKERS: &str = r#"{"ok":true,"result":[{"emoji":"⚡️","custom_emoji_id":"icon-working"},{"emoji":"❗️","custom_emoji_id":"icon-needs"},{"emoji":"‼️","custom_emoji_id":"icon-error"},{"emoji":"💼","custom_emoji_id":"icon-done"}]}"#;

/// The answer for a send method with no script left: a growing topic id or message id, or `true`.
fn default_body(method: &str, counter: &AtomicI64) -> Option<String> {
    let n = counter.fetch_add(1, Ordering::SeqCst);
    match method {
        "createForumTopic" => Some(format!(r#"{{"ok":true,"result":{{"message_thread_id":{}}}}}"#, 1000 + n)),
        "sendMessage" | "sendPhoto" => Some(format!(r#"{{"ok":true,"result":{{"message_id":{}}}}}"#, 1 + n)),
        "getForumTopicIconStickers" => Some(ICON_STICKERS.to_owned()),
        "editForumTopic"
        | "closeForumTopic"
        | "deleteForumTopic"
        | "reopenForumTopic"
        | "answerCallbackQuery"
        | "sendChatAction"
        | "setMyCommands"
        | "editMessageReplyMarkup" => Some(r#"{"ok":true,"result":true}"#.to_owned()),
        _ => None,
    }
}

fn serve(
    listener: &TcpListener,
    script: &Mutex<Vec<Reply>>,
    calls: &Mutex<Vec<Call>>,
    stop: &AtomicBool,
    counter: &AtomicI64,
) {
    while !stop.load(Ordering::SeqCst) {
        // no-mut: read and write need &mut
        let Ok((mut s, _)) = listener.accept() else {
            thread::sleep(Duration::from_millis(10));
            continue;
        };
        let _ = s.set_nonblocking(false);
        let _ = s.set_read_timeout(Some(Duration::from_secs(5)));
        let call = parse(&read_request(&mut s));
        let found = pick(script, &call.method, &call.body);
        let call_method = call.method.clone();
        calls.lock().unwrap_or_else(PoisonError::into_inner).push(call);
        match found {
            Some(r) => {
                wait(r.hold, stop);
                answer(&mut s, r.status, &r.body);
            }
            None => match default_body(&call_method, counter) {
                Some(body) => answer(&mut s, 200, &body),
                None => answer(&mut s, 404, r#"{"ok":false,"error_code":404,"description":"Not Found"}"#),
            },
        }
    }
}

impl FakeBot {
    pub fn start(script: Vec<Reply>) -> std::io::Result<Self> {
        let listener = TcpListener::bind("127.0.0.1:0")?;
        listener.set_nonblocking(true)?;
        let port = listener.local_addr()?.port();
        let calls = Arc::new(Mutex::new(Vec::new()));
        let stop = Arc::new(AtomicBool::new(false));
        let (c, st) = (Arc::clone(&calls), Arc::clone(&stop));
        let script = Arc::new(Mutex::new(script));
        let served = Arc::clone(&script);
        let counter = AtomicI64::new(0);
        let handle = thread::spawn(move || serve(&listener, &served, &c, &st, &counter));
        Ok(Self { port, calls, script, stop, handle: Some(handle) })
    }

    /// The base URL for `LOBSTAH_TELEGRAM_API_BASE`.
    pub fn base(&self) -> String {
        format!("http://127.0.0.1:{}", self.port)
    }

    /// Puts a reply before the rest of the script, so the next call of its method gets it. A test uses it to send
    /// an update batch after the daemon is ready.
    pub fn push_front(&self, reply: Reply) {
        self.script.lock().unwrap_or_else(PoisonError::into_inner).insert(0, reply);
    }

    pub fn calls(&self) -> Vec<Call> {
        self.calls.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }
}

impl Drop for FakeBot {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}
