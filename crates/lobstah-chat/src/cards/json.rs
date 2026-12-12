//! The stored form of a run card: a JSON list of strings, written as `serde_json` writes it and read back the same.

use super::question::quote;

/// The JSON list of the commands a run card offers. It stays local.
#[must_use]
pub fn commands_json(commands: &[String]) -> String {
    let items: Vec<String> = commands.iter().map(|c| quote(c)).collect();
    format!("[{}]", items.join(","))
}

/// The commands of a stored list. Anything that is not a list of strings gives no commands.
#[must_use]
pub fn commands_of(payload: &str) -> Vec<String> {
    parse(payload).unwrap_or_default()
}

fn parse(text: &str) -> Option<Vec<String>> {
    let mut rest = text.trim().strip_prefix('[')?.trim_start(); // no-mut: advances through the text
    let mut out = Vec::new(); // no-mut: filled item by item
    if let Some(end) = rest.strip_prefix(']') {
        return end.trim().is_empty().then_some(out);
    }
    loop {
        let (item, after) = string(rest.strip_prefix('"')?)?;
        out.push(item);
        let after = after.trim_start();
        if let Some(more) = after.strip_prefix(',') {
            rest = more.trim_start();
            continue;
        }
        return after.strip_prefix(']').filter(|t| t.trim().is_empty()).map(|_| out);
    }
}

/// One string whose opening quote is already read: the text and what follows the closing quote.
fn string(rest: &str) -> Option<(String, &str)> {
    let mut out = String::new(); // no-mut: built char by char
    let mut chars = rest.char_indices(); // no-mut: the escape reads ahead
    while let Some((at, c)) = chars.next() {
        match c {
            '"' => return Some((out, rest.get(at + 1..)?)),
            '\\' => match chars.next()?.1 {
                e @ ('"' | '\\' | '/') => out.push(e),
                'n' => out.push('\n'),
                'r' => out.push('\r'),
                't' => out.push('\t'),
                'b' => out.push('\u{8}'),
                'f' => out.push('\u{c}'),
                'u' => {
                    let hex: String = (0..4).map(|_| chars.next().map(|(_, h)| h)).collect::<Option<String>>()?;
                    out.push(char::from_u32(u32::from_str_radix(&hex, 16).ok()?)?);
                }
                _ => return None,
            },
            c => out.push(c),
        }
    }
    None
}
