use crate::error::HarnessError;
use crate::sandbox::Sandbox;
use serde_json::{Value, json};
use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::sync::atomic::Ordering;
use std::time::Duration;

/// An error answer from the daemon, or a transport failure (code `TRANSPORT`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RpcError {
    pub code: String,
    pub message: String,
}

impl Sandbox {
    /// Send raw bytes on one connection and read until a newline or close.
    pub fn rpc_raw(&self, bytes: &[u8]) -> Result<Vec<u8>, HarnessError> {
        let stream = UnixStream::connect(self.socket())?;
        stream.set_read_timeout(Some(Duration::from_secs(5)))?;
        stream.set_write_timeout(Some(Duration::from_secs(5)))?;
        // The daemon may close early on an oversize frame, so a write error is not final.
        let _ = (&stream).write_all(bytes);
        let mut out = Vec::new(); // no-mut: read buffer
        let mut chunk = [0_u8; 4096]; // no-mut: read buffer
        loop {
            match (&stream).read(&mut chunk) {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    out.extend_from_slice(&chunk[..n]);
                    if chunk[..n].contains(&b'\n') {
                        break;
                    }
                }
            }
        }
        Ok(out)
    }

    /// Call one method and return the result value or the error answer.
    pub fn rpc(&self, method: &str, params: &Value) -> Result<Value, RpcError> {
        let id = self.next_id.fetch_add(1, Ordering::SeqCst).to_string();
        let req = json!({"v": 1, "id": id, "method": method, "params": params});
        let transport = |m: String| RpcError { code: "TRANSPORT".to_owned(), message: m };
        let mut line = req.to_string().into_bytes(); // no-mut: append newline
        line.push(b'\n');
        let raw = self.rpc_raw(&line).map_err(|e| transport(e.to_string()))?;
        let resp: Value = serde_json::from_slice(&raw).map_err(|e| transport(format!("bad frame: {e}")))?;
        if let Some(err) = resp.get("error") {
            let field = |k: &str| err.get(k).and_then(Value::as_str).unwrap_or("").to_owned();
            return Err(RpcError { code: field("code"), message: field("message") });
        }
        resp.get("result").cloned().ok_or_else(|| transport("no result".to_owned()))
    }
}
