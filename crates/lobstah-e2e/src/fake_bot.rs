//! A fake Telegram Bot API server on `127.0.0.1`, for the tests only. Plain HTTP/1.1, one thread, no new dependency.
//! It records each call with the token masked and answers from a script. It stops when dropped.

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::Duration;

/// One recorded call. `path` has the token replaced by `<token>`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Call {
    pub method: String,
    pub path: String,
    pub body: String,
}

/// The scripted reply for one Bot API method.
#[derive(Clone, Debug)]
pub struct Reply {
    pub api_method: String,
    pub status: u16,
    pub body: String,
}

impl Reply {
    pub fn new(api_method: &str, status: u16, body: &str) -> Self {
        Self { api_method: api_method.to_owned(), status, body: body.to_owned() }
    }
}

#[derive(Debug)]
pub struct FakeBot {
    port: u16,
    calls: Arc<Mutex<Vec<Call>>>,
    stop: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
}

fn read_request(s: &mut TcpStream) -> String {
    let mut buf = Vec::new(); // no-mut: filled by read
    let mut chunk = [0_u8; 2048]; // no-mut: read needs &mut
    loop {
        let n = s.read(&mut chunk).unwrap_or(0);
        buf.extend_from_slice(&chunk[..n]);
        let text = String::from_utf8_lossy(&buf).into_owned();
        let Some(at) = text.find("\r\n\r\n") else {
            if n == 0 {
                return text;
            }
            continue;
        };
        let len = text
            .lines()
            .find_map(|l| {
                l.to_ascii_lowercase().strip_prefix("content-length:").and_then(|v| v.trim().parse::<usize>().ok())
            })
            .unwrap_or(0);
        if buf.len() >= at + 4 + len || n == 0 {
            return text;
        }
    }
}

/// `/bot<token>/getMe` becomes `/bot<token>/getMe` with the token masked, and the method is the last segment.
fn parse(request: &str) -> Call {
    let first = request.lines().next().unwrap_or("");
    let mut parts = first.split(' '); // no-mut: next needs &mut
    let _verb = parts.next();
    let raw = parts.next().unwrap_or("");
    let segments: Vec<&str> = raw.split('/').collect();
    let masked: Vec<&str> =
        segments.iter().map(|s| if s.starts_with("bot") && s.len() > 3 { "bot<token>" } else { *s }).collect();
    let body = request.split_once("\r\n\r\n").map_or("", |(_, b)| b).to_owned();
    Call { method: segments.last().copied().unwrap_or("").to_owned(), path: masked.join("/"), body }
}

fn answer(s: &mut TcpStream, status: u16, body: &str) {
    let head = format!(
        "HTTP/1.1 {status} Fake\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    let _ = s.write_all(head.as_bytes());
    let _ = s.write_all(body.as_bytes());
}

fn serve(listener: &TcpListener, script: &[Reply], calls: &Mutex<Vec<Call>>, stop: &AtomicBool) {
    while !stop.load(Ordering::SeqCst) {
        // no-mut: read and write need &mut
        let Ok((mut s, _)) = listener.accept() else {
            thread::sleep(Duration::from_millis(10));
            continue;
        };
        let _ = s.set_nonblocking(false);
        let _ = s.set_read_timeout(Some(Duration::from_secs(5)));
        let call = parse(&read_request(&mut s));
        let found = script.iter().find(|r| r.api_method == call.method);
        calls.lock().unwrap_or_else(PoisonError::into_inner).push(call);
        match found {
            Some(r) => answer(&mut s, r.status, &r.body),
            None => answer(&mut s, 404, r#"{"ok":false,"error_code":404,"description":"Not Found"}"#),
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
        let handle = thread::spawn(move || serve(&listener, &script, &c, &st));
        Ok(Self { port, calls, stop, handle: Some(handle) })
    }

    /// The base URL for `LOBSTAH_TELEGRAM_API_BASE`.
    pub fn base(&self) -> String {
        format!("http://127.0.0.1:{}", self.port)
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
