//! Receipts (kn-dev spec p10/13 R46): a provider's later outcome of a message a connector sent.
//! Both ways in end here: a module that holds a provider's webhook reports through the port
//! `kn-notify.deliveries` `report`; the connector's signed inbound webhook reaches the same
//! handler through [`apply`]. A receipt moves `SENT` to `DELIVERED` or `BOUNCED` and never back;
//! a receipt for a delivery already in a different final state is ignored and counted.

use kn_db::TenantTx;
use sqlx::Row as _;
use uuid::Uuid;

/// A static storage error; database diagnostics may contain data and are dropped.
pub type Error = crate::store::Error;

/// What a receipt reports.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reported {
    /// It arrived.
    Delivered,
    /// It could not arrive.
    Bounced,
}

impl Reported {
    /// The status it moves a delivery to.
    pub fn status(self) -> &'static str {
        match self {
            Self::Delivered => "DELIVERED",
            Self::Bounced => "BOUNCED",
        }
    }
    /// Reads `DELIVERED` or `BOUNCED`.
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "DELIVERED" => Some(Self::Delivered),
            "BOUNCED" => Some(Self::Bounced),
            _ => None,
        }
    }
}

/// What became of a receipt.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// `SENT` moved to the reported status.
    Applied,
    /// The delivery is already in the reported status: a redelivered receipt, idempotent.
    Repeated,
    /// The delivery is final in another state (or not sent yet): ignored and counted.
    Ignored,
    /// No such delivery in the tenant.
    Unknown,
}

impl Outcome {
    /// The metric label (R57).
    pub fn label(self) -> &'static str {
        match self {
            Self::Applied => "applied",
            Self::Repeated => "repeated",
            Self::Ignored => "ignored",
            Self::Unknown => "unknown",
        }
    }
}

/// An allowlisted error code (R45): upper-case letters, digits and `_`, at most 40 characters.
pub fn code_of(code: Option<&str>) -> Option<String> {
    code.filter(|code| {
        !code.is_empty()
            && code.len() <= 40
            && code
                .bytes()
                .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_')
    })
    .map(str::to_owned)
}

/// Applies a receipt to one delivery in the tenant of `tx`.
pub async fn apply(
    tx: &mut TenantTx<'_>,
    delivery: Uuid,
    reported: Reported,
    code: Option<&str>,
) -> Result<Outcome, Error> {
    let tenant = tx.tenant().as_uuid();
    let moved = sqlx::query(
        "UPDATE notify.channel_message SET status=$3, delivered_at=CASE WHEN $3='DELIVERED' THEN clock_timestamp() END, last_error=$4 WHERE tenant_id=$1 AND id=$2 AND status='SENT'",
    )
    .bind(tenant)
    .bind(delivery)
    .bind(reported.status())
    .bind(code_of(code))
    .execute(tx.conn())
    .await?
    .rows_affected();
    let outcome = if moved > 0 {
        Outcome::Applied
    } else {
        let row =
            sqlx::query("SELECT status FROM notify.channel_message WHERE tenant_id=$1 AND id=$2")
                .bind(tenant)
                .bind(delivery)
                .fetch_optional(tx.conn())
                .await?;
        match row {
            None => Outcome::Unknown,
            Some(row) if row.try_get::<String, _>("status")? == reported.status() => {
                Outcome::Repeated
            }
            Some(_) => Outcome::Ignored,
        }
    };
    crate::metrics::receipt(reported.status(), outcome.label());
    Ok(outcome)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// R46: only the two reportable statuses parse; the code is an allowlisted token.
    #[test]
    fn statuses_and_codes() {
        assert_eq!(Reported::parse("DELIVERED"), Some(Reported::Delivered));
        assert_eq!(Reported::parse("BOUNCED"), Some(Reported::Bounced));
        for bad in ["SENT", "FAILED", "delivered", ""] {
            assert_eq!(Reported::parse(bad), None, "{bad}");
        }
        assert_eq!(
            code_of(Some("UNREACHABLE_NUMBER")).as_deref(),
            Some("UNREACHABLE_NUMBER")
        );
        for bad in ["lowercase", "has space", "", &"A".repeat(41)] {
            assert_eq!(code_of(Some(bad)), None, "{bad}");
        }
    }
}
