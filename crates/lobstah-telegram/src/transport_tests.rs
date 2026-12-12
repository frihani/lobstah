//! The real `ureq` transport against a one-shot loopback server. The server is the test's own.

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use super::tests::{TOKEN, token};
use super::*;
use crate::envelope::MAX_BODY_BYTES;

fn read_request(s: &mut TcpStream) -> String {
    let mut buf = Vec::new(); // no-mut: filled by read
    let mut chunk = [0_u8; 1024]; // no-mut: read needs &mut
    loop {
        let n = s.read(&mut chunk).unwrap_or(0);
        buf.extend_from_slice(&chunk[..n]);
        let text = String::from_utf8_lossy(&buf).into_owned();
        if let Some(at) = text.find("\r\n\r\n") {
            let len = text
                .lines()
                .find_map(|l| {
                    l.to_ascii_lowercase()
                        .strip_prefix("content-length:")
                        .map(|v| v.trim().parse::<usize>().unwrap_or(0))
                })
                .unwrap_or(0);
            if buf.len() >= at + 4 + len || n == 0 {
                return text;
            }
        } else if n == 0 {
            return text;
        }
    }
}

/// Serves one connection with `reply` bytes (or silence when `None`) and returns the request text.
fn serve(reply: Option<Vec<u8>>, hold: Duration) -> (String, JoinHandle<String>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
    let handle = thread::spawn(move || {
        let (mut s, _) = listener.accept().unwrap(); // no-mut: read and write need &mut
        let req = read_request(&mut s);
        match reply {
            Some(bytes) => {
                let _ = s.write_all(&bytes);
            }
            None => thread::sleep(hold),
        }
        req
    });
    (base, handle)
}

fn http(status: &str, body: &[u8]) -> Vec<u8> {
    let head = format!(
        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    [head.as_bytes(), body].concat()
}

fn client(base: &str, total: Duration) -> BotClient<UreqTransport> {
    BotClient::new(UreqTransport::new(token(), BaseUrl::from_env_value(Some(base)).unwrap(), total))
}

fn get_me(reply: Vec<u8>) -> (Result<Me, TelegramError>, String) {
    let (base, handle) = serve(Some(reply), Duration::ZERO);
    let got = client(&base, GET_ME_TIMEOUT).get_me();
    (got, handle.join().unwrap())
}

#[test]
fn get_me_works_and_the_token_is_only_in_the_path() {
    let body = br#"{"ok":true,"result":{"id":7,"username":"lobstah_bot"}}"#;
    let (got, req) = get_me(http("200 OK", body));
    assert_eq!(got.unwrap().username.as_deref(), Some("lobstah_bot"));
    let first = req.lines().next().unwrap();
    assert_eq!(first, format!("POST /bot{TOKEN}/getMe HTTP/1.1"));
    let rest = req.split_once("\r\n").unwrap().1;
    assert!(!rest.contains(TOKEN), "{rest}");
}

#[test]
fn the_http_statuses_map_to_our_errors() {
    let (got, _) = get_me(http("401 Unauthorized", br#"{"ok":false,"error_code":401,"description":"Unauthorized"}"#));
    assert_eq!(got, Err(TelegramError::TokenRejected));
    let (got, _) = get_me(http("404 Not Found", b"Not Found"));
    assert_eq!(got, Err(TelegramError::TokenRejected));
    let (got, _) = get_me(http(
        "429 Too Many Requests",
        br#"{"ok":false,"error_code":429,"description":"slow","parameters":{"retry_after":3}}"#,
    ));
    assert_eq!(got, Err(TelegramError::Api { code: 429, description: "slow".to_owned(), retry_after: Some(3) }));
    let (got, _) = get_me(http("500 Internal Server Error", b"boom"));
    assert_eq!(got, Err(TelegramError::BadResponse));
    let (got, _) = get_me(http("200 OK", b"not json"));
    assert_eq!(got, Err(TelegramError::BadResponse));
}

#[test]
fn a_body_over_the_cap_is_refused() {
    let big = vec![b' '; MAX_BODY_BYTES + 10];
    let (got, _) = get_me(http("200 OK", &big));
    assert_eq!(got, Err(TelegramError::TooLarge));
}

#[test]
fn a_non_2xx_body_over_the_cap_is_a_bad_response() {
    let big = vec![b' '; MAX_BODY_BYTES + 10];
    let (got, _) = get_me(http("500 Internal Server Error", &big));
    assert_eq!(got, Err(TelegramError::BadResponse));
}

#[test]
fn a_closed_port_is_unreachable() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
    drop(listener);
    assert_eq!(client(&base, GET_ME_TIMEOUT).get_me(), Err(TelegramError::Unreachable));
}

#[test]
fn a_silent_server_times_out() {
    let (base, handle) = serve(None, Duration::from_millis(1500));
    let got = client(&base, Duration::from_millis(300)).get_me();
    assert_eq!(got, Err(TelegramError::Timeout));
    handle.join().unwrap();
}

#[test]
fn a_redirect_is_not_followed_and_maps_to_a_bad_response() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
    let target = format!("{base}/elsewhere");
    let handle = thread::spawn(move || {
        let (mut s, _) = listener.accept().unwrap(); // no-mut: read and write need &mut
        let _ = read_request(&mut s);
        let head =
            format!("HTTP/1.1 302 Found\r\nLocation: {target}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
        let _ = s.write_all(head.as_bytes());
        drop(s);
        listener.set_nonblocking(true).unwrap();
        thread::sleep(Duration::from_millis(400));
        listener.accept().is_err()
    });
    assert_eq!(client(&base, GET_ME_TIMEOUT).get_me(), Err(TelegramError::BadResponse));
    assert!(handle.join().unwrap(), "a second request arrived");
}
