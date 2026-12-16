//! A stored audit row as the object `events.ndjson` carries and `kn_audit::verify` hashes
//! (kn-dev spec p10/19 R35, R36): one shape for the online verifier and the export, so a leaf the
//! writer stored recomputes from the columns alone.

use kn_audit::leaf::hex;
use serde_json::{Value, json};
use sqlx::Row as _;
use sqlx::postgres::PgRow;
use uuid::Uuid;

use super::via_json;

macro_rules! occurred {
    () => {
        "to_char(occurred_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"')"
    };
}

/// The tenant columns of a block's rows, in `block_pos` order (`$1` tenant, `$2` class, `$3` block).
pub const TENANT_BLOCK_SQL: &str = concat!(
    "SELECT id, ",
    occurred!(),
    " AS occurred, event_type, category, severity, actor_type, actor_kind, actor_id, \
     actor_login, user_id, target_type, target_id, target_name, client_ip, user_agent, correlation_id, \
     details, actor_via_id, actor_via_module, actor_via_kind, actor_org_node_id, actor_org_assignment_id, \
     leaf, salt, commitments, block_no, block_pos, redacted \
     FROM audit_event WHERE tenant_id = $1 AND retention_class = $2 AND block_no = $3 ORDER BY block_pos"
);

/// The platform columns of a block's rows (`$1` class, `$2` block).
pub const PLATFORM_BLOCK_SQL: &str = concat!(
    "SELECT id, ",
    occurred!(),
    " AS occurred, event_type, category, severity, actor_type, actor_kind, actor_user_id, \
     actor_tenant_id, target_tenant_id, target_type, target_id, target_name, client_ip, user_agent, \
     correlation_id, details, leaf, salt, commitments, block_no, block_pos, redacted \
     FROM platform_audit_event WHERE retention_class = $1 AND block_no = $2 ORDER BY block_pos"
);

fn bytes_hex(row: &PgRow, column: &str) -> Result<String, sqlx::Error> {
    Ok(hex(&row.try_get::<Vec<u8>, _>(column)?))
}

/// A tenant row of [`tenant_block_sql`].
pub fn tenant_row(row: &PgRow, tenant: Uuid) -> Result<Value, sqlx::Error> {
    let via_id: Option<Uuid> = row.try_get("actor_via_id")?;
    let via = via_id.map(|id| {
        via_json(
            id,
            row.try_get::<Option<String>, _>("actor_via_module")
                .ok()
                .flatten()
                .as_deref(),
            row.try_get::<Option<String>, _>("actor_via_kind")
                .ok()
                .flatten()
                .as_deref(),
        )
    });
    Ok(json!({
        "id": row.try_get::<Uuid, _>("id")?,
        "tenantId": tenant,
        "occurredAt": row.try_get::<String, _>("occurred")?,
        "eventType": row.try_get::<String, _>("event_type")?,
        "category": row.try_get::<String, _>("category")?,
        "severity": row.try_get::<String, _>("severity")?,
        "actor": {
            "type": row.try_get::<String, _>("actor_type")?,
            "kind": row.try_get::<String, _>("actor_kind")?,
            "userId": row.try_get::<Option<Uuid>, _>("actor_id")?,
            "tenantId": null,
            "via": via,
            "orgNode": row.try_get::<Option<Uuid>, _>("actor_org_node_id")?,
            "orgAssignment": row.try_get::<Option<Uuid>, _>("actor_org_assignment_id")?,
            "login": row.try_get::<Option<String>, _>("actor_login")?,
        },
        "user": row.try_get::<Option<Uuid>, _>("user_id")?,
        "target": row.try_get::<Option<String>, _>("target_type")?.map(|kind| json!({
            "type": kind,
            "id": row.try_get::<Option<String>, _>("target_id").ok().flatten(),
            "name": row.try_get::<Option<String>, _>("target_name").ok().flatten(),
        })),
        "targetTenantId": null,
        "client": {
            "ip": row.try_get::<Option<String>, _>("client_ip")?,
            "userAgent": row.try_get::<Option<String>, _>("user_agent")?,
        },
        "correlationId": row.try_get::<Option<String>, _>("correlation_id")?,
        "details": row.try_get::<Value, _>("details")?,
        "salt": bytes_hex(row, "salt")?,
        "leaf": bytes_hex(row, "leaf")?,
        "commitments": row.try_get::<Value, _>("commitments")?,
        "blockNo": row.try_get::<Option<i64>, _>("block_no")?,
        "blockPos": row.try_get::<Option<i32>, _>("block_pos")?,
        "redacted": row.try_get::<Vec<String>, _>("redacted")?,
    }))
}

/// A platform row of [`platform_block_sql`].
pub fn platform_row(row: &PgRow) -> Result<Value, sqlx::Error> {
    Ok(json!({
        "id": row.try_get::<Uuid, _>("id")?,
        "tenantId": Uuid::nil(),
        "occurredAt": row.try_get::<String, _>("occurred")?,
        "eventType": row.try_get::<String, _>("event_type")?,
        "category": row.try_get::<String, _>("category")?,
        "severity": row.try_get::<String, _>("severity")?,
        "actor": {
            "type": row.try_get::<String, _>("actor_type")?,
            "kind": row.try_get::<String, _>("actor_kind")?,
            "userId": row.try_get::<Option<Uuid>, _>("actor_user_id")?,
            "tenantId": row.try_get::<Option<Uuid>, _>("actor_tenant_id")?,
            "via": null,
            "orgNode": null,
            "orgAssignment": null,
            "login": null,
        },
        "user": null,
        "target": row.try_get::<Option<String>, _>("target_type")?.map(|kind| json!({
            "type": kind,
            "id": row.try_get::<Option<String>, _>("target_id").ok().flatten(),
            "name": row.try_get::<Option<String>, _>("target_name").ok().flatten(),
        })),
        "targetTenantId": row.try_get::<Option<Uuid>, _>("target_tenant_id")?,
        "client": {
            "ip": row.try_get::<Option<String>, _>("client_ip")?,
            "userAgent": row.try_get::<Option<String>, _>("user_agent")?,
        },
        "correlationId": row.try_get::<Option<String>, _>("correlation_id")?,
        "details": row.try_get::<Value, _>("details")?,
        "salt": bytes_hex(row, "salt")?,
        "leaf": bytes_hex(row, "leaf")?,
        "commitments": row.try_get::<Value, _>("commitments")?,
        "blockNo": row.try_get::<Option<i64>, _>("block_no")?,
        "blockPos": row.try_get::<Option<i32>, _>("block_pos")?,
        "redacted": row.try_get::<Vec<String>, _>("redacted")?,
    }))
}
