//! The task folder name: the template tokens and the checks on the rendered name.
//!
//! Pure. The time is an argument, in UTC, as stored in `created_at`.

use alloc::string::String;

/// The template when the config has none. Spec section 11.
pub const DEFAULT_TEMPLATE: &str = "{date}-{slug}";

/// The longest name a folder can have on common file systems.
pub const MAX_NAME_BYTES: usize = 255;

/// Digits at `from..to` of `text` as a number, or `None` when one is not a digit.
fn digits(text: &str, from: usize, to: usize) -> Option<&str> {
    let part = text.get(from..to)?;
    part.bytes().all(|b| b.is_ascii_digit()).then_some(part)
}

/// The parts of an RFC 3339 UTC time: year, month, day and hour.
fn time_parts(at: &str) -> Option<[&str; 4]> {
    let date_ok = at.get(4..5) == Some("-") && at.get(7..8) == Some("-");
    let sep_ok = matches!(at.get(10..11), Some("T" | " "));
    if !(date_ok && sep_ok) {
        return None;
    }
    Some([digits(at, 0, 4)?, digits(at, 5, 7)?, digits(at, 8, 10)?, digits(at, 11, 13)?])
}

/// Why a name is refused. The text never holds a value from the config.
pub fn check_name(name: &str) -> Result<(), &'static str> {
    if name.is_empty() {
        Err("the name is empty")
    } else if name.len() > MAX_NAME_BYTES {
        Err("the name is longer than 255 bytes")
    } else if name.chars().any(char::is_control) {
        Err("the name has a control character")
    } else if name.contains(['/', '\\', '\0']) {
        Err("the name has a slash, backslash or NUL")
    } else if name.starts_with('.') || name.contains("..") {
        Err("the name starts with a dot or has `..`")
    } else {
        Ok(())
    }
}

/// Renders the template. `{date}` is `YYYY-MM-DD`. `{yyyy}`, `{mm}`, `{dd}` and `{hh}` are the parts of
/// `created_at`. `{slug}` is the slug.
///
/// # Errors
///
/// Fails with a fixed reason for an unknown token, a bad time, or a name that is empty, has a slash,
/// backslash, NUL or a control character, is longer than 255 bytes, starts with a dot or has `..`.
pub fn render(template: &str, created_at: &str, slug: &str) -> Result<String, &'static str> {
    let [yyyy, mm, dd, hh] = time_parts(created_at).ok_or("the creation time is not valid")?;
    let name = template
        .split_inclusive('}')
        .map(|chunk| match chunk.rfind('{') {
            None => Ok(String::from(chunk)),
            Some(at) => {
                let (head, token) = chunk.split_at(at);
                let value = match token {
                    "{date}" => alloc::format!("{yyyy}-{mm}-{dd}"),
                    "{yyyy}" => String::from(yyyy),
                    "{mm}" => String::from(mm),
                    "{dd}" => String::from(dd),
                    "{hh}" => String::from(hh),
                    "{slug}" => String::from(slug),
                    _ => return Err("the template has an unknown token"),
                };
                Ok(alloc::format!("{head}{value}"))
            }
        })
        .collect::<Result<String, &'static str>>()?;
    check_name(&name)?;
    Ok(name)
}

/// Checks a template with a sample time and slug. The template must hold `{slug}`, as in the Go original.
///
/// # Errors
///
/// The reasons of [`render`], or a template without `{slug}`.
pub fn check_template(template: &str) -> Result<(), &'static str> {
    if !template.contains("{slug}") {
        return Err("the template needs {slug}");
    }
    render(template, "2000-01-02T03:04:05Z", "sample").map(|_| ())
}

/// The name with the short id added, or `None` when that makes it longer than 255 bytes.
/// Used when a folder of that name is taken.
pub fn with_short_id(name: &str, short_id: &str) -> Option<String> {
    let full = alloc::format!("{name}-{short_id}");
    (full.len() <= MAX_NAME_BYTES).then_some(full)
}

#[cfg(test)]
mod tests {
    use super::*;

    const AT: &str = "2026-09-07T14:05:09Z";

    fn ok(template: &str) -> String {
        render(template, AT, "fix-it").unwrap_or_default()
    }

    #[test]
    fn every_token_renders() {
        assert_eq!(ok("{date}-{slug}"), "2026-09-07-fix-it");
        assert_eq!(ok("{mm}-{dd}_{hh}_{slug}"), "09-07_14_fix-it");
        assert_eq!(ok("{yyyy}{mm}{dd}-{slug}"), "20260907-fix-it");
    }

    #[test]
    fn an_unknown_or_open_token_is_refused() {
        assert!(render("{nope}-{slug}", AT, "s").is_err());
        assert!(render("{slug", AT, "s").is_err());
        assert!(render("{mm}{", AT, "s").is_err());
    }

    #[test]
    fn a_stray_closing_brace_is_text() {
        assert_eq!(ok("a}{slug}"), "a}fix-it");
    }

    #[test]
    fn bad_names_are_refused() {
        for t in ["", "a/{slug}", "a\\{slug}", ".{slug}", "{slug}..x", "a\0{slug}"] {
            assert!(render(t, AT, "s").is_err(), "{t:?}");
        }
    }

    #[test]
    fn a_control_character_is_refused_in_a_template_or_a_slug() {
        for t in ["{slug}\n", "a\t{slug}", "{slug}\u{7f}", "{slug}\u{85}"] {
            assert!(render(t, AT, "s").is_err(), "{t:?}");
            assert!(check_template(t).is_err(), "{t:?}");
        }
        assert!(render("{slug}", AT, "a\nb").is_err());
    }

    #[test]
    fn a_name_over_255_bytes_is_refused() {
        assert!(render("{slug}", AT, &"a".repeat(255)).is_ok());
        assert!(render("{slug}", AT, &"a".repeat(256)).is_err());
        assert!(render("{slug}", AT, &"\u{e9}".repeat(128)).is_err());
    }

    #[test]
    fn a_bad_time_is_refused() {
        assert!(render("{slug}", "nope", "s").is_err());
        assert!(render("{slug}", "2026-09-07", "s").is_err());
    }

    #[test]
    fn the_sample_check_finds_a_bad_template() {
        assert!(check_template(DEFAULT_TEMPLATE).is_ok());
        assert!(check_template("{x}").is_err());
        assert!(check_template("{yyyy}").is_err());
        assert!(check_template("x-{slug}").is_ok());
    }

    #[test]
    fn the_short_id_is_appended() {
        assert_eq!(with_short_id("a-b", "abc123").as_deref(), Some("a-b-abc123"));
        assert_eq!(with_short_id(&"a".repeat(250), "abc123"), None);
    }
}
