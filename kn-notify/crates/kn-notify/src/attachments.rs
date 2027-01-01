//! Files attached to mail (kn-dev spec p11/05 R20 to R25). **Security path.** A sender names a file
//! of its owner, core; it never sends bytes, nor an address to fetch. Only core itself may name one.
//! The bytes are read right before each attempt, for the person the mail goes to, and are kept
//! nowhere: not in the queue, the database or a log. A mail goes with all of its files or not at all.

use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

use crate::core_client::{Client, FileError};
use crate::delivery::Failure;

/// The member of the port's `notify` input.
pub const MEMBER: &str = "attachments";
/// The port version that has them.
pub const SINCE: u64 = 5;
/// The one caller that may name files (R23): core, as it signs its own calls.
pub const CALLER: &str = "kn-core";
/// The most files of one mail.
const MOST: usize = 5;
const NAME: usize = 200;

/// Whose file it is.
#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Kind {
    /// Core's file of a report.
    ReportFile,
}

/// A file by its name and id. No Debug: its name is the title of a report.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Reference {
    kind: Kind,
    id: Uuid,
    name: String,
}

/// A file as it was read. No Debug.
pub struct File {
    /// The name the mail shows.
    pub name: String,
    /// What its owner said it is, one of [`MEDIA_TYPES`].
    pub media_type: &'static str,
    /// Its bytes.
    pub bytes: Vec<u8>,
}

/// What a mail may carry (R23).
const MEDIA_TYPES: [&str; 3] = [
    "application/pdf",
    "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
    "text/csv; charset=utf-8",
];

/// The files `value` names, or the code of what is wrong with it, at its pointer.
pub fn parse(value: Value) -> Result<Vec<Reference>, String> {
    let Value::Array(items) = value else {
        return Err(format!("type at /{MEMBER}"));
    };
    if items.is_empty() || items.len() > MOST {
        return Err(format!("size at /{MEMBER}"));
    }
    items
        .into_iter()
        .enumerate()
        .map(|(at, item)| {
            let file: Reference =
                serde_json::from_value(item).map_err(|_| format!("format at /{MEMBER}/{at}"))?;
            let named = !file.name.trim().is_empty()
                && file.name.chars().count() <= NAME
                && !file
                    .name
                    .contains(|c: char| c.is_control() || matches!(c, '/' | '\\'));
            if named {
                Ok(file)
            } else {
                Err(format!("format at /{MEMBER}/{at}/name"))
            }
        })
        .collect()
}

/// The known type `said` is, when `bytes` start as one does: PDF and a workbook by their first
/// bytes, CSV by being UTF-8 text.
fn media_type(said: &str, bytes: &[u8]) -> Option<&'static str> {
    let known = MEDIA_TYPES.into_iter().find(|known| *known == said)?;
    let is_one = match known {
        "application/pdf" => bytes.starts_with(b"%PDF-"),
        "text/csv; charset=utf-8" => {
            std::str::from_utf8(bytes).is_ok_and(|text| !text.contains('\0'))
        }
        _ => bytes.starts_with(b"PK\x03\x04"),
    };
    is_one.then_some(known)
}

/// Every file of `references`, for `recipient`, together within `most` bytes; each read has
/// `timeout`. One that is not there any more, or is not what it says, fails the mail for good; an
/// owner that does not answer lets the attempt be tried again (R22).
pub async fn read(
    core: &Client,
    tenant: Uuid,
    recipient: Option<Uuid>,
    references: &[Reference],
    most: usize,
    timeout: Duration,
) -> Result<Vec<File>, Failure> {
    if references.is_empty() {
        return Ok(Vec::new());
    }
    let recipient = recipient.ok_or(Failure::AttachmentUnavailable)?;
    let mut files = Vec::with_capacity(references.len());
    let mut left = most;
    for reference in references {
        let Kind::ReportFile = reference.kind;
        let (said, bytes) = core
            .report_file(tenant, reference.id, recipient, timeout, left)
            .await
            .map_err(|error| match error {
                FileError::Gone => Failure::AttachmentUnavailable,
                FileError::TooLarge => Failure::TooLarge,
                FileError::Unavailable => Failure::AttachmentUnread,
            })?;
        left = left.saturating_sub(bytes.len());
        files.push(File {
            name: reference.name.clone(),
            media_type: media_type(&said, &bytes).ok_or(Failure::AttachmentUnavailable)?,
            bytes,
        });
    }
    Ok(files)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use serde_json::json;

    use super::*;

    const ID: &str = "019a3d6e-5f00-7c3a-9b1e-4d2f8a6c0e01";

    /// R20: a file is a kind, an id and a name, and nothing else.
    #[test]
    fn a_file_is_named_and_nothing_more() {
        let file = json!({"kind": "report-file", "id": ID, "name": "Won deals 2026-12-30.pdf"});
        assert_eq!(parse(json!([file])).unwrap_or_default().len(), 1);
        assert!(parse(Value::Array(vec![file.clone(); 5])).is_ok());
        for (wrong, code) in [
            (json!({}), "type at /attachments"),
            (json!([]), "size at /attachments"),
            (Value::Array(vec![file.clone(); 6]), "size at /attachments"),
            (
                json!([{"kind": "report-file", "id": ID}]),
                "format at /attachments/0",
            ),
            (
                json!([{"kind": "url", "id": ID, "name": "a.pdf"}]),
                "format at /attachments/0",
            ),
            (
                json!([file, {"kind": "report-file", "id": ID, "name": "a.pdf", "url": "https://x.example"}]),
                "format at /attachments/1",
            ),
            (
                json!([{"kind": "report-file", "id": ID, "name": "a.pdf\r\nBcc: b@example.com"}]),
                "format at /attachments/0/name",
            ),
            (
                json!([{"kind": "report-file", "id": ID, "name": "../a.pdf"}]),
                "format at /attachments/0/name",
            ),
            (
                json!([{"kind": "report-file", "id": ID, "name": " "}]),
                "format at /attachments/0/name",
            ),
        ] {
            assert_eq!(parse(wrong.clone()).err().as_deref(), Some(code), "{wrong}");
        }
    }

    /// R23: what it says it is, its first bytes say too.
    #[test]
    fn a_type_is_checked_against_the_bytes() {
        let [pdf, workbook, csv] = MEDIA_TYPES;
        assert_eq!(media_type(pdf, b"%PDF-1.7"), Some(pdf));
        assert_eq!(media_type(workbook, b"PK\x03\x04.."), Some(workbook));
        assert_eq!(media_type(csv, "\u{feff}Région\r\n".as_bytes()), Some(csv));
        for (said, bytes) in [
            (pdf, &b"<html>"[..]),
            (workbook, b"%PDF-1.7"),
            (csv, b"\xff\xfe\x00"),
            (csv, b"PK\x03\x04\x00"),
            ("text/html", b"<html>"),
            ("application/octet-stream", b"%PDF-1.7"),
        ] {
            assert_eq!(media_type(said, bytes), None, "{said}");
        }
    }
}
