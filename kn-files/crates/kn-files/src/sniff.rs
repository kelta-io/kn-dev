//! The one sniffer and the allow-list rules (kn-dev spec p6/04 C10).
//!
//! [`sniff`] reads an object's first [`SNIFF_BYTES`] and names its type. The declared type only
//! refines a type the bytes already show (an OOXML document inside a zip, CSV inside text, a
//! mail message inside header text); it never names a type the bytes do not support. Anything
//! unrecognized, markup included, is [`OCTET_STREAM`], which no allow-list may take
//! ([`never_allowed_entry`]).

/// How many leading bytes [`sniff`] reads: the ranged `GET` of completion asks for these.
pub const SNIFF_BYTES: usize = 8192;
/// Every byte stream the sniffer does not recognize.
pub const OCTET_STREAM: &str = "application/octet-stream";

/// The three OOXML types a `[Content_Types].xml` zip may be, when declared.
pub const OOXML_TYPES: [&str; 3] = [
    "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
    "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
    "application/vnd.openxmlformats-officedocument.presentationml.presentation",
];

/// The six ODF types a zip's `mimetype` entry may name (C4).
pub const ODF_TYPES: [&str; 6] = [
    "application/vnd.oasis.opendocument.text",
    "application/vnd.oasis.opendocument.spreadsheet",
    "application/vnd.oasis.opendocument.presentation",
    "application/vnd.oasis.opendocument.text-template",
    "application/vnd.oasis.opendocument.spreadsheet-template",
    "application/vnd.oasis.opendocument.presentation-template",
];

/// Types no allow-list entry may cover: each can run in, or render as, a document of a browser,
/// or is every unrecognized byte stream (C10).
pub const NEVER_ALLOWED: [&str; 13] = [
    "text/html",
    "application/xhtml+xml",
    "image/svg+xml",
    "text/xml",
    "application/xml",
    "text/javascript",
    "application/javascript",
    "text/css",
    "application/x-msdownload",
    "application/vnd.microsoft.portable-executable",
    "application/x-executable",
    "application/x-mach-binary",
    OCTET_STREAM,
];

fn starts(bytes: &[u8], signature: &[u8]) -> bool {
    bytes.starts_with(signature)
}

fn at(bytes: &[u8], offset: usize, ascii: &[u8]) -> bool {
    bytes
        .get(offset..offset + ascii.len())
        .is_some_and(|window| window == ascii)
}

fn u16_le(bytes: &[u8], offset: usize) -> Option<usize> {
    let b = bytes.get(offset..offset + 2)?;
    Some(usize::from(u16::from_le_bytes([b[0], b[1]])))
}

fn u32_le(bytes: &[u8], offset: usize) -> Option<usize> {
    let b = bytes.get(offset..offset + 4)?;
    usize::try_from(u32::from_le_bytes([b[0], b[1], b[2], b[3]])).ok()
}

/// The type of a zip by its first entry: OOXML when the first entry is `[Content_Types].xml` and
/// the declared type is one of the three; the ODF type a stored `mimetype` entry names, when it is
/// one of the six; `application/zip` otherwise.
fn zip(head: &[u8], declared: &str) -> &'static str {
    const ZIP: &str = "application/zip";
    if !starts(head, b"PK\x03\x04") {
        return ZIP;
    }
    let (Some(name_len), Some(extra_len)) = (u16_le(head, 26), u16_le(head, 28)) else {
        return ZIP;
    };
    let Some(name) = head.get(30..30 + name_len) else {
        return ZIP;
    };
    if name == b"[Content_Types].xml" {
        return OOXML_TYPES
            .into_iter()
            .find(|t| *t == declared)
            .unwrap_or(ZIP);
    }
    if name == b"mimetype" {
        // The ODF rule: the entry is stored (method 0), so its bytes follow the header as is.
        let stored = u16_le(head, 8) == Some(0);
        let start = 30 + name_len + extra_len;
        let content = u32_le(head, 18).and_then(|len| head.get(start..start + len));
        if let (true, Some(content)) = (stored, content) {
            return ODF_TYPES
                .into_iter()
                .find(|t| t.as_bytes() == content)
                .unwrap_or(ZIP);
        }
    }
    ZIP
}

/// An ISO base media file (`ftyp` at offset 4): its major brand.
fn ftyp(head: &[u8]) -> &'static str {
    match head.get(8..12) {
        Some(b"qt  ") => "video/quicktime",
        Some(b"heic" | b"heix") => "image/heic",
        _ => "video/mp4",
    }
}

/// `head` is UTF-8, allowing a sequence cut at the end of a full window.
fn utf8(head: &[u8]) -> bool {
    match std::str::from_utf8(head) {
        Ok(_) => true,
        // A character split by the window's end: the bytes before it are valid and at most three
        // bytes remain, which a longer read would complete.
        Err(error) => {
            error.error_len().is_none()
                && head.len() >= SNIFF_BYTES
                && head.len() - error.valid_up_to() < 4
        }
    }
}

/// After a UTF-8 byte-order mark and ASCII whitespace, the first byte is `<`: markup, which a
/// browser skips the same bytes to find.
fn leading_markup(head: &[u8]) -> bool {
    let rest = head.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(head);
    rest.iter()
        .find(|b| !b.is_ascii_whitespace())
        .is_some_and(|b| *b == b'<')
}

/// The first line is a header field: `^[!-9;-~]+:` (RFC 5322 field name, then the colon).
fn header_line(head: &[u8]) -> bool {
    let name_len = head
        .iter()
        .take_while(|b| matches!(**b, b'!'..=b'9' | b';'..=b'~'))
        .count();
    name_len > 0 && head.get(name_len) == Some(&b':')
}

/// The type the first bytes of an object show (C10). `head` is at most [`SNIFF_BYTES`];
/// `declared` is the attachment's cleaned `declaredType`.
pub fn sniff(head: &[u8], declared: &str) -> &'static str {
    let head = &head[..head.len().min(SNIFF_BYTES)];
    if head.is_empty() {
        return OCTET_STREAM;
    }
    let binary: &[(&[u8], &'static str)] = &[
        (b"\x89PNG\r\n\x1a\n", "image/png"),
        (b"\xFF\xD8\xFF", "image/jpeg"),
        (b"GIF8", "image/gif"),
        (b"%PDF-", "application/pdf"),
        (b"\x1F\x8B", "application/gzip"),
        (b"BZh", "application/x-bzip2"),
        (b"\xFD7zXZ\x00", "application/x-xz"),
        (b"7z\xBC\xAF\x27\x1C", "application/x-7z-compressed"),
        (b"Rar!\x1A\x07", "application/vnd.rar"),
        (b"ID3", "audio/mpeg"),
        (b"\xFF\xFB", "audio/mpeg"),
        (b"OggS", "application/ogg"),
        (b"{\\rtf", "application/rtf"),
        (b"\xD0\xCF\x11\xE0", "application/vnd.ms-office"),
        (b"MZ", "application/vnd.microsoft.portable-executable"),
        (b"\x7FELF", "application/x-executable"),
        (b"\xCA\xFE\xBA\xBE", "application/x-mach-binary"),
        (b"\xCF\xFA\xED\xFE", "application/x-mach-binary"),
        (b"II\x2A\x00", "image/tiff"),
        (b"MM\x00\x2A", "image/tiff"),
        (b"\x00\x00\x01\x00", "image/x-icon"),
    ];
    if starts(head, b"RIFF") && at(head, 8, b"WEBP") {
        return "image/webp";
    }
    if starts(head, b"RIFF") && at(head, 8, b"WAVE") {
        return "audio/wav";
    }
    if starts(head, b"PK\x03\x04") || starts(head, b"PK\x05\x06") {
        return zip(head, declared);
    }
    // `BM`, then the file size, then four reserved zero bytes: text that starts `BM` is not one.
    if starts(head, b"BM") && at(head, 6, b"\x00\x00\x00\x00") {
        return "image/bmp";
    }
    if at(head, 4, b"ftyp") {
        return ftyp(head);
    }
    if let Some((_, kind)) = binary.iter().find(|(sig, _)| starts(head, sig)) {
        return kind;
    }
    let nul = head.contains(&0);
    if declared == "message/rfc822" && !nul && header_line(head) {
        // Mail is 8-bit: a header line and no NUL is enough, UTF-8 or not (p6/05 C14).
        return "message/rfc822";
    }
    if !nul && utf8(head) && !leading_markup(head) {
        return if declared == "text/csv" {
            "text/csv"
        } else {
            "text/plain"
        };
    }
    OCTET_STREAM
}

/// A `type/subtype` or `type/*` allow-list entry, lowercased; `None` when it is neither.
pub fn parse_entry(entry: &str) -> Option<(String, String)> {
    let (top, sub) = entry.split_once('/')?;
    let token = |s: &str| {
        !s.is_empty()
            && s.bytes().all(|b| {
                b.is_ascii_alphanumeric()
                    || matches!(
                        b,
                        b'!' | b'#' | b'$' | b'&' | b'-' | b'^' | b'_' | b'.' | b'+'
                    )
            })
    };
    let top_ok = token(top) || top == "*";
    let sub_ok = token(sub) || sub == "*";
    (top_ok && sub_ok && !(top == "*" && sub != "*"))
        .then(|| (top.to_ascii_lowercase(), sub.to_ascii_lowercase()))
}

/// `kind` (`type/subtype`) matches the entry.
pub fn entry_matches(entry: &str, kind: &str) -> bool {
    let (Some((top, sub)), Some((kind_top, kind_sub))) = (parse_entry(entry), kind.split_once('/'))
    else {
        return false;
    };
    (top == "*" || top == kind_top) && (sub == "*" || sub == kind_sub)
}

/// `kind` is allowed by the list.
pub fn allowed(list: &[String], kind: &str) -> bool {
    list.iter().any(|entry| entry_matches(entry, kind))
}

/// The never-allowed type the entry covers, if any: `*/*`, `text/*`, `image/*` and
/// `application/*` each cover one; `video/*` and `audio/*` none.
pub fn never_allowed_entry(entry: &str) -> Option<&'static str> {
    NEVER_ALLOWED
        .into_iter()
        .find(|kind| entry_matches(entry, kind))
}

/// The declared type, normalized: lowercased, parameters and whitespace dropped. `None` when it is
/// not `type/subtype`.
pub fn normalize_declared(declared: &str) -> Option<String> {
    let bare = declared.split(';').next()?.trim().to_ascii_lowercase();
    let (top, sub) = parse_entry(&bare)?;
    (top != "*" && sub != "*").then(|| format!("{top}/{sub}"))
}

#[cfg(test)]
mod tests;
