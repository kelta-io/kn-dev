//! The hooks this slice binds in `kn_core::wiring::bind` (spec p1/03 C32, Q24; spec p1/04):
//!
//! - `tenants` normalize: a written `edition` is trimmed and takes the code of the tier it names
//!   case-insensitively (spec p2/06 R14).
//! - `tenants` defaults: a new tenant's blank `edition` becomes `tenancy.default-tier`.
//! - `tenants` validator: a non-blank `edition` names a `tier` row (code `enum`).
//! - `users` defaults: a new user's `locale` and `timezone` come from `users.locale.default` and
//!   `users.timezone.default`, effective for the user's tenant.
//! - `setting-values` validator: the key exists, the scope is allowed, the value passes its
//!   checks (write checks 2, 3 and 6; the route and slice p1/08 run check 4), and the row names
//!   the owner its scope needs (spec p2/23).

use std::sync::Arc;

use core_metadata::hooks::{
    DefaultsHook, HookContext, HooksBuilder, NormalizeHook, StoredRead, Trigger, ValidatorHook,
};
use core_metadata::store::{Record, Tx};
use core_metadata::{FieldError, WriteError};
use core_model::{Collection, Prefixes};
use futures::future::BoxFuture;
use kn_db::TenantId;
use kn_settings::{DEFAULT_TIER_KEY, Registry, SETTING_VALUES, Scope, Settings, TENANTS, View};
use serde_json::{Map, Value, json};
use uuid::Uuid;

use crate::api::{ORG_NODES, PROFILES};
use crate::service::{self, SettingsFailure};

/// The field of a value's profile.
pub const PROFILE_FIELD: &str = "profileId";
/// The field of a value's org node (kn-dev spec p9/08 R3): the collection's `nodeField`.
pub const NODE_FIELD: &str = "orgNodeId";
/// The field code of a value at the root node (kn-dev spec p9/08 R2).
pub const ORG_NODE_IS_ROOT: &str = "orgNodeIsRoot";
/// The field of a value's user: the collection's `personalField`.
pub const USER_FIELD: &str = "userId";
/// The `users` collection.
pub const USERS: &str = "users";
/// A new user's locale.
pub const LOCALE_DEFAULT_KEY: &str = "users.locale.default";
/// A new user's time zone.
pub const TIMEZONE_DEFAULT_KEY: &str = "users.timezone.default";

/// Binds every settings hook on `builder`.
pub fn bind(builder: HooksBuilder, settings: &Settings) -> HooksBuilder {
    let settings = Arc::new(settings.clone());
    builder
        .normalize(TENANTS, "edition-code", Arc::new(EditionCode(settings.clone())))
        .defaults(TENANTS, "default-tier", Arc::new(EditionDefault(settings.clone())))
        .validator(
            TENANTS,
            "edition-names-a-tier",
            Arc::new(EditionValidator(settings.clone())),
        )
        .defaults(
            USERS,
            "default-locale-and-timezone",
            Arc::new(UserDefaults(settings.clone())),
        )
        .validator(
            SETTING_VALUES,
            "setting-value-checks",
            Arc::new(ValueValidator(settings.clone())),
        )
        // Kn-dev spec p9/08 R3, R4: what a node value holds keeps.
        .delete_guard(
            crate::node_guards::ORG_NODES,
            crate::node_guards::NODE_VALUES_HOOK,
            Arc::new(crate::node_guards::NodeValues),
        )
        .delete_guard_every(
            crate::node_guards::NODE_REFERENCES_HOOK,
            Arc::new(crate::node_guards::NodeReferences(settings)),
        )
}

fn blank(record: &Record, field: &str) -> bool {
    match record.get(field) {
        None | Some(Value::Null) => true,
        Some(Value::String(s)) => s.trim().is_empty(),
        Some(_) => false,
    }
}

/// The tenant a hook's transaction writes for, if any.
fn tenant_of(tx: &Tx<'_, '_>) -> Option<TenantId> {
    match tx {
        Tx::Tenant(tx) => Some(tx.tenant()),
        Tx::PlatformFor(_, tenant) => Some(*tenant),
        Tx::Platform(_) => None,
    }
}

/// Build the tenant layer on the already-owned transaction. Cold/invalidated settings
/// must never acquire a second pool connection under a user/metadata lock (including provision).
pub async fn view_for_tx(settings: &Settings, tx: &mut Tx<'_, '_>) -> Result<View, WriteError> {
    view_on(settings.registry(), tx).await
}

/// [`view_for_tx`] over a supplied registry: the live one, an apply's frozen map (p2/31 R30),
/// or a fresh subset read before native media opens its tenant transaction.
pub async fn view_on(registry: Arc<Registry>, tx: &mut Tx<'_, '_>) -> Result<View, WriteError> {
    let Some(tenant) = tenant_of(tx) else {
        return Ok(View::new(registry, None));
    };
    let query=sqlx::query_scalar::<_,String>("SELECT jsonb_build_object('tenantId',id,'edition',edition,'values',(SELECT COALESCE(jsonb_agg(jsonb_strip_nulls(jsonb_build_object('scope',scope,'profileId',profile_id,'orgNodeId',org_node_id,'key',key))||jsonb_build_object('value',value)),'[]'::jsonb) FROM setting_value WHERE tenant_id=$1 AND user_id IS NULL))::text FROM tenant WHERE id=$1").bind(tenant.as_uuid());
    let text = match tx {
        Tx::Tenant(t) => query.fetch_optional(t.conn()).await?,
        Tx::PlatformFor(t, _) | Tx::Platform(t) => query.fetch_optional(t.conn()).await?,
    };
    let layer = match text {
        Some(text) => serde_json::from_str::<kn_settings::TenantLayer>(&text)
            .map_err(|_| WriteError::Internal("settings tenant layer unavailable".into()))?,
        None => kn_settings::TenantLayer {
            tenant_id: tenant.as_uuid(),
            edition: None,
            values: Vec::new(),
        },
    };
    Ok(View::new(
        registry,
        Some(Arc::new(kn_settings::TenantSnapshot::new(tenant, layer))),
    ))
}

struct EditionCode(Arc<Settings>);

impl NormalizeHook for EditionCode {
    fn normalize<'a>(
        &'a self,
        _context: HookContext<'a>,
        _before: Option<&'a Record>,
        body: &'a mut Record,
    ) -> Result<(), WriteError> {
        let Some(Value::String(edition)) = body.get("edition") else {
            return Ok(());
        };
        let code = match self.0.registry().tier(edition) {
            Some(tier) => tier.code.clone(),
            None => edition.trim().to_owned(),
        };
        body.insert("edition".into(), Value::String(code));
        Ok(())
    }

    fn reads(&self, _collection: &Collection) -> Vec<StoredRead> {
        // Reads the sent value and the tier catalog, a platform resource.
        Vec::new()
    }
}

struct EditionDefault(Arc<Settings>);

impl DefaultsHook for EditionDefault {
    fn fill<'a>(
        &'a self,
        _context: HookContext<'a>,
        _tx: &'a mut Tx<'_, '_>,
        record: &'a mut Record,
    ) -> BoxFuture<'a, Result<(), WriteError>> {
        Box::pin(async move {
            if blank(record, "edition")
                && let Some(tier) = self.0.platform().get::<String>(DEFAULT_TIER_KEY).ok()
            {
                record.insert("edition".into(), Value::String(tier));
            }
            Ok(())
        })
    }

    fn reads(&self, _collection: &Collection) -> Vec<StoredRead> {
        // Reads a platform setting, no field of a collection.
        Vec::new()
    }
}

struct EditionValidator(Arc<Settings>);

impl ValidatorHook for EditionValidator {
    fn validate<'a>(
        &'a self,
        _context: HookContext<'a>,
        _tx: &'a mut Tx<'_, '_>,
        _before: Option<&'a Record>,
        after: &'a Record,
    ) -> BoxFuture<'a, Result<Vec<FieldError>, WriteError>> {
        Box::pin(async move {
            let Some(edition) = after.get("edition").and_then(Value::as_str) else {
                return Ok(Vec::new());
            };
            if edition.trim().is_empty() || self.0.registry().tier(edition).is_some() {
                return Ok(Vec::new());
            }
            Ok(vec![FieldError::new(
                "edition",
                "enum",
                format!("{edition} names no tier"),
            )])
        })
    }

    fn reads(&self, _collection: &Collection) -> Vec<StoredRead> {
        // `after` holds the stored edition on an update that does not send it, and the answer
        // echoes it.
        vec![StoredRead::new(Trigger::AnyUpdate, TENANTS, "edition")]
    }
}

struct UserDefaults(Arc<Settings>);

impl DefaultsHook for UserDefaults {
    fn fill<'a>(
        &'a self,
        _context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        record: &'a mut Record,
    ) -> BoxFuture<'a, Result<(), WriteError>> {
        Box::pin(async move {
            let wants_locale = blank(record, "locale");
            let wants_zone = blank(record, "timezone");
            if !(wants_locale || wants_zone) {
                return Ok(());
            }
            let view = view_for_tx(&self.0, tx).await?;
            for (wanted, field, key) in [
                (wants_locale, "locale", LOCALE_DEFAULT_KEY),
                (wants_zone, "timezone", TIMEZONE_DEFAULT_KEY),
            ] {
                if wanted && let Ok(value) = view.get::<String>(key) {
                    record.insert(field.into(), Value::String(value));
                }
            }
            Ok(())
        })
    }

    fn reads(&self, _collection: &Collection) -> Vec<StoredRead> {
        // A create that names no locale or time zone takes the tenant's effective default through
        // the settings view, not a record's field: the value is a default every user of the
        // tenant is given, and it does not vary with a stored field of a row the caller names.
        Vec::new()
    }
}

/// `wasm.write.budget-ms`: the wall clock of every wasm call of one write (kn-dev spec p4/11).
pub const WASM_BUDGET_MS: &str = "wasm.write.budget-ms";
/// The request timeout the wasm budget must stay within.
pub const REQUEST_TIMEOUT_SECONDS: &str = "api.request-timeout-seconds";
/// The idle-in-transaction timeout the wasm budget must stay below.
pub const IDLE_IN_TRANSACTION_TIMEOUT_MS: &str = "db.idle-in-transaction-timeout-ms";

/// Why the three values do not agree (kn-dev spec p4/11 → Limits): the wasm budget of one write
/// must be at most the request timeout and below the idle-in-transaction timeout, so a write's
/// guests never outlive its request or its transaction. `None`: they agree.
pub fn budget_refusal(budget_ms: u64, request_timeout_seconds: u64, idle_in_transaction_ms: u64) -> Option<String> {
    if budget_ms > request_timeout_seconds.saturating_mul(1000) {
        return Some(format!(
            "{WASM_BUDGET_MS} ({budget_ms} ms) must be at most {REQUEST_TIMEOUT_SECONDS} ({request_timeout_seconds} s)"
        ));
    }
    if budget_ms >= idle_in_transaction_ms {
        return Some(format!(
            "{WASM_BUDGET_MS} ({budget_ms} ms) must be below {IDLE_IN_TRANSACTION_TIMEOUT_MS} \
             ({idle_in_transaction_ms} ms)"
        ));
    }
    None
}

/// [`budget_refusal`] for a write of `value` to `key`: the written value with the two others as
/// `view` resolves them. `None` for any other key, and for a value that is no integer (the
/// schema check reports it).
fn budget_cross_check(view: &kn_settings::View, key: &str, value: &Value) -> Option<String> {
    if ![WASM_BUDGET_MS, REQUEST_TIMEOUT_SECONDS, IDLE_IN_TRANSACTION_TIMEOUT_MS].contains(&key) {
        return None;
    }
    let written = value.as_u64()?;
    let of = |name: &str, fallback: u64| {
        if name == key {
            written
        } else {
            view.u64_or(name, fallback)
        }
    };
    budget_refusal(
        of(WASM_BUDGET_MS, 5000),
        of(REQUEST_TIMEOUT_SECONDS, 25),
        of(IDLE_IN_TRANSACTION_TIMEOUT_MS, 60_000),
    )
}

/// `reports.max-live-seconds`: how long one report run may take (kn-dev spec p11/01 R40).
pub const REPORT_LIVE_SECONDS: &str = "reports.max-live-seconds";

/// Kn-dev spec p11/01 R40: a report run ends before its request does, so what it finished is
/// served. Checked on a write of either value, at every scope.
pub(crate) fn report_time_check(
    view: &kn_settings::View,
    key: &str,
    value: &Value,
) -> Option<crate::schema::Violation> {
    if ![REPORT_LIVE_SECONDS, REQUEST_TIMEOUT_SECONDS].contains(&key) {
        return None;
    }
    let written = value.as_u64()?;
    let of = |name: &str, fallback: u64| {
        if name == key {
            written
        } else {
            view.u64_or(name, fallback)
        }
    };
    let (live, request) = (of(REPORT_LIVE_SECONDS, 20), of(REQUEST_TIMEOUT_SECONDS, 25));
    (live >= request).then(|| {
        crate::schema::Violation::new(
            "",
            "crossCheck",
            format!("{REPORT_LIVE_SECONDS} ({live} s) must be below {REQUEST_TIMEOUT_SECONDS} ({request} s)"),
        )
    })
}

struct ValueValidator(Arc<Settings>);

/// The field errors of a refused settings write, as the generic CRUD path reports them.
pub fn field_errors(prefixes: &Prefixes, failure: &SettingsFailure) -> Vec<FieldError> {
    let wire = |collection: &str, id: &Uuid| prefixes.wire(collection, &id.to_string());
    let meta = |key: &str| {
        let mut meta = Map::new();
        meta.insert("setting".into(), json!(key));
        meta
    };
    match failure {
        SettingsFailure::NotFound(key) => {
            vec![FieldError::new("key", "enum", format!("{key} is not a defined setting")).with_meta(meta(key))]
        }
        SettingsFailure::ScopeNotAllowed { key, scope } => vec![
            FieldError::new(
                "scope",
                "SCOPE_NOT_ALLOWED",
                format!("Setting '{key}' cannot hold a value at scope '{scope}'"),
            )
            .with_meta(meta(key)),
        ],
        SettingsFailure::UnknownTier { key, code } => {
            vec![FieldError::new("tier", "enum", format!("{code} names no tier")).with_meta(meta(key))]
        }
        SettingsFailure::UnknownOrgNode { key, id } => {
            vec![
                FieldError::new(NODE_FIELD, "enum", format!("{} names no org node", wire(ORG_NODES, id)))
                    .with_meta(meta(key)),
            ]
        }
        SettingsFailure::OrgNodeIsRoot { key } => vec![
            FieldError::new(
                NODE_FIELD,
                ORG_NODE_IS_ROOT,
                "The root's values are the tenant values: write it at scope tenant",
            )
            .with_meta(meta(key)),
        ],
        SettingsFailure::UnknownProfile { key, id } => {
            vec![
                FieldError::new(
                    PROFILE_FIELD,
                    "enum",
                    format!("{} names no profile", wire(PROFILES, id)),
                )
                .with_meta(meta(key)),
            ]
        }
        SettingsFailure::Stored { key, .. } => {
            vec![FieldError::new("key", "unique", format!("{key} already has a value")).with_meta(meta(key))]
        }
        SettingsFailure::Invalid { key, violations } => violations
            .iter()
            .map(|v| FieldError::new(&format!("value{}", v.path), v.code, v.message.clone()).with_meta(meta(key)))
            .collect(),
        SettingsFailure::Refused(errors) => errors.clone(),
        SettingsFailure::Forbidden(detail) => vec![FieldError::new("_record", "forbidden", detail.clone())],
        SettingsFailure::Denied { code, detail } | SettingsFailure::Conflict { code, detail } => {
            vec![FieldError::new("_record", code, detail.clone())]
        }
        SettingsFailure::Unavailable(message) => vec![FieldError::new("_record", "unavailable", message.clone())],
    }
}

impl ValidatorHook for ValueValidator {
    fn validate<'a>(
        &'a self,
        context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        before: Option<&'a Record>,
        after: &'a Record,
    ) -> BoxFuture<'a, Result<Vec<FieldError>, WriteError>> {
        Box::pin(async move {
            let (Some(key), Some(scope)) = (
                after.get("key").and_then(Value::as_str),
                after.get("scope").and_then(Value::as_str),
            ) else {
                // The field validator reports the missing required fields.
                return Ok(Vec::new());
            };
            let Some(scope) = Scope::parse(scope) else {
                return Ok(Vec::new());
            };
            let names = |field: &str| after.get(field).is_some_and(|v| !v.is_null());
            if scope == Scope::User && !names(USER_FIELD) {
                return Ok(vec![FieldError::new(
                    "scope",
                    "enum",
                    "A user value is written through /api/me/setting-values",
                )]);
            }
            if (scope == Scope::Profile) != names(PROFILE_FIELD) {
                return Ok(vec![FieldError::new(
                    PROFILE_FIELD,
                    "required",
                    "A profile value names its profile, and no other value names one",
                )]);
            }
            // Kn-dev spec p9/08 R2, R3: an org-node value names one node below the root, and no
            // other value names one.
            if (scope == Scope::OrgNode) != names(NODE_FIELD) {
                return Ok(vec![FieldError::new(
                    NODE_FIELD,
                    "required",
                    "An org-node value names its node, and no other value names one",
                )]);
            }
            if let (Some(node), Some(tenant)) = (after.get(NODE_FIELD).and_then(Value::as_str), tenant_of(tx))
                && node.parse::<uuid::Uuid>().ok() == Some(tenant.as_uuid())
            {
                return Ok(vec![FieldError::new(
                    NODE_FIELD,
                    ORG_NODE_IS_ROOT,
                    "The root's values are the tenant values: write it at scope tenant",
                )]);
            }
            // Under an apply the frozen map decides, never the live registry (spec p2/31 R30).
            let frozen = context.pipeline.apply().and_then(|apply| apply.definitions());
            let registry = frozen.map_or_else(|| self.0.registry(), |frozen| frozen.registry());
            let view = view_on(registry, tx).await?;
            let value = after.get("value").cloned().unwrap_or(Value::Null);
            let checked = service::definition(&view, key)
                .and_then(|d| service::scope_allowed(d, scope).map(|()| d))
                .and_then(|d| service::value_ok(d, &value, scope, &view).map(|()| d));
            let types = match checked {
                Ok(definition) => service::tenant_credential_types(&definition.schema),
                Err(failure) => return Ok(field_errors(context.registry.prefixes(), &failure)),
            };
            if key == crate::public_media::KEY {
                let previous = before
                    .filter(|record| record.get("key").and_then(Value::as_str) == Some(key))
                    .and_then(|record| record.get("value"));
                let violations = crate::public_media::transition(previous, &value);
                if !violations.is_empty() {
                    return Ok(field_errors(
                        context.registry.prefixes(),
                        &SettingsFailure::Invalid {
                            key: key.to_owned(),
                            violations,
                        },
                    ));
                }
            }
            // Kn-dev spec p4/11 → Limits: a write's wasm budget never outlives its request or its
            // transaction, whichever of the three values is written.
            if let Some(refusal) = budget_cross_check(&view, key, &value) {
                let mut meta = Map::new();
                meta.insert("setting".into(), json!(key));
                return Ok(vec![FieldError::new("value", "crossCheck", refusal).with_meta(meta)]);
            }
            // Spec p3/15 C1: a value naming a tenant credential names one of this tenant's, of an
            // accepted type, locked in this write's transaction, whichever route writes it.
            if let (Some(types), Value::String(name), Tx::Tenant(tenant)) = (types, &value, &mut *tx)
                && let Err(failure) = service::check_tenant_credential(tenant, name, &types).await
            {
                return Ok(field_errors(context.registry.prefixes(), &failure));
            }
            Ok(Vec::new())
        })
    }

    fn reads(&self, _collection: &Collection) -> Vec<StoredRead> {
        // An update checks the merged row; a check can read inherited and sibling values.
        let mut reads = StoredRead::each(
            &Trigger::AnyUpdate,
            SETTING_VALUES,
            &["key", "scope", "value", "profileId", "orgNodeId", "userId"],
        );
        reads.push(StoredRead::new(Trigger::Field("value".into()), SETTING_VALUES, "value"));
        reads.push(StoredRead::new(Trigger::Field("value".into()), TENANTS, "edition"));
        reads.push(StoredRead::new(Trigger::AnyUpdate, TENANTS, "edition"));
        reads
    }
}

#[cfg(test)]
mod budget_tests {
    use super::budget_refusal;

    /// Kn-dev spec p4/11 → Limits (`write_budget_cross_check`).
    #[test]
    fn write_budget_cross_check() {
        assert_eq!(budget_refusal(5000, 25, 60_000), None);
        assert_eq!(budget_refusal(20_000, 20, 60_000), None, "at most the request timeout");
        assert!(budget_refusal(26_000, 25, 60_000).is_some(), "past the request timeout");
        assert!(budget_refusal(5000, 25, 5000).is_some(), "not below the idle timeout");
        assert!(
            budget_refusal(5000, 4, 60_000).is_some(),
            "a lowered request timeout is checked too"
        );
    }
}
