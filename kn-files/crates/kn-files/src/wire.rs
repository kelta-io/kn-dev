//! The wire ids kn-files serves and takes (kn-dev spec p10/09 R40): an attachment is `att_…`, a
//! download link `adl_…`, a creator `usr_…` or `tmo_…`. The prefixes are the register's
//! (`kn-protocol/ids.yaml`) and the system collections'; the codec is `kn-wire-id`.

use kn_wire_id::{Prefix, decode_as, encode};
use uuid::Uuid;

/// `attachments`.
pub const ATTACHMENT: &str = "att";
/// `attachment-download-links`.
pub const LINK: &str = "adl";
/// `users`.
pub const USER: &str = "usr";
/// `tenant-modules`.
pub const MODULE: &str = "tmo";

/// `id` as the wire id of `prefix`.
///
/// # Panics
/// Never for the constants above.
#[must_use]
pub fn wire(prefix: &str, id: Uuid) -> String {
    match Prefix::parse(prefix) {
        Some(prefix) => encode(prefix, id),
        None => id.to_string(),
    }
}

/// The stored id of a wire id of `prefix`; `None` for a malformed, wrong-prefix or bare id.
#[must_use]
pub fn stored(prefix: &str, text: &str) -> Option<Uuid> {
    decode_as(Prefix::parse(prefix)?, text).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// R40: an attachment id goes both ways and refuses a bare UUID and another prefix.
    #[test]
    fn attachment_ids_round_trip() {
        let id = Uuid::now_v7();
        let text = wire(ATTACHMENT, id);
        assert!(text.starts_with("att_"));
        assert_eq!(stored(ATTACHMENT, &text), Some(id));
        assert_eq!(stored(ATTACHMENT, &id.to_string()), None);
        assert_eq!(stored(LINK, &text), None);
    }
}
