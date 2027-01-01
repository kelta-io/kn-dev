//! Files attached to mail (kn-dev spec p11/05 R20 to R25). **Security path.** A sender names a file
//! of its owner, core; it never sends bytes, nor an address to fetch. Only core itself may name one.
//! The bytes are read right before each attempt, for the person the mail goes to, and are kept
//! nowhere: not in the queue, the database or a log. A mail goes with all of its files or not at all.
//!
//! Kn-dev spec p11/06 R17, R20 adds the files of one delivery of a report, for a person or for an
//! address of nobody here. Its chart is shown in the text, where the template says `cid:chart`.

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
/// The port version that has the files of a report delivery (kn-dev spec p11/06 R20).
pub const DELIVERY_SINCE: u64 = 6;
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
    /// Core's file of one delivery of a report (kn-dev spec p11/06 R20).
    ReportDelivery,
}

/// Which file of a delivery.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Part {
    /// The report on paper.
    Pdf,
    /// The workbook.
    Xlsx,
    /// The rows as text.
    Csv,
    /// The first chart, a picture in the text.
    Chart,
}

impl Part {
    /// Its name in core's route.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Pdf => "pdf",
            Self::Xlsx => "xlsx",
            Self::Csv => "csv",
            Self::Chart => "chart",
        }
    }

    fn media_type(self) -> &'static str {
        match self {
            Self::Pdf => PDF,
            Self::Xlsx => WORKBOOK,
            Self::Csv => CSV,
            Self::Chart => PNG,
        }
    }
}

/// A file by its name and id. No Debug: its name is the title of a report.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Reference {
    kind: Kind,
    id: Uuid,
    /// A delivery's file has one, a report's own file has none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    part: Option<Part>,
    name: String,
}

impl Reference {
    /// Whether core made it for a person of the workspace alone: a mail to an address cannot have it.
    pub fn needs_user(&self) -> bool {
        self.kind == Kind::ReportFile
    }
}

/// A file as it was read. No Debug.
pub struct File {
    /// The name the mail shows.
    pub name: String,
    /// What its owner said it is, one of [`MEDIA_TYPES`].
    pub media_type: &'static str,
    /// Its bytes.
    pub bytes: Vec<u8>,
    /// The content id the text shows it by; `None` for a file beside the text.
    pub shown_as: Option<&'static str>,
}

const PDF: &str = "application/pdf";
const WORKBOOK: &str = "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet";
const CSV: &str = "text/csv; charset=utf-8";
const PNG: &str = "image/png";
/// What a mail may carry beside its text (R23).
const MEDIA_TYPES: [&str; 3] = [PDF, WORKBOOK, CSV];
/// The content id of a delivery's chart (kn-dev spec p11/06 R17).
pub const CHART: &str = "chart";

/// The files `value` names in a call of port version `version`, or the code of what is wrong with
/// it, at its pointer.
pub fn parse(value: Value, version: u64) -> Result<Vec<Reference>, String> {
    let Value::Array(items) = value else {
        return Err(format!("type at /{MEMBER}"));
    };
    if items.is_empty() || items.len() > MOST {
        return Err(format!("size at /{MEMBER}"));
    }
    let files = items
        .into_iter()
        .enumerate()
        .map(|(at, item)| {
            let file: Reference =
                serde_json::from_value(item).map_err(|_| format!("format at /{MEMBER}/{at}"))?;
            let whole = match file.kind {
                Kind::ReportFile => file.part.is_none(),
                Kind::ReportDelivery => version >= DELIVERY_SINCE && file.part.is_some(),
            };
            if !whole {
                return Err(format!("format at /{MEMBER}/{at}"));
            }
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
        .collect::<Result<Vec<_>, _>>()?;
    // One content id names one picture.
    let charts = files.iter().filter(|file| file.part == Some(Part::Chart));
    if charts.count() > 1 {
        return Err(format!("unique at /{MEMBER}"));
    }
    Ok(files)
}

/// The known type `said` is, when `bytes` start as one does: PDF, a workbook and a picture by their
/// first bytes, CSV by being UTF-8 text. Of a delivery's file it is the one its `part` has; a picture
/// is never anything but a delivery's chart.
fn media_type(part: Option<Part>, said: &str, bytes: &[u8]) -> Option<&'static str> {
    let known = match part {
        Some(part) => Some(part.media_type()).filter(|known| *known == said)?,
        None => MEDIA_TYPES.into_iter().find(|known| *known == said)?,
    };
    let is_one = match known {
        PDF => bytes.starts_with(b"%PDF-"),
        CSV => std::str::from_utf8(bytes).is_ok_and(|text| !text.contains('\0')),
        PNG => bytes.starts_with(b"\x89PNG\r\n\x1a\n"),
        _ => bytes.starts_with(b"PK\x03\x04"),
    };
    is_one.then_some(known)
}

/// Every file of `references`, for `recipient` (`None`: the mail goes to an address), together within `most` bytes; each read has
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
    let mut files = Vec::with_capacity(references.len());
    let mut left = most;
    for reference in references {
        let read = match (reference.kind, reference.part, recipient) {
            (Kind::ReportFile, None, Some(recipient)) => {
                core.report_file(tenant, reference.id, recipient, timeout, left)
                    .await
            }
            (Kind::ReportDelivery, Some(part), recipient) => {
                core.report_delivery_file(tenant, reference.id, part, recipient, timeout, left)
                    .await
            }
            _ => Err(FileError::Gone),
        };
        let (said, bytes) = read.map_err(|error| match error {
            FileError::Gone => Failure::AttachmentUnavailable,
            FileError::TooLarge => Failure::TooLarge,
            FileError::Unavailable => Failure::AttachmentUnread,
        })?;
        left = left.saturating_sub(bytes.len());
        files.push(File {
            name: reference.name.clone(),
            media_type: media_type(reference.part, &said, &bytes)
                .ok_or(Failure::AttachmentUnavailable)?,
            bytes,
            shown_as: (reference.part == Some(Part::Chart)).then_some(CHART),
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
        assert_eq!(parse(json!([file]), SINCE).unwrap_or_default().len(), 1);
        assert!(parse(Value::Array(vec![file.clone(); 5]), SINCE).is_ok());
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
            assert_eq!(
                parse(wrong.clone(), DELIVERY_SINCE).err().as_deref(),
                Some(code),
                "{wrong}"
            );
        }
    }

    /// Spec p11/06 R20: a delivery's file names its part, from version 6; one chart at most; what is
    /// stored reads back as it was.
    #[test]
    fn a_deliverys_file_names_its_part() {
        let file = |part: &str| json!({"kind": "report-delivery", "id": ID, "part": part, "name": "Won deals"});
        let all = json!([file("chart"), file("pdf"), file("xlsx"), file("csv")]);
        let read = parse(all.clone(), DELIVERY_SINCE).unwrap();
        assert!(read.iter().all(|file| !file.needs_user()));
        assert_eq!(serde_json::to_value(&read).unwrap(), all);
        for (wrong, version, code) in [
            (json!([file("pdf")]), SINCE, "format at /attachments/0"),
            (
                json!([file("html")]),
                DELIVERY_SINCE,
                "format at /attachments/0",
            ),
            (
                json!([{"kind": "report-delivery", "id": ID, "name": "a.pdf"}]),
                DELIVERY_SINCE,
                "format at /attachments/0",
            ),
            (
                json!([{"kind": "report-file", "id": ID, "part": "pdf", "name": "a.pdf"}]),
                DELIVERY_SINCE,
                "format at /attachments/0",
            ),
            (
                json!([file("chart"), file("chart")]),
                DELIVERY_SINCE,
                "unique at /attachments",
            ),
        ] {
            assert_eq!(
                parse(wrong.clone(), version).err().as_deref(),
                Some(code),
                "{wrong}"
            );
        }
    }

    /// R23: what it says it is, its first bytes say too.
    #[test]
    fn a_type_is_checked_against_the_bytes() {
        let [pdf, workbook, csv] = MEDIA_TYPES;
        let picture = b"\x89PNG\r\n\x1a\n....";
        assert_eq!(media_type(None, pdf, b"%PDF-1.7"), Some(pdf));
        assert_eq!(media_type(None, workbook, b"PK\x03\x04.."), Some(workbook));
        assert_eq!(
            media_type(None, csv, "\u{feff}Région\r\n".as_bytes()),
            Some(csv)
        );
        assert_eq!(media_type(Some(Part::Chart), PNG, picture), Some(PNG));
        assert_eq!(media_type(Some(Part::Pdf), pdf, b"%PDF-1.7"), Some(pdf));
        // A delivery's file is what its part is; a report's own file is never a picture.
        for (part, said, bytes) in [
            (None, PNG, &picture[..]),
            (Some(Part::Pdf), PNG, picture),
            (Some(Part::Chart), pdf, b"%PDF-1.7"),
            (Some(Part::Chart), PNG, b"<svg>"),
        ] {
            assert_eq!(media_type(part, said, bytes), None, "{part:?} {said}");
        }
        for (said, bytes) in [
            (pdf, &b"<html>"[..]),
            (workbook, b"%PDF-1.7"),
            (csv, b"\xff\xfe\x00"),
            (csv, b"PK\x03\x04\x00"),
            ("text/html", b"<html>"),
            ("application/octet-stream", b"%PDF-1.7"),
        ] {
            assert_eq!(media_type(None, said, bytes), None, "{said}");
        }
    }
}
