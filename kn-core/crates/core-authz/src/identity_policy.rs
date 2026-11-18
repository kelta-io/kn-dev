//! Authoritative P2/17 policy admissions. All values and provenance are selected by one SQL
//! snapshot, outside Identity's final transaction. No runtime cache or compiled fallback.
use crate::identity_security::{live, no_store, parse, tenant, times, valid};
use crate::{
    error::{ApiError, json as answer},
    internal::{InternalState, check},
};
use axum::{
    body::Bytes,
    extract::State,
    http::{HeaderMap, StatusCode},
    response::Response,
};
use kn_db::{PlatformTx, TenantId};
use serde::Deserialize;
use serde_json::{Map, Value, json};
use uuid::Uuid;

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct PolicyRequest {
    #[serde(default = "version_one")]
    schema_version: u8,
    request_id: Uuid,
    tenant_id: Uuid,
}
#[derive(Debug, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
enum Origin {
    RuntimeUser,
    RuntimeFirstAdmin,
}
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct AutomaticRequest {
    schema_version: u8,
    request_id: Uuid,
    tenant_id: Uuid,
    origin: Origin,
}
fn version_one() -> u8 {
    1
}
const AUTO: &str = "identity.auto-invite-on-create";
const PASSWORD: [&str; 5] = [
    "identity.password.min-length",
    "identity.password.max-length",
    "identity.password.dictionary-check",
    "identity.password.personal-data-check",
    "identity.password.argon2",
];
/// Version 2 of the observation (kn-dev spec p5/04 C16): version 1's keys and these three.
const PASSWORD_V2: [&str; 8] = [
    PASSWORD[0],
    PASSWORD[1],
    PASSWORD[2],
    PASSWORD[3],
    PASSWORD[4],
    "identity.password.history-depth",
    "identity.password.history-refusal-limit",
    "identity.password.required-character-classes",
];
const CLASSES: [&str; 4] = ["uppercase", "lowercase", "digit", "symbol"];
const READ: &str = "WITH target AS (SELECT edition FROM tenant WHERE id=$1 AND status='ACTIVE') \
 SELECT d.key,d.schema::text,d.default_value::text,pr.package_version,pr.content_hash, \
 chosen.value::text,chosen.kind,chosen.id,chosen.scope_id,chosen.updated_text,chosen.updated_micros \
 FROM target CROSS JOIN setting_definition d \
 LEFT JOIN package_platform_resource pr ON pr.resource_type='setting-definitions' AND pr.resource_id=d.id AND pr.state='CURRENT' \
 LEFT JOIN LATERAL ( \
   SELECT v.value,'TENANT'::text kind,v.id,NULL::uuid scope_id,to_json(v.updated_at)#>>'{}' updated_text, \
          (extract(epoch FROM v.updated_at)*1000000)::bigint updated_micros,3 precedence \
   FROM setting_value v WHERE v.tenant_id=$1 AND v.key=d.key AND v.scope='tenant' AND d.allowed_scopes ? 'tenant' \
   UNION ALL \
   SELECT v.value,'TIER',v.id,v.tier_id,to_json(v.updated_at)#>>'{}', \
          (extract(epoch FROM v.updated_at)*1000000)::bigint,2 \
   FROM setting_platform_value v JOIN tier ON tier.id=v.tier_id AND tier.code=target.edition \
   WHERE v.key=d.key AND v.scope='tier' AND d.allowed_scopes ? 'tier' \
   UNION ALL \
   SELECT v.value,'PLATFORM',v.id,NULL::uuid,to_json(v.updated_at)#>>'{}', \
          (extract(epoch FROM v.updated_at)*1000000)::bigint,1 \
   FROM setting_platform_value v WHERE v.key=d.key AND v.scope='platform' AND d.allowed_scopes ? 'platform' \
   ORDER BY precedence DESC LIMIT 1 \
 ) chosen ON true WHERE d.key=ANY($2) ORDER BY d.key";
type Row = (
    String,
    String,
    String,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<Uuid>,
    Option<Uuid>,
    Option<String>,
    Option<i64>,
);
fn unavailable() -> ApiError {
    ApiError::busy(&"authoritative password or invitation policy unavailable")
}
fn json_value(raw: &str) -> Result<Value, ApiError> {
    serde_json::from_str(raw).map_err(|_| unavailable())
}
fn integer(value: &Value, lo: u64, hi: u64) -> bool {
    value.as_u64().is_some_and(|v| lo <= v && v <= hi)
}
fn acceptable(key: &str, v: &Value) -> bool {
    match key {
        AUTO | "identity.password.dictionary-check" | "identity.password.personal-data-check" => v.is_boolean(),
        "identity.password.min-length" => integer(v, 12, 64),
        "identity.password.max-length" => integer(v, 64, 128),
        "identity.password.history-depth" => integer(v, 1, 24),
        "identity.password.history-refusal-limit" => integer(v, 3, 20),
        "identity.password.required-character-classes" => v.as_array().is_some_and(|items| {
            items.len() <= CLASSES.len()
                && items.iter().enumerate().all(|(i, item)| {
                    item.as_str().is_some_and(|name| CLASSES.contains(&name)) && !items[..i].contains(item)
                })
        }),
        "identity.password.argon2" => v.as_object().is_some_and(|o| {
            o.len() == 3
                && integer(&v["memoryKib"], 19456, 1048576)
                && integer(&v["iterations"], 2, 10)
                && integer(&v["parallelism"], 1, 8)
        }),
        _ => false,
    }
}
async fn observe(
    tx: &mut PlatformTx<'_>,
    tenant: TenantId,
    keys: &[&str],
) -> Result<(Map<String, Value>, Map<String, Value>), ApiError> {
    let rows: Vec<Row> = sqlx::query_as(READ)
        .bind(tenant.as_uuid())
        .bind(keys)
        .fetch_all(tx.conn())
        .await?;
    if rows.len() != keys.len() {
        return Err(unavailable());
    }
    let mut values = Map::new();
    let mut sources = Map::new();
    for (key, _schema, default, catalog_version, hash, chosen, kind, id, scope_id, updated_text, micros) in rows {
        let value = json_value(chosen.as_deref().unwrap_or(&default))?;
        if !acceptable(&key, &value) {
            return Err(unavailable());
        }
        let source = if let Some(kind) = kind {
            let id = id.ok_or_else(unavailable)?;
            let micros = micros.ok_or_else(unavailable)?;
            let updated = if kind == "TENANT" {
                jiff::Timestamp::from_microsecond(micros)
                    .map_err(|_| unavailable())?
                    .to_string()
            } else {
                updated_text.ok_or_else(unavailable)?
            };
            let etag =
                core_query::etag(&serde_json::from_value(json!({"updatedAt":updated})).map_err(|_| unavailable())?)
                    .ok_or_else(unavailable)?;
            match kind.as_str() {
                "TENANT" | "PLATFORM" => json!({"kind":kind,"id":id,"etag":etag}),
                "TIER" => json!({"kind":"TIER","id":id,"etag":etag,"scopeId":scope_id.ok_or_else(unavailable)?}),
                _ => return Err(unavailable()),
            }
        } else {
            let hash = hash
                .filter(|h| h.len() == 64 && h.bytes().all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c)))
                .ok_or_else(unavailable)?;
            let catalog_version = catalog_version.filter(|v| !v.is_empty()).ok_or_else(unavailable)?;
            if key == AUTO && value != json!(true) {
                return Err(unavailable());
            }
            json!({"kind":"PACKAGED_DEFAULT","key":key,"catalogVersion":catalog_version,"definitionHash":hash,"value":value})
        };
        sources.insert(key.clone(), source);
        values.insert(key, value);
    }
    if keys.len() > 1 && values[PASSWORD[0]].as_u64() > values[PASSWORD[1]].as_u64() {
        return Err(unavailable());
    }
    Ok((values, sources))
}
pub(crate) async fn automatic(
    State(state): State<InternalState>,
    headers: HeaderMap,
    bytes: Bytes,
) -> Result<Response, ApiError> {
    check(&state, &headers)?;
    let r: AutomaticRequest = parse(&bytes)?;
    valid(r.schema_version, &[r.request_id, r.tenant_id])?;
    let tenant = tenant(r.tenant_id)?;
    let mut tx = state.db.begin_platform_read("identity-automatic-policy").await?;
    if !live(&mut tx, tenant).await? {
        return Err(ApiError::not_found("Policy tenant not found"));
    }
    let (value, source, origin) = match r.origin {
        Origin::RuntimeFirstAdmin => (
            json!(true),
            json!({"kind":"FIRST_ADMIN_INDEPENDENT","policyVersion":1,"value":true}),
            "RUNTIME_FIRST_ADMIN",
        ),
        Origin::RuntimeUser => {
            let (v, s) = observe(&mut tx, tenant, &[AUTO]).await?;
            (v[AUTO].clone(), s[AUTO].clone(), "RUNTIME_USER")
        }
    };
    let (observed_at, expires_at) = times(&mut tx).await?;
    tx.commit().await?;
    Ok(no_store(answer(
        StatusCode::OK,
        json!({"schemaVersion":1,"requestId":r.request_id,"tenantId":r.tenant_id,"origin":origin,"value":value,"source":source,"observedAt":observed_at,"expiresAt":expires_at}),
    )))
}
pub(crate) async fn password(
    State(state): State<InternalState>,
    headers: HeaderMap,
    bytes: Bytes,
) -> Result<Response, ApiError> {
    check(&state, &headers)?;
    let r: PolicyRequest = parse(&bytes)?;
    // The version asked for, 1 or 2 (kn-dev spec p5/04 C16): a new core keeps answering 1 to an old
    // kn-identity during a rolling upgrade.
    let keys: &[&str] = match r.schema_version {
        1 => &PASSWORD,
        2 => &PASSWORD_V2,
        _ => return Err(ApiError::invalid("Invalid identity observation version or identity")),
    };
    valid(1, &[r.request_id, r.tenant_id])?;
    let tenant = tenant(r.tenant_id)?;
    let mut tx = state.db.begin_platform_read("identity-password-policy").await?;
    let (values, sources) = observe(&mut tx, tenant, keys).await?;
    let (observed_at, expires_at) = times(&mut tx).await?;
    tx.commit().await?;
    Ok(no_store(answer(
        StatusCode::OK,
        json!({"schemaVersion":r.schema_version,"requestId":r.request_id,"tenantId":r.tenant_id,"values":values,"sources":sources,"observedAt":observed_at,"expiresAt":expires_at}),
    )))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn version_two_values_are_closed() {
        assert!(acceptable(PASSWORD_V2[5], &json!(1)) && acceptable(PASSWORD_V2[5], &json!(24)));
        assert!(!acceptable(PASSWORD_V2[5], &json!(0)) && !acceptable(PASSWORD_V2[5], &json!(25)));
        assert!(acceptable(PASSWORD_V2[6], &json!(3)) && !acceptable(PASSWORD_V2[6], &json!(21)));
        assert!(acceptable(PASSWORD_V2[7], &json!([])));
        assert!(acceptable(PASSWORD_V2[7], &json!(["digit", "symbol"])));
        assert!(!acceptable(PASSWORD_V2[7], &json!(["digit", "digit"])));
        assert!(!acceptable(PASSWORD_V2[7], &json!(["emoji"])));
        assert!(!acceptable(PASSWORD_V2[7], &json!("digit")));
    }
    #[test]
    fn policy_values_are_closed_and_never_relax_on_malformed() {
        assert!(!acceptable(AUTO, &json!("true")));
        assert!(!acceptable(PASSWORD[0], &json!(1)));
        assert!(acceptable(
            PASSWORD[4],
            &json!({"memoryKib":19456,"iterations":2,"parallelism":1})
        ));
        assert!(!acceptable(
            PASSWORD[4],
            &json!({"memoryKib":19456,"iterations":2,"parallelism":1,"extra":true})
        ));
    }
}
