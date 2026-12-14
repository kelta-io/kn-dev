//! Module quotas (kn-dev spec p6/08 C16). **Security path** (CODEOWNERS; kn-dev CLAUDE.md rule
//! 10): module-host code that adds platform limits and consumes them.
//!
//! - **Declared in the manifest**: `quotas[]` (kn-protocol `manifest.v2`), each `{key, period,
//!   default, title, description?}`. Only the operator's registration may declare any
//!   ([`crate::manifest::QUOTAS_NEED_REGISTRY`]); a tenant package holds no platform content
//!   (spec p4/01 C8).
//! - **Derived definitions** ([`derive`]): registering a version upserts, per entry, the platform
//!   setting definition `<moduleId>.quota.<key>` ([`setting_key`]) in the registration's
//!   `PlatformTx`, owned by `module:<moduleId>`, a `period` quota (spec p2/06). The caller emits
//!   one `setting-definitions` `ConfigChanged` per written row through the outbox (rule 3), so the
//!   settings registry and the quota catalog of every process re-read. A definition is never
//!   deleted: a withdrawn module's stays, unused.
//! - **Consumed by the principal**: `POST /{slug}/api/module-quota-consumptions` ([`add`]). The
//!   checks run in order: the caller is the `SERVICE` principal of an `active` install, else `403
//!   FORBIDDEN`; the body, else `400`; the installed version declares the quota, else `404
//!   NOT_FOUND`. Then [`QuotaMeter::consume`] in the tenant's `TenantTx`: `201` within the limit,
//!   `409 QUOTA_EXCEEDED` (nothing consumed) past it.

use axum::body::Bytes;
use axum::extract::{FromRef, Path, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::Response;
use core_api::routes::NONE;
use core_authz::error::{ApiError, enveloped, meta};
use core_authz::package_apply;
use core_events::{ConfigChange, ConfigChanged};
use core_settings::quota::{CATEGORY, MeterError, Period};
use kn_db::PlatformTx;
use kn_service::Routes;
use kn_service::assertion::Amr;
use kn_settings::{Definition, Exposure, Scope};
use serde_json::{Map, Value, json};
use uuid::Uuid;

use crate::api::ModulesState;
use crate::installs::store;
use crate::manifest::Problem;
use crate::status::Status;

/// The resource type of a consumption.
pub const TYPE: &str = "module-quota-consumptions";

/// The route.
pub const PATH: &str = "/{slug}/api/module-quota-consumptions";

/// The most a consume asks for.
pub const MAX_AMOUNT: i64 = 100_000;

/// The middle segment of a derived setting key.
const SEGMENT: &str = "quota";

/// The derived definitions' write and their check, as the registration runs them.
const UPSERT: &str = "INSERT INTO setting_definition AS d (id, key, label, description, category, schema, \
     default_value, allowed_scopes, exposure, protected, quota, owner, updated_at) \
     VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, true, $10, $11, now()) \
     ON CONFLICT (key) DO UPDATE SET label = EXCLUDED.label, description = EXCLUDED.description, \
         category = EXCLUDED.category, schema = EXCLUDED.schema, default_value = EXCLUDED.default_value, \
         allowed_scopes = EXCLUDED.allowed_scopes, exposure = EXCLUDED.exposure, protected = true, \
         quota = EXCLUDED.quota, updated_at = now() \
     WHERE d.owner = EXCLUDED.owner \
       AND (d.label, d.description, d.category, d.schema, d.default_value, d.allowed_scopes, d.exposure, \
            d.protected, d.quota) \
           IS DISTINCT FROM (EXCLUDED.label, EXCLUDED.description, EXCLUDED.category, EXCLUDED.schema, \
            EXCLUDED.default_value, EXCLUDED.allowed_scopes, EXCLUDED.exposure, true, EXCLUDED.quota) \
     RETURNING id, (xmax = 0)";
const OWNER: &str = "SELECT owner FROM setting_definition WHERE key = $1";

/// One `quotas[]` entry of a manifest.
#[derive(Clone, Debug, PartialEq)]
pub struct Declared {
    /// `key`, local to the module.
    pub key: String,
    /// `period`.
    pub period: Period,
    /// `default`; `None` is no limit.
    pub default: Option<i64>,
    /// `title`.
    pub title: String,
    /// `description`, empty when absent.
    pub description: String,
}

/// The `quotas` of a manifest that passed the schema, in order.
pub fn declared(manifest: &Value) -> Vec<Declared> {
    manifest
        .get("quotas")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|entry| {
            Some(Declared {
                key: entry.get("key")?.as_str()?.to_owned(),
                period: serde_json::from_value(entry.get("period")?.clone()).ok()?,
                default: entry.get("default").and_then(Value::as_i64),
                title: entry.get("title")?.as_str()?.to_owned(),
                description: entry
                    .get("description")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned(),
            })
        })
        .collect()
}

/// The setting that holds the limit of `key` of `module_id`: `<moduleId>.quota.<key>`.
pub fn setting_key(module_id: &str, key: &str) -> String {
    format!("{module_id}.{SEGMENT}.{key}")
}

/// The platform setting definition `entry` of `module_id` derives.
pub fn definition(module_id: &str, entry: &Declared) -> Definition {
    Definition {
        key: setting_key(module_id, &entry.key),
        label: entry.title.clone(),
        description: entry.description.clone(),
        category: CATEGORY.to_owned(),
        schema: json!({"type": ["integer", "null"], "minimum": 0}),
        default: entry.default.map_or(Value::Null, Value::from),
        allowed_scopes: vec![Scope::Platform, Scope::Tier, Scope::Tenant],
        exposure: Exposure::Admin,
        write_permission: kn_settings::DEFAULT_WRITE_PERMISSION.to_owned(),
        user_editable: false,
        protected: true,
        guard: false,
        local: false,
        combine: None,
        owner: core_model::platform::owner_of(module_id),
    }
}

/// The definition's `quota` member: a `period` counter.
pub fn quota_member(entry: &Declared) -> Value {
    json!({"counter": "period", "period": entry.period})
}

/// The registration's check of the derived definitions (the settings' definition checks 1–5, 7
/// and C15's unit rule): a key whose definition fails is `INVALID_MANIFEST` `pattern` at
/// `/quotas/<n>/key`.
pub fn problems(module_id: &str, manifest: &Value) -> Vec<Problem> {
    let namespaces = [module_id.to_owned()];
    declared(manifest)
        .iter()
        .enumerate()
        .filter(|(_, entry)| {
            let definition = definition(module_id, entry);
            !core_settings::definitions::check_definition(&definition, &namespaces).is_empty()
                || !core_settings::quota::check_definition(&quota_member(entry), &definition, &[]).is_empty()
        })
        .map(|(i, _)| Problem::Invalid {
            pointer: format!("/quotas/{i}/key"),
            constraint: "pattern",
            detail: "The quota's setting key is not a valid setting definition key".to_owned(),
        })
        .collect()
}

/// The plan's `consent.quotas` of `manifest` (kn-protocol `tenant-module-plan.v1`): each entry
/// with its setting key and default; `None` when it declares none, so the digest of a version
/// without quotas is unchanged.
pub fn consent(module_id: &str, manifest: &Value) -> Option<Value> {
    let entries: Vec<Value> = declared(manifest)
        .iter()
        .map(|entry| {
            json!({
                "key": entry.key,
                "setting": setting_key(module_id, &entry.key),
                "period": entry.period,
                "title": entry.title,
                "default": entry.default,
            })
        })
        .collect();
    (!entries.is_empty()).then(|| Value::Array(entries))
}

/// Why [`derive`] failed.
#[derive(Debug, thiserror::Error)]
pub enum DeriveError {
    /// A definition of that key exists and another owner holds it: a module never adopts one.
    #[error("the setting {0} exists and another owner holds it")]
    Owned(String),
    /// The database failed.
    #[error(transparent)]
    Db(#[from] sqlx::Error),
}

/// Upserts the definitions `manifest`'s `quotas` derive, in `tx`; the `ConfigChanged` of each row
/// it wrote (none for a row already as derived).
///
/// # Errors
/// [`DeriveError::Owned`] when a key belongs to another owner; the database's.
pub async fn derive(
    tx: &mut PlatformTx<'_>,
    module_id: &str,
    manifest: &Value,
) -> Result<Vec<ConfigChanged>, DeriveError> {
    let mut changed = Vec::new();
    for entry in declared(manifest) {
        let definition = definition(module_id, &entry);
        let row: Option<(Uuid, bool)> = sqlx::query_as(UPSERT)
            .bind(Uuid::now_v7())
            .bind(&definition.key)
            .bind(&definition.label)
            .bind(&definition.description)
            .bind(&definition.category)
            .bind(&definition.schema)
            .bind(&definition.default)
            .bind(json!(["platform", "tier", "tenant"]))
            .bind("admin")
            .bind(quota_member(&entry))
            .bind(&definition.owner)
            .fetch_optional(tx.conn())
            .await?;
        match row {
            Some((id, inserted)) => changed.push(ConfigChanged {
                collection: kn_settings::SETTING_DEFINITIONS.to_owned(),
                record_id: id,
                change: if inserted {
                    ConfigChange::Created
                } else {
                    ConfigChange::Updated
                },
                version: None,
                changed_fields: Vec::new(),
                parents: std::collections::BTreeMap::new(),
            }),
            None => {
                let owner: Option<String> = sqlx::query_scalar(OWNER)
                    .bind(&definition.key)
                    .fetch_optional(tx.conn())
                    .await?;
                if owner.as_deref() != Some(definition.owner.as_str()) {
                    return Err(DeriveError::Owned(definition.key));
                }
            }
        }
    }
    Ok(changed)
}

/// Adds the consume route.
pub fn add<S>(routes: Routes<S>) -> Routes<S>
where
    S: Clone + Send + Sync + 'static,
    ModulesState: FromRef<S>,
{
    routes.post_api(PATH, &NONE, enveloped(consume_route))
}

fn forbidden() -> ApiError {
    ApiError::forbidden("Only an active module install's principal consumes its quotas")
}

fn invalid(detail: &str, pointer: &str) -> ApiError {
    ApiError::at(StatusCode::BAD_REQUEST, "INVALID_PAYLOAD", detail, pointer)
}

fn unknown<'a>(object: &'a Map<String, Value>, allowed: &[&str]) -> Option<&'a str> {
    object
        .keys()
        .map(String::as_str)
        .find(|member| !allowed.contains(member))
}

fn token(member: &str) -> String {
    member.replace('~', "~0").replace('/', "~1")
}

/// The body: a JSON:API document of one `module-quota-consumptions` resource with `quota` and
/// `amount`; `(quota, amount)`.
///
/// # Errors
/// `400` at the malformed member.
pub fn parse(bytes: &[u8]) -> Result<(String, i64), ApiError> {
    let body: Value = serde_json::from_slice(bytes).map_err(|_| invalid("The body is not a JSON:API document", ""))?;
    let top = body
        .as_object()
        .ok_or_else(|| invalid("The body is not a JSON:API document", ""))?;
    if let Some(member) = unknown(top, &["data"]) {
        return Err(invalid("A consumption takes data only", &format!("/{}", token(member))));
    }
    let data = top
        .get("data")
        .and_then(Value::as_object)
        .ok_or_else(|| invalid("A document needs data", "/data"))?;
    if data.get("type").and_then(Value::as_str) != Some(TYPE) {
        return Err(invalid(&format!("The type must be {TYPE}"), "/data/type"));
    }
    if let Some(member) = unknown(data, &["type", "attributes"]) {
        return Err(invalid(
            "A consumption takes a type and attributes only",
            &format!("/data/{}", token(member)),
        ));
    }
    let attributes = data
        .get("attributes")
        .and_then(Value::as_object)
        .ok_or_else(|| invalid("A consumption needs attributes", "/data/attributes"))?;
    if let Some(member) = unknown(attributes, &["quota", "amount"]) {
        return Err(invalid(
            "A consumption takes quota and amount only",
            &format!("/data/attributes/{}", token(member)),
        ));
    }
    let quota = attributes
        .get("quota")
        .and_then(Value::as_str)
        .ok_or_else(|| invalid("quota is a quota key of the module", "/data/attributes/quota"))?;
    let amount = attributes
        .get("amount")
        .ok_or_else(|| invalid("A consumption needs an amount", "/data/attributes/amount"))?
        .as_i64()
        .ok_or_else(|| {
            ApiError::at(
                StatusCode::BAD_REQUEST,
                "type",
                "amount is an integer",
                "/data/attributes/amount",
            )
        })?;
    if !(1..=MAX_AMOUNT).contains(&amount) {
        let code = if amount < 1 { "minValue" } else { "maxValue" };
        return Err(ApiError::at(
            StatusCode::BAD_REQUEST,
            code,
            format!("amount is 1 to {MAX_AMOUNT}"),
            "/data/attributes/amount",
        ));
    }
    Ok((quota.to_owned(), amount))
}

/// `POST /{slug}/api/module-quota-consumptions`.
async fn consume_route(
    State(state): State<ModulesState>,
    head: core_settings::api::RequestHead,
    Path(_slug): Path<String>,
    bytes: Bytes,
) -> Result<Response, ApiError> {
    let caller = package_apply::signed_in(&state.authz, &head).await?;
    let meter = state
        .quota_meter()
        .ok_or_else(|| crate::api::internal(&"module quotas are not wired in this process"))?;

    // (1) The caller is the service principal of an active install, on its principal token.
    if caller.amr != Some(Amr::Service) || caller.principal.user_type != core_identity_data::users::SERVICE {
        return Err(forbidden());
    }
    let mut tx = state
        .db()
        .begin_tenant(&caller.tenant.scope(), kn_db::NodeBinding::root("core-modules:quotas"))
        .await?;
    let Some(install) = store::by_principal(&mut tx, caller.principal.user_id).await? else {
        return Err(forbidden());
    };
    if install.status != Status::Active.as_str() {
        return Err(forbidden());
    }

    // (2) The body.
    let (quota, amount) = parse(&bytes)?;

    // (3) The installed version declares the quota.
    let version = crate::api::visible(&state, &mut tx, install.version_id(), true).await?;
    let manifest = version
        .as_ref()
        .and_then(|v| v.manifest.as_ref())
        .unwrap_or(&Value::Null);
    let Some(entry) = declared(manifest).into_iter().find(|entry| entry.key == quota) else {
        return Err(ApiError::new(
            StatusCode::NOT_FOUND,
            "NOT_FOUND",
            "The installed version declares no such quota",
        )
        .with_meta(meta(&[("quota", json!(quota))])));
    };
    let key = setting_key(&install.module_id, &entry.key);

    // The consume, all or nothing, in the tenant's transaction.
    let usage = match meter.consume(&mut tx, &key, amount).await {
        Ok(usage) => usage,
        Err(MeterError::Exceeded { key, limit, used }) => {
            tx.rollback().await?;
            return Err(ApiError::new(
                StatusCode::CONFLICT,
                "QUOTA_EXCEEDED",
                "The module's quota for this period is used up",
            )
            .with_meta(meta(&[
                ("quota", json!(key)),
                ("limit", json!(limit)),
                ("used", json!(used)),
                ("kind", json!("tenant")),
            ])));
        }
        // The definition is not in this process's catalog yet (its `ConfigChanged` is still on
        // its way): the module retries.
        Err(MeterError::NotPeriod(_)) => {
            tx.rollback().await?;
            return Err(ApiError::new(
                StatusCode::SERVICE_UNAVAILABLE,
                "SERVICE_UNAVAILABLE",
                "The quota is not loaded yet",
            )
            .with_retry_after(1));
        }
        Err(error) => return Err(crate::api::internal(&error)),
    };
    tx.commit().await?;
    let end = entry.period.end_of(usage.period_start);
    let body = json!({
        "data": {
            "type": TYPE,
            "id": Uuid::now_v7(),
            "attributes": {
                "quota": entry.key,
                "amount": amount,
                "used": usage.used,
                "limit": usage.limit,
                "periodStart": usage.period_start.to_string(),
                "periodEnd": end.to_string(),
            }
        },
        "jsonapi": {"version": kn_jsonapi::VERSION},
    });
    let mut response = Response::new(axum::body::Body::from(body.to_string()));
    *response.status_mut() = StatusCode::CREATED;
    let headers = response.headers_mut();
    headers.insert(header::CONTENT_TYPE, HeaderValue::from_static(kn_jsonapi::MEDIA_TYPE));
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    Ok(response)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    fn manifest(quotas: Value) -> Value {
        json!({"id": "acme-campaigns", "quotas": quotas})
    }

    #[test]
    fn a_declared_quota_derives_a_protected_period_definition() {
        let m = manifest(json!([{
            "key": "emails-per-day", "period": "day", "default": 50000, "title": "Emails a day"
        }]));
        let entries = declared(&m);
        assert_eq!(entries.len(), 1);
        let d = definition("acme-campaigns", &entries[0]);
        assert_eq!(d.key, "acme-campaigns.quota.emails-per-day");
        assert_eq!(d.owner, "module:acme-campaigns");
        assert_eq!(d.default, json!(50000));
        assert!(d.protected);
        assert_eq!(d.exposure, Exposure::Admin);
        assert_eq!(quota_member(&entries[0]), json!({"counter": "period", "period": "day"}));
        assert!(
            problems("acme-campaigns", &m).is_empty(),
            "{:?}",
            problems("acme-campaigns", &m)
        );
    }

    #[test]
    fn a_null_default_is_no_limit() {
        let m = manifest(json!([{"key": "calls", "period": "month", "default": null, "title": "Calls"}]));
        let d = definition("acme-campaigns", &declared(&m)[0]);
        assert_eq!(d.default, Value::Null);
        assert!(problems("acme-campaigns", &m).is_empty());
    }

    #[test]
    fn a_key_whose_setting_needs_a_unit_is_refused() {
        let m = manifest(json!([
            {"key": "ok", "period": "day", "default": 1, "title": "Ok"},
            {"key": "retry-timeout", "period": "day", "default": 1, "title": "Bad"}
        ]));
        let problems = problems("acme-campaigns", &m);
        assert_eq!(problems.len(), 1);
        assert_eq!(problems[0].pointer(), "/quotas/1/key");
    }

    #[test]
    fn the_body_is_checked_member_by_member() {
        let ok = br#"{"data":{"type":"module-quota-consumptions","attributes":{"quota":"q","amount":5}}}"#;
        assert_eq!(parse(ok).unwrap(), ("q".to_owned(), 5));
        for (body, pointer) in [
            (
                r#"{"data":{"type":"x","attributes":{"quota":"q","amount":5}}}"#,
                "/data/type",
            ),
            (
                r#"{"data":{"type":"module-quota-consumptions","attributes":{"quota":"q","amount":0}}}"#,
                "/data/attributes/amount",
            ),
            (
                r#"{"data":{"type":"module-quota-consumptions","attributes":{"quota":"q","amount":100001}}}"#,
                "/data/attributes/amount",
            ),
            (
                r#"{"data":{"type":"module-quota-consumptions","attributes":{"quota":"q","amount":1,"x":1}}}"#,
                "/data/attributes/x",
            ),
            (
                r#"{"data":{"type":"module-quota-consumptions","id":"a","attributes":{"quota":"q","amount":1}}}"#,
                "/data/id",
            ),
        ] {
            let error = parse(body.as_bytes()).unwrap_err();
            assert_eq!(error.status(), StatusCode::BAD_REQUEST, "{body}");
            assert_eq!(error.errors()[0]["source"]["pointer"], json!(pointer), "{body}");
        }
    }
}
