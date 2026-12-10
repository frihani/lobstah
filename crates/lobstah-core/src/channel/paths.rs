//! Two pure path helpers for file names that arrive as text.

use alloc::string::String;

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

    #[test]
    fn path_helpers() {
        assert!(is_absolute("/a/b.png"));
        assert!(!is_absolute("b.png"));
        assert_eq!(base_name("/a/b.png"), "b.png");
        assert_eq!(base_name("/"), "");
    }
}
