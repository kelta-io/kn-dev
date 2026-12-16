//! A ledger collection's attribute (kn-dev spec p10/04 R1, R4): which fields are the account, the
//! amount, the effective date and the dimensions, and the six system fields setting it adds.

use serde::{Deserialize, Serialize};

/// The group's id (spec p10/04 R4).
pub const ENTRY_GROUP: &str = "entryGroup";
/// The entry's position in its group, from 1.
pub const LINE: &str = "line";
/// The posting's idempotency key.
pub const POSTING_KEY: &str = "postingKey";
/// The content hash of the posting's entries.
pub const ENTRY_GROUP_HASH: &str = "entryGroupHash";
/// The transaction time of the write.
pub const POSTED_AT: &str = "postedAt";
/// The entry this one reverses.
pub const REVERSES: &str = "reverses";

/// The six reserved names, in the order setting `ledger` adds them.
pub const SYSTEM_FIELDS: [&str; 6] = [ENTRY_GROUP, LINE, POSTING_KEY, ENTRY_GROUP_HASH, POSTED_AT, REVERSES];

/// The trigger functions' names, created once by core's migration (spec p10/04 R2).
pub const GUARD_FUNCTION: &str = "kn_ledger_append_only";
/// The deferred balance function.
pub const BALANCE_FUNCTION: &str = "kn_ledger_balanced";

/// A collection's `ledger` attribute, as stored (`ledger.v1`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Ledger {
    /// The entry's account field.
    pub account: String,
    /// The `MONEY` field holding the signed amount.
    pub amount: String,
    /// The `DATE` field the entry counts from.
    pub effective_date: String,
    /// 0 to 4 more fields keying a balance.
    #[serde(default)]
    pub dimensions: Vec<String>,
}

impl Ledger {
    /// Whether `name` is one of the six reserved system field names.
    pub fn is_reserved(name: &str) -> bool {
        SYSTEM_FIELDS.contains(&name)
    }

    /// Every field the attribute names, account first, then the dimensions, the amount and the
    /// effective date.
    pub fn named_fields(&self) -> Vec<&str> {
        std::iter::once(self.account.as_str())
            .chain(self.dimensions.iter().map(String::as_str))
            .chain([self.amount.as_str(), self.effective_date.as_str()])
            .collect()
    }

    /// The balance key's fields: the account, then the dimensions.
    pub fn key_fields(&self) -> Vec<&str> {
        std::iter::once(self.account.as_str())
            .chain(self.dimensions.iter().map(String::as_str))
            .collect()
    }

    /// Reads a stored attribute: `None` for null, absent or malformed.
    pub fn from_value(value: &serde_json::Value) -> Option<Self> {
        if value.is_null() {
            return None;
        }
        serde_json::from_value(value.clone()).ok()
    }
}
