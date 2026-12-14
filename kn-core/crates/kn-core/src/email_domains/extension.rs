//! The computed attribute of `org-node-email-domains` (R1, R9): `verification`, the proof the
//! domain's owner publishes, from the server-only `recordName` and `token`.

use core_api::error::ApiError;
use core_api::extension::{Computed, RecordExtension};
use core_tenancy::domains::proof;
use futures::future::BoxFuture;
use kn_db::TenantTx;
use serde_json::{Map, Value, json};
use uuid::Uuid;

use super::store;

/// The extension.
#[derive(Debug, Default)]
pub struct EmailDomainAttributes;

/// One row's computed attributes.
pub(crate) fn attributes(row: &store::Row) -> Map<String, Value> {
    Map::from_iter([(
        "verification".to_owned(),
        json!({
            "recordName": row.record_name,
            "recordType": proof::RECORD_TYPE,
            "recordValue": proof::record_value(&row.token),
        }),
    )])
}

impl RecordExtension for EmailDomainAttributes {
    fn input_only(&self) -> &'static [&'static str] {
        &[]
    }

    fn computed<'a>(&'a self, tx: &'a mut TenantTx<'_>, ids: &'a [Uuid]) -> BoxFuture<'a, Result<Computed, ApiError>> {
        Box::pin(async move {
            let rows = store::many(tx, ids)
                .await
                .map_err(|e| ApiError::from(core_metadata::WriteError::Database(e)))?;
            let mut computed = Computed::new();
            for row in &rows {
                computed.insert(row.id, attributes(row));
            }
            Ok(computed)
        })
    }
}
