//! Photo rules (SPEC 79): the size limit, the caption cut and the path check. Pure, no I/O.

use alloc::string::String;

use crate::channel::{Outgoing, split};

/// The most bytes of a photo file: 10 MiB (SPEC 79.2 rule 4).
pub const MAX_PHOTO_BYTES: u64 = 10_485_760;
/// The most UTF-16 units in a photo caption. Telegram cuts at 1024.
pub const CAPTION_UNITS: usize = 1024;

/// True when a file of `len` bytes is over the limit.
#[must_use]
pub const fn over_limit(len: u64) -> bool {
    len > MAX_PHOTO_BYTES
}

/// The caption: redacted first (DECISIONS 28), then cut to `CAPTION_UNITS`. An empty caption gives `None`.
///
/// The photo bytes are not text and never pass redaction. Only this caption does.
#[must_use]
pub fn caption(raw: &str) -> Option<Outgoing> {
    let redacted = Outgoing::new(raw);
    if redacted.as_str().trim().is_empty() {
        return None;
    }
    split(&redacted, CAPTION_UNITS).into_iter().next()
}

/// True when the path is absolute: it starts with `/`.
#[must_use]
pub fn is_absolute(path: &str) -> bool {
    path.starts_with('/')
}

/// The last path segment, or an empty string.
#[must_use]
pub fn base_name(path: &str) -> String {
    path.trim_end_matches('/').rsplit('/').next().map(String::from).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::format;

    #[test]
    fn the_limit_is_10_mib_inclusive() {
        assert!(!over_limit(10_485_760));
        assert!(over_limit(10_485_761));
    }

    #[test]
    fn redaction_comes_before_the_cut() {
        let secret = format!("{}{}", "sk-ant-", "abcdef0123456789abcdef");
        let raw = format!("{}{secret}", "a".repeat(1010));
        let got = caption(&raw).unwrap();
        assert!(!got.as_str().contains("abcdef0123"));
        assert!(!got.as_str().contains("sk-ant"));
        assert!(crate::channel::utf16_len(got.as_str()) <= CAPTION_UNITS);
    }

    #[test]
    fn a_blank_caption_is_none() {
        assert!(caption("").is_none());
        assert!(caption("  \n").is_none());
    }

    #[test]
    fn a_long_caption_is_cut() {
        let got = caption(&"x".repeat(3000)).unwrap();
        assert_eq!(crate::channel::utf16_len(got.as_str()), CAPTION_UNITS);
    }

    #[test]
    fn path_helpers() {
        assert!(is_absolute("/a/b.png"));
        assert!(!is_absolute("b.png"));
        assert_eq!(base_name("/a/b.png"), "b.png");
        assert_eq!(base_name("/"), "");
    }
}
