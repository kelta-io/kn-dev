//! The computed attributes of `org-node-domains` (R3, R9, R15): `verification` (the proof a
//! customer publishes, from the server-only `recordName` and `token`), `routing` (the CNAME
//! target, `domains.routing-target`) and `certificate` (the mirrored certificate state).

use core_api::error::ApiError;
use core_api::extension::{Computed, RecordExtension};
use core_tenancy::domains::proof;
use futures::future::BoxFuture;
use kn_db::TenantTx;
use serde_json::{Map, Value, json};
use uuid::Uuid;

use super::{Domains, store};

/// The extension over the domains' state.
pub struct DomainAttributes {
    domains: Domains,
}

impl DomainAttributes {
    /// The extension.
    pub fn new(domains: Domains) -> Self {
        Self { domains }
    }
}

/// One row's computed attributes.
pub(crate) fn attributes(row: &store::Row, cname: Option<&str>) -> Map<String, Value> {
    let error = row
        .certificate_error_type
        .as_ref()
        .map(|kind| json!({ "type": kind, "detail": row.certificate_error_detail }));
    Map::from_iter([
        (
            "verification".to_owned(),
            json!({
                "recordName": row.record_name,
                "recordType": proof::RECORD_TYPE,
                "recordValue": proof::record_value(&row.token),
            }),
        ),
        ("routing".to_owned(), json!({ "cnameTarget": cname })),
        (
            "certificate".to_owned(),
            json!({
                "status": row.certificate_status,
                "notAfter": row.certificate_not_after_us.map(|us| store::at(us).to_string()),
                "error": error,
            }),
        ),
    ])
}

impl RecordExtension for DomainAttributes {
    fn input_only(&self) -> &'static [&'static str] {
        &[]
    }

    fn computed<'a>(&'a self, tx: &'a mut TenantTx<'_>, ids: &'a [Uuid]) -> BoxFuture<'a, Result<Computed, ApiError>> {
        Box::pin(async move {
            let rows = store::many(tx, ids)
                .await
                .map_err(|e| ApiError::from(core_metadata::WriteError::Database(e)))?;
            let cname = self.domains.routing_target();
            let mut computed = Computed::new();
            for row in &rows {
                computed.insert(row.id, attributes(row, cname.as_deref()));
            }
            Ok(computed)
        })
    }
}
