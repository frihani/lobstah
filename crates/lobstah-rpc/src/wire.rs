//! The local request and response protocol between the CLI and the daemon.
//!
//! One JSON object per line over a Unix stream socket, one request per connection.

use std::fmt;
use std::io::{self, BufRead, Read, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// Protocol version carried in every frame.
pub const VERSION: i64 = 1;

/// Largest frame in bytes, including the newline.
pub const MAX_FRAME: usize = 1 << 20;
const MAX_FRAME_U64: u64 = 1 << 20;

/// Bytes read and dropped after an oversize frame before the connection is closed.
pub const DISCARD_LIMIT: usize = MAX_FRAME;

/// Longest a daemon connection lives, from accept to the end of the response.
pub const CONNECTION_DEADLINE: Duration = Duration::from_secs(30);

const CLIENT_TIMEOUT: Duration = Duration::from_secs(30);

/// Machine-readable error code. The serialized form is the wire name.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum ErrorCode {
    TaskNotFound,
    RuntimeNotFound,
    SessionNotFound,
    InteractionNotFound,
    AlreadyResolved,
    AmbiguousTask,
    InvalidRequest,
    UnknownMethod,
    ProtocolVersion,
    MessageTooLarge,
    InvalidTransition,
    RecoveryRequired,
    StorageUnavailable,
    TaskDone,
    ConfirmationRequired,
    Internal,
    Timeout,
}

/// The error object of a response.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WireError {
    pub code: ErrorCode,
    pub message: String,
}

/// A request frame.
#[derive(Debug, Deserialize)]
pub struct Request {
    pub v: i64,
    #[serde(default)]
    pub id: String,
    pub method: String,
    #[serde(default)]
    pub params: Value,
}

/// A response frame. Exactly one of `result` and `error` is set.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Response {
    pub v: i64,
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<WireError>,
}

impl Response {
    pub fn ok(id: &str, result: Value) -> Self {
        Self { v: VERSION, id: id.to_owned(), result: Some(result), error: None }
    }

    pub fn fail(id: &str, code: ErrorCode, message: &str) -> Self {
        Self {
            v: VERSION,
            id: id.to_owned(),
            result: None,
            error: Some(WireError { code, message: message.to_owned() }),
        }
    }

    /// The frame bytes, with the trailing newline.
    pub fn encode(&self) -> Vec<u8> {
        let body = serde_json::to_vec(self)
            .unwrap_or_else(|_| br#"{"v":1,"id":"","error":{"code":"INTERNAL","message":"encode failed"}}"#.to_vec());
        [body.as_slice(), b"\n"].concat()
    }
}

/// Why a frame could not be read.
#[derive(Debug)]
pub enum FrameError {
    /// The peer closed the stream before sending a byte.
    Empty,
    /// The frame is longer than [`MAX_FRAME`].
    TooLarge,
    Io(io::Error),
}

impl std::error::Error for FrameError {}

impl From<io::Error> for FrameError {
    fn from(e: io::Error) -> Self {
        Self::Io(e)
    }
}

impl fmt::Display for FrameError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Empty => f.write_str("the connection closed without a message"),
            Self::TooLarge => write!(f, "the message is larger than {MAX_FRAME} bytes"),
            Self::Io(e) => write!(f, "{e}"),
        }
    }
}

/// Reads one frame and returns it without the newline.
///
/// After an oversize frame up to [`DISCARD_LIMIT`] more bytes are discarded, so the peer can read the reply.
///
/// # Errors
///
/// Fails with [`FrameError::Empty`] on an immediate end of stream, with
/// [`FrameError::TooLarge`] when no newline appears within [`MAX_FRAME`] bytes, and with
/// [`FrameError::Io`] on a read error.
pub fn read_frame(reader: &mut impl BufRead) -> Result<Vec<u8>, FrameError> {
    let mut buf = Vec::new(); // no-mut: read_until appends into it
    reader.by_ref().take(MAX_FRAME_U64).read_until(b'\n', &mut buf)?;
    match buf.last() {
        None => Err(FrameError::Empty),
        Some(b'\n') => {
            buf.pop();
            Ok(buf)
        }
        Some(_) if buf.len() >= MAX_FRAME => {
            discard_line(reader)?;
            Err(FrameError::TooLarge)
        }
        Some(_) => Ok(buf),
    }
}

/// Drops the rest of the line, but at most [`DISCARD_LIMIT`] bytes.
fn discard_line(reader: &mut impl BufRead) -> io::Result<()> {
    let mut left = DISCARD_LIMIT; // no-mut: counts down the bytes still allowed
    while left > 0 {
        let chunk = reader.fill_buf()?;
        if chunk.is_empty() {
            return Ok(());
        }
        let window = &chunk[..chunk.len().min(left)];
        let newline = window.iter().position(|b| *b == b'\n');
        let used = newline.map_or(window.len(), |i| i + 1);
        reader.consume(used);
        if newline.is_some() {
            return Ok(());
        }
        left -= used;
    }
    Ok(())
}

/// A reader that fails with `TimedOut` once `until` has passed.
#[derive(Debug)]
pub struct Deadline<R> {
    inner: R,
    until: Instant,
}

impl<R> Deadline<R> {
    pub fn new(inner: R, until: Instant) -> Self {
        Self { inner, until }
    }
}

impl<R: Read> Read for Deadline<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if Instant::now() >= self.until {
            return Err(io::Error::new(io::ErrorKind::TimedOut, "the connection deadline passed"));
        }
        self.inner.read(buf)
    }
}

/// Parses a frame into a request, or builds the error response to send back.
///
/// # Errors
///
/// Returns the response for bad JSON, a missing field or a protocol version other than 1.
pub fn parse_request(frame: &[u8]) -> Result<Request, Response> {
    let request: Request = serde_json::from_slice(frame)
        .map_err(|e| Response::fail("", ErrorCode::InvalidRequest, &format!("invalid request: {e}")))?;
    if request.v != VERSION {
        let message = format!("unsupported protocol version {}, expected {VERSION}", request.v);
        return Err(Response::fail("", ErrorCode::ProtocolVersion, &message));
    }
    Ok(request)
}

/// Why a call to the daemon failed.
#[derive(Debug)]
pub enum CallError {
    /// Nothing answers on the socket.
    Connect {
        path: PathBuf,
        source: io::Error,
    },
    Io(io::Error),
    Frame(FrameError),
    /// The reply is not a valid response frame.
    BadReply(String),
    /// The daemon answered with an error.
    Remote(WireError),
}

impl fmt::Display for CallError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Connect { path, source } => {
                write!(f, "cannot reach the daemon at {} ({source}). Start it with `lobstah daemon`", path.display())
            }
            Self::Io(e) => write!(f, "{e}"),
            Self::Frame(e) => write!(f, "{e}"),
            Self::BadReply(why) => write!(f, "bad reply from the daemon: {why}"),
            Self::Remote(e) => f.write_str(&e.message),
        }
    }
}

impl std::error::Error for CallError {}

impl From<io::Error> for CallError {
    fn from(e: io::Error) -> Self {
        Self::Io(e)
    }
}

/// Sends one request to the daemon at `socket` and returns its result.
///
/// # Errors
///
/// Fails when no daemon answers, the exchange breaks, or the daemon replies with an error.
pub fn call(socket: &Path, method: &str, params: &Value) -> Result<Value, CallError> {
    call_timeout(socket, method, params, CLIENT_TIMEOUT)
}

/// Like [`call`], with `timeout` for each read and write on the connection. The connect and the
/// whole exchange have no bound here. The hook bounds them with a helper thread.
///
/// # Errors
///
/// Fails like [`call`]. A silent daemon fails with an IO error after `timeout`.
pub fn call_timeout(socket: &Path, method: &str, params: &Value, timeout: Duration) -> Result<Value, CallError> {
    let stream =
        UnixStream::connect(socket).map_err(|source| CallError::Connect { path: socket.to_path_buf(), source })?;
    stream.set_read_timeout(Some(timeout))?;
    stream.set_write_timeout(Some(timeout))?;
    let request = json!({"v": VERSION, "id": "1", "method": method, "params": params});
    (&stream).write_all(&[request.to_string().as_bytes(), b"\n"].concat())?;
    let frame = read_frame(&mut io::BufReader::new(&stream)).map_err(CallError::Frame)?;
    let response: Response = serde_json::from_slice(&frame).map_err(|e| CallError::BadReply(e.to_string()))?;
    match (response.result, response.error) {
        (_, Some(error)) => Err(CallError::Remote(error)),
        (Some(result), None) => Ok(result),
        (None, None) => Err(CallError::BadReply("no result and no error".to_owned())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use io::Cursor;

    fn frame(bytes: &[u8]) -> Result<Vec<u8>, FrameError> {
        read_frame(&mut Cursor::new(bytes.to_vec()))
    }

    #[test]
    fn a_frame_ends_at_the_newline() {
        assert_eq!(frame(b"{\"a\":1}\nrest").unwrap(), b"{\"a\":1}");
    }

    #[test]
    fn a_frame_of_exactly_the_cap_is_accepted() {
        let body = vec![b'a'; MAX_FRAME - 1];
        let got = frame(&[body.as_slice(), b"\n"].concat()).unwrap();
        assert_eq!(got.len(), MAX_FRAME - 1);
    }

    #[test]
    fn one_byte_over_the_cap_is_too_large() {
        let body = vec![b'a'; MAX_FRAME];
        let result = frame(&[body.as_slice(), b"\n"].concat());
        assert!(matches!(result, Err(FrameError::TooLarge)), "{result:?}");
    }

    #[test]
    fn an_oversize_frame_is_consumed_to_its_newline() {
        let big = [vec![b'a'; MAX_FRAME + 100].as_slice(), b"\nnext\n"].concat();
        let reader = &mut Cursor::new(big);
        assert!(matches!(read_frame(reader), Err(FrameError::TooLarge)));
        assert_eq!(read_frame(reader).unwrap(), b"next");
    }

    #[test]
    fn an_endless_oversize_frame_stops_after_the_discard_limit() {
        let total = 10 * MAX_FRAME;
        let reader = &mut io::BufReader::new(io::repeat(b'a').take(total as u64)); // no-mut: read_frame consumes it
        let started = Instant::now();
        let result = read_frame(reader);
        assert!(matches!(result, Err(FrameError::TooLarge)), "{result:?}");
        assert!(started.elapsed() < Duration::from_secs(10));
        let read = total - usize::try_from(reader.get_ref().limit()).unwrap();
        assert!(read <= MAX_FRAME + DISCARD_LIMIT + 65536, "read {read} bytes");
    }

    #[test]
    fn a_reader_past_its_deadline_times_out() {
        let past = Instant::now();
        let mut reader = Deadline::new(Cursor::new(b"x".to_vec()), past); // no-mut: Read::read needs it
        let err = reader.read(&mut [0u8; 1]).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::TimedOut);
        let mut open = Deadline::new(Cursor::new(b"x".to_vec()), past + Duration::from_secs(60)); // no-mut: Read::read needs it
        assert_eq!(open.read(&mut [0u8; 1]).unwrap(), 1);
    }

    #[test]
    fn an_empty_stream_is_empty() {
        assert!(matches!(frame(b""), Err(FrameError::Empty)));
    }

    #[test]
    fn bad_json_is_invalid_request_with_empty_id() {
        let err = parse_request(b"not json").unwrap_err();
        assert_eq!(err.id, "");
        assert_eq!(err.error.unwrap().code, ErrorCode::InvalidRequest);
    }

    #[test]
    fn a_missing_method_is_invalid_request() {
        let err = parse_request(br#"{"v":1,"id":"7"}"#).unwrap_err();
        assert_eq!(err.error.unwrap().code, ErrorCode::InvalidRequest);
    }

    #[test]
    fn a_wrong_version_is_refused_with_an_empty_id() {
        let err = parse_request(br#"{"v":2,"id":"7","method":"daemon.ping"}"#).unwrap_err();
        assert_eq!(err.id, "");
        assert_eq!(err.v, 1);
        assert_eq!(err.error.unwrap().code, ErrorCode::ProtocolVersion);
    }

    #[test]
    fn a_good_request_parses() {
        let req = parse_request(br#"{"v":1,"id":"7","method":"task.list","params":{"x":1}}"#).unwrap();
        assert_eq!((req.id.as_str(), req.method.as_str()), ("7", "task.list"));
        assert_eq!(req.params["x"], 1);
    }

    #[test]
    fn error_codes_use_their_wire_names() {
        let names = [
            (ErrorCode::TaskNotFound, "TASK_NOT_FOUND"),
            (ErrorCode::RuntimeNotFound, "RUNTIME_NOT_FOUND"),
            (ErrorCode::SessionNotFound, "SESSION_NOT_FOUND"),
            (ErrorCode::InteractionNotFound, "INTERACTION_NOT_FOUND"),
            (ErrorCode::AlreadyResolved, "ALREADY_RESOLVED"),
            (ErrorCode::AmbiguousTask, "AMBIGUOUS_TASK"),
            (ErrorCode::InvalidRequest, "INVALID_REQUEST"),
            (ErrorCode::UnknownMethod, "UNKNOWN_METHOD"),
            (ErrorCode::ProtocolVersion, "PROTOCOL_VERSION"),
            (ErrorCode::MessageTooLarge, "MESSAGE_TOO_LARGE"),
            (ErrorCode::InvalidTransition, "INVALID_TRANSITION"),
            (ErrorCode::RecoveryRequired, "RECOVERY_REQUIRED"),
            (ErrorCode::StorageUnavailable, "STORAGE_UNAVAILABLE"),
            (ErrorCode::TaskDone, "TASK_DONE"),
            (ErrorCode::ConfirmationRequired, "CONFIRMATION_REQUIRED"),
            (ErrorCode::Internal, "INTERNAL"),
            (ErrorCode::Timeout, "TIMEOUT"),
        ];
        for (code, name) in names {
            assert_eq!(serde_json::to_string(&code).unwrap(), format!("\"{name}\""));
            assert_eq!(serde_json::from_str::<ErrorCode>(&format!("\"{name}\"")).unwrap(), code);
        }
    }

    #[test]
    fn responses_encode_as_one_line_with_one_of_result_or_error() {
        let ok = Response::ok("3", json!({"a": 1})).encode();
        assert_eq!(ok, b"{\"v\":1,\"id\":\"3\",\"result\":{\"a\":1}}\n");
        let bad = Response::fail("", ErrorCode::MessageTooLarge, "big").encode();
        assert_eq!(bad, b"{\"v\":1,\"id\":\"\",\"error\":{\"code\":\"MESSAGE_TOO_LARGE\",\"message\":\"big\"}}\n");
    }

    #[test]
    fn call_to_a_missing_socket_names_the_path() {
        let err = call(Path::new("/nonexistent-lobstah-dir/x.sock"), "daemon.ping", &json!({})).unwrap_err();
        assert!(matches!(err, CallError::Connect { .. }));
        assert!(err.to_string().contains("/nonexistent-lobstah-dir/x.sock"));
    }
}
