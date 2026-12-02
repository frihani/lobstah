//! A text that must not reach a log, a message or a panic.

use std::fmt;

/// A secret text, such as a bot token, that is never printed by accident.
///
/// It has no `Display`, so a format string cannot print it:
///
/// ```compile_fail,E0277
/// use lobstah::secret::Secret;
/// let secret = Secret::new(String::from("token"));
/// let _ = format!("{}", secret);
/// ```
///
/// Reading the value takes an explicit call:
///
/// ```
/// use lobstah::secret::Secret;
/// let secret = Secret::new(String::from("token"));
/// assert_eq!(secret.expose(), "token");
/// ```
pub struct Secret {
    value: String,
}

impl Secret {
    /// Wraps `value` so that it stays out of logs and error text.
    pub fn new(value: String) -> Self {
        Self { value }
    }

    /// The secret text. Call it only where the value must be sent.
    pub fn expose(&self) -> &str {
        &self.value
    }
}

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Secret(<redacted>)")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn debug_hides_the_value() {
        let secret = Secret::new("s3cr3t-value".to_owned());
        let shown = format!("{secret:?}");
        assert!(!shown.contains("s3cr3t"));
        assert_eq!(shown, "Secret(<redacted>)");
    }

    #[test]
    fn expose_returns_the_value() {
        assert_eq!(Secret::new("abc".to_owned()).expose(), "abc");
    }
}
