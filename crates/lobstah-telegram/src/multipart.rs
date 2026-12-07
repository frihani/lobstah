//! A multipart/form-data body, built by hand. The boundary is fixed-format and checked against the payload.

/// A finished body and the `Content-Type` header value that names its boundary.
#[derive(Debug, PartialEq, Eq)]
pub struct Form {
    pub content_type: String,
    pub body: Vec<u8>,
}

/// One file part: the field name, the file name, the content type and the bytes.
pub struct FilePart<'a> {
    pub field: &'a str,
    pub filename: &'a str,
    pub content_type: &'a str,
    pub data: &'a [u8],
}

const TRIES: u32 = 10_000;

fn occurs(hay: &[u8], needle: &[u8]) -> bool {
    !needle.is_empty() && hay.windows(needle.len()).any(|w| w == needle)
}

/// Header-safe text: quotes, CR, LF and backslash become `_`.
fn safe(text: &str) -> String {
    text.chars().map(|c| if matches!(c, '"' | '\r' | '\n' | '\\') { '_' } else { c }).collect()
}

fn parts(fields: &[(&str, &str)], file: &FilePart<'_>) -> Vec<Vec<u8>> {
    let mut out: Vec<Vec<u8>> = fields // no-mut: the file part is pushed below
        .iter()
        .map(|(k, v)| {
            let mut p = format!("Content-Disposition: form-data; name=\"{}\"\r\n\r\n", safe(k)).into_bytes(); // no-mut: the value is appended
            p.extend_from_slice(v.as_bytes());
            p
        })
        .collect();
    // no-mut: the file bytes are appended
    let mut head = format!(
        "Content-Disposition: form-data; name=\"{}\"; filename=\"{}\"\r\nContent-Type: {}\r\n\r\n",
        safe(file.field),
        safe(file.filename),
        safe(file.content_type)
    )
    .into_bytes();
    head.extend_from_slice(file.data);
    out.push(head);
    out
}

/// Builds the body: the fields in order, then the file part. The boundary is `lobstah-form-<n>`, with the
/// smallest `n` that occurs in no part. Returns `None` when no boundary is free in 10000 tries.
#[must_use]
pub fn build(fields: &[(&str, &str)], file: &FilePart<'_>) -> Option<Form> {
    let parts = parts(fields, file);
    let boundary =
        (0..TRIES).map(|n| format!("lobstah-form-{n}")).find(|b| !parts.iter().any(|p| occurs(p, b.as_bytes())))?;
    let mut body = Vec::new(); // no-mut: filled below
    for part in &parts {
        body.extend_from_slice(format!("--{boundary}\r\n").as_bytes());
        body.extend_from_slice(part);
        body.extend_from_slice(b"\r\n");
    }
    body.extend_from_slice(format!("--{boundary}--\r\n").as_bytes());
    Some(Form { content_type: format!("multipart/form-data; boundary={boundary}"), body })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(data: &[u8]) -> FilePart<'_> {
        FilePart { field: "photo", filename: "a.png", content_type: "image/png", data }
    }

    #[test]
    fn the_body_is_byte_exact() {
        let form = build(&[("chat_id", "22")], &file(b"AB")).unwrap();
        let want = "--lobstah-form-0\r\nContent-Disposition: form-data; name=\"chat_id\"\r\n\r\n22\r\n\
--lobstah-form-0\r\nContent-Disposition: form-data; name=\"photo\"; filename=\"a.png\"\r\nContent-Type: image/png\r\n\r\nAB\r\n\
--lobstah-form-0--\r\n";
        assert_eq!(String::from_utf8(form.body).unwrap(), want);
        assert_eq!(form.content_type, "multipart/form-data; boundary=lobstah-form-0");
    }

    #[test]
    fn the_boundary_never_occurs_in_the_payload() {
        let form = build(&[("caption", "lobstah-form-0")], &file(b"x lobstah-form-1 y")).unwrap();
        assert!(form.content_type.ends_with("lobstah-form-2"));
        let body = String::from_utf8(form.body).unwrap();
        assert_eq!(body.matches("lobstah-form-2").count(), 3);
        assert_eq!(body.matches("lobstah-form-0").count(), 1);
    }

    #[test]
    fn a_file_name_cannot_break_the_header() {
        let part = FilePart { filename: "a\"b\r\nc\\d.png", ..file(b"") };
        let body = String::from_utf8(build(&[], &part).unwrap().body).unwrap();
        assert!(body.contains("filename=\"a_b__c_d.png\""));
    }
}
