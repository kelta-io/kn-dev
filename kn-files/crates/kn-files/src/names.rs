//! Attachment names (kn-dev spec p6/04 → The attachment): the cleaning rule, and the
//! `Content-Disposition` a download link signs (→ Download, RFC 6266 and RFC 5987).
use unicode_normalization::UnicodeNormalization as _;

/// The longest cleaned name, in characters.
pub const MAX_NAME_CHARS: usize = 255;

/// Why a name was refused, as the JSON:API error's code.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NameError {
    /// Nothing is left after cleaning.
    Empty,
    /// More than [`MAX_NAME_CHARS`] characters after cleaning.
    TooLong,
}

fn removed(c: char) -> bool {
    c.is_control()
        || ('\u{202A}'..='\u{202E}').contains(&c)
        || ('\u{2066}'..='\u{2069}').contains(&c)
}

/// The cleaned name: Unicode NFC, any path before the last `/` or `\` removed, control characters
/// and bidi overrides removed.
///
/// # Errors
/// [`NameError`]: empty, or longer than [`MAX_NAME_CHARS`].
pub fn clean(name: &str) -> Result<String, NameError> {
    let normalized: String = name.nfc().collect();
    let base = normalized.rsplit(['/', '\\']).next().unwrap_or_default();
    let cleaned: String = base.chars().filter(|c| !removed(*c)).collect();
    match cleaned.chars().count() {
        0 => Err(NameError::Empty),
        n if n > MAX_NAME_CHARS => Err(NameError::TooLong),
        _ => Ok(cleaned),
    }
}

/// RFC 5987 `attr-char`: kept as is in `filename*`.
fn attr_char(b: u8) -> bool {
    b.is_ascii_alphanumeric()
        || matches!(
            b,
            b'!' | b'#' | b'$' | b'&' | b'+' | b'-' | b'.' | b'^' | b'_' | b'`' | b'|' | b'~'
        )
}

/// `attachment; filename="<ASCII fallback>"; filename*=UTF-8''<RFC 5987 encoding>`. The fallback
/// keeps printable ASCII other than `"` and `\`, and is `attachment` when nothing is left.
pub fn content_disposition(name: &str) -> String {
    let fallback: String = name
        .chars()
        .filter(|c| matches!(*c, ' '..='~') && *c != '"' && *c != '\\')
        .collect();
    let fallback = if fallback.trim().is_empty() {
        "attachment".to_owned()
    } else {
        fallback
    };
    let mut encoded = String::with_capacity(name.len() * 3);
    for b in name.bytes() {
        if attr_char(b) {
            encoded.push(char::from(b));
        } else {
            encoded.push_str(&format!("%{b:02X}"));
        }
    }
    format!("attachment; filename=\"{fallback}\"; filename*=UTF-8''{encoded}")
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn cleaning() {
        // NFC: a decomposed é becomes one character.
        assert_eq!(clean("e\u{301}.txt").unwrap(), "\u{e9}.txt");
        // The path before the last separator goes, either kind.
        assert_eq!(clean("../../etc/passwd").unwrap(), "passwd");
        assert_eq!(clean("C:\\Users\\x\\report.pdf").unwrap(), "report.pdf");
        assert_eq!(clean("a/b\\c.txt").unwrap(), "c.txt");
        // Control characters and bidi overrides go.
        assert_eq!(clean("in\u{0}voice\r\n.pdf").unwrap(), "invoice.pdf");
        assert_eq!(clean("photo\u{202E}gpj.exe").unwrap(), "photogpj.exe");
        assert_eq!(clean("\u{2066}a\u{2069}").unwrap(), "a");
        // Empty after cleaning, or too long.
        assert_eq!(clean("dir/"), Err(NameError::Empty));
        assert_eq!(clean("\u{202A}\u{7}"), Err(NameError::Empty));
        assert_eq!(clean(&"x".repeat(255)).unwrap().len(), 255);
        assert_eq!(clean(&"x".repeat(256)), Err(NameError::TooLong));
        assert_eq!(clean(&"é".repeat(255)).unwrap().chars().count(), 255);
    }

    #[test]
    fn content_disposition_vectors() {
        assert_eq!(
            content_disposition("report.pdf"),
            "attachment; filename=\"report.pdf\"; filename*=UTF-8''report.pdf"
        );
        assert_eq!(
            content_disposition("na\u{ef}ve r\u{e9}sum\u{e9}.pdf"),
            "attachment; filename=\"nave rsum.pdf\"; filename*=UTF-8''na%C3%AFve%20r%C3%A9sum%C3%A9.pdf"
        );
        assert_eq!(
            content_disposition("a\"b\\c;d.txt"),
            "attachment; filename=\"abc;d.txt\"; filename*=UTF-8''a%22b%5Cc%3Bd.txt"
        );
        assert_eq!(
            content_disposition("\u{65e5}\u{672c}"),
            "attachment; filename=\"attachment\"; filename*=UTF-8''%E6%97%A5%E6%9C%AC"
        );
    }
}
