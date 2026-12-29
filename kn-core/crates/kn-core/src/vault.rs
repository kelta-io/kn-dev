//! The tenant credentials vault on the generic record routes and config apply (spec p3/05,
//! stage B): the hooks bound on `credentials`, and the record extension that takes the secret out
//! of a write's body and adds the computed attributes to every answer.
//!
//! - The record route takes `secret` out of the body before any pipeline stage
//!   ([`core_api::extension`]) and hands it to the write as a [`core_metadata::InputOnly`].
//! - [`Consent`] (stage 1a): a write that sets or clears a secret, or changes a binding property,
//!   needs a session or the tenant's PAT consent (C10).
//! - [`Rules`] (stage 8): the credential's type allows the tenant scope (C8), `properties` against
//!   the type's `propertiesSchema` (C2), and the secret against its `secretSchema` and
//!   `vault.secret.max-bytes` (C3, C22), with static details.
//! - [`Store`] (stage 10b): seals a supplied secret under the row's binding in the write's own
//!   transaction, clears it on `null` or on a binding change without one (C4, C7), and audits
//!   every write (C19), never with a value.
//! - [`Deleted`] (a delete guard's `prepare`): audits a delete; the secret goes by foreign key.
//!
//! The secret never reaches a stage, the stored record, an event, a version, the tree or an
//! answer: only these hooks read the [`core_metadata::InputOnly`].
//!
//! Stage C adds the vault's own routes ([`add`]): credential tests ([`credential_test`], C15–C17),
//! the platform credentials ([`platform`], C11, C12) and the read capability ([`capability`],
//! C13, C14), all on [`VaultState`]. Kn-dev spec p4/04 C24 adds a module's read of a tenant
//! credential its install's consent lists ([`module_read`], `modules.credential`).

pub mod api_operation;
pub mod apns;
pub mod capability;
pub mod config_git;
pub mod connector_inbound;
pub mod credential_test;
pub mod fcm;
mod github;
pub mod module_platform;
pub mod module_read;
mod native;
pub mod oidc_client;
pub mod platform;
pub mod relay;
pub(crate) mod store;
pub mod web_enrollment;
pub mod web_push;
pub mod web_push_delivery;
pub mod web_push_store;
pub mod webhook;

use std::sync::Arc;

use core_api::error::ApiError;
use core_api::extension::{Computed, RecordExtension};
use core_metadata::audit;
use core_metadata::hooks::{
    Access, AccessHook, DeleteGuard, EffectHook, HookContext, HooksBuilder, PreLockHook, PreLocked, StoredRead,
    Trigger, ValidatorHook,
};
use core_metadata::store::{self as records, Record, Tx};
use core_metadata::{FieldError, WriteError};
use core_model::Collection;
use core_protection::vault::VaultScope;
use core_vault::types::Scope;
use core_vault::{CredentialType, CredentialTypes, SecretValue, Slot};
use futures::future::BoxFuture;
use kn_audit::Target;
use kn_db::TenantTx;
use kn_outbox::PendingReceipt;
use kn_settings::Settings;
use serde::Serialize;
use serde_json::{Map, Value, json};
use uuid::Uuid;

pub use store::COMPUTED_ATTRIBUTES;

/// The platform's credential types: core's package's and the distribution set's
/// (`core_modules::seed::distribution`: kn-notify's `smtp-login`; kn-dev spec p4/07 C28, read from
/// the registry at serve's startup), the types of platform credentials and of protection's binding
/// check (C6, C11). A tenant's catalog holds the same rows; these are what the platform has.
pub fn embedded_types() -> &'static CredentialTypes {
    static COMPILED: std::sync::OnceLock<CredentialTypes> = std::sync::OnceLock::new();
    static LOADED: std::sync::OnceLock<CredentialTypes> = std::sync::OnceLock::new();
    let slot = if core_modules::seed::loaded() {
        &LOADED
    } else {
        &COMPILED
    };
    slot.get_or_init(|| types_of(core_modules::seed::distribution().unwrap_or(&[])).unwrap_or_default())
}

/// The credential types of core's package and of `modules`' packages, in that order; every
/// problem of every record.
pub fn types_of(modules: &[core_modules::seed::SeedModule]) -> Result<CredentialTypes, Vec<String>> {
    let mut rows: Vec<Map<String, Value>> = Vec::new();
    let seeded = modules
        .iter()
        .flat_map(|module| module.package.files.iter())
        .filter(|file| file.path == "records/credential-types.json")
        .map(|file| file.content.as_str());
    let core = include_str!("../../../metadata/system/records/credential-types.json");
    for package in std::iter::once(core).chain(seeded) {
        let document: Value = serde_json::from_str(package).unwrap_or(Value::Null);
        let records = document
            .get("records")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        rows.extend(records.into_iter().filter_map(|row| match row {
            Value::Object(map) => Some(map),
            _ => None,
        }));
    }
    CredentialTypes::from_records(rows.iter(), core_model::registry::DEFAULT_REGEX_BACKTRACK_LIMIT)
}

/// The state of the vault's routes (stage C): the record routes' state (the tenant test reads
/// the credential through the gate and the record authorization), the platform admin check, the
/// ring, the test runner, the internal token of the capability route and its metric.
#[derive(Clone)]
pub struct VaultState {
    pub(crate) records: core_api::RecordsState<core_authz::RecordGate>,
    pub(crate) authz: core_authz::AuthzState,
    pub(crate) db: kn_db::Db,
    pub(crate) settings: Settings,
    pub(crate) emitter: core_outbox::Emitter,
    pub(crate) keys: Arc<core_protection::FieldKeys>,
    pub(crate) enrollment: Arc<web_enrollment::Authority>,
    pub(crate) runner: credential_test::Runner,
    pub(crate) token: kn_config::Secret<String>,
    pub(crate) metrics: capability::Metrics,
    pub(crate) types: &'static CredentialTypes,
    /// The tenants: `notify.relay`'s `ACTIVE` check and scope (kn-dev spec p5/12 C7).
    pub(crate) tenants: core_tenancy::TenantRegistry,
}

impl std::fmt::Debug for VaultState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("VaultState").finish_non_exhaustive()
    }
}

/// The parts of [`VaultState`], wired once in `service()`.
pub(crate) struct VaultParts {
    pub(crate) records: core_api::RecordsState<core_authz::RecordGate>,
    pub(crate) authz: core_authz::AuthzState,
    pub(crate) db: kn_db::Db,
    pub(crate) settings: Settings,
    pub(crate) emitter: core_outbox::Emitter,
    pub(crate) keys: Arc<core_protection::FieldKeys>,
    pub(crate) enrollment_keys: kn_service::assertion::AssertionKeys,
    pub(crate) outbound: crate::config::Outbound,
    pub(crate) token: kn_config::Secret<String>,
    /// The native call client (kn-dev spec p4/07 C23): a module-owned type's test.
    pub(crate) native: Option<core_modules::native::NativeClient>,
    /// The tenants, for a tenant test's slug.
    pub(crate) tenants: core_tenancy::TenantRegistry,
}

impl VaultState {
    /// The state of `parts`.
    pub(crate) fn new(parts: VaultParts) -> Result<Self, kn_service::BoxError> {
        let VaultParts {
            records,
            authz,
            db,
            settings,
            emitter,
            keys,
            enrollment_keys,
            outbound,
            token,
            native,
            tenants,
        } = parts;
        let egress = Arc::new(
            kn_egress::Egress::new(&outbound.egress_roots).map_err(|e| format!("core's outbound TLS roots: {e}"))?,
        );
        let owners = native::Owners::new(native, db.clone(), tenants.clone(), settings.clone());
        let enrollment = Arc::new(web_enrollment::Authority {
            db: db.clone(),
            tenants: tenants.clone(),
            keys: keys.clone(),
            emitter: emitter.clone(),
            token: token.clone(),
            assertion_keys: enrollment_keys,
            egress: egress.clone(),
            providers: outbound.web_push,
            metrics: web_enrollment::Metrics::new(),
        });
        Ok(Self {
            records,
            authz,
            db,
            runner: credential_test::Runner::new(egress.clone(), owners, settings.clone()),
            enrollment,
            settings,
            emitter,
            keys,
            token,
            metrics: capability::Metrics::global(),
            types: embedded_types(),
            tenants,
        })
    }
}

/// The tenant tests' static path (C15): the generic log routes serve its list and its rows.
pub const CREDENTIAL_TESTS_PATH: &str = "/{slug}/api/credential-tests";
/// The platform credentials' paths (C11).
pub const PLATFORM_CREDENTIALS_PATH: &str = "/{slug}/api/admin/platform-credentials";
/// See [`PLATFORM_CREDENTIALS_PATH`].
pub const PLATFORM_CREDENTIAL_PATH: &str = "/{slug}/api/admin/platform-credentials/{id}";
/// The platform credential tests' paths (C15).
pub const PLATFORM_CREDENTIAL_TESTS_PATH: &str = "/{slug}/api/admin/platform-credential-tests";
/// See [`PLATFORM_CREDENTIAL_TESTS_PATH`].
pub const PLATFORM_CREDENTIAL_TEST_PATH: &str = "/{slug}/api/admin/platform-credential-tests/{id}";

/// The platform lists' parameters: pages and their one filter.
/// A failed seal as a write error: a key the provider cannot give is `503 KEY_UNAVAILABLE`, a
/// revoked or destroyed key `409 TENANT_KEY_REVOKED` (spec p10/18 R10, R27); the rest is internal
/// and names no value.
pub(crate) fn seal_error(error: core_vault::seal::SealError) -> WriteError {
    use core_vault::seal::SealError;
    match error {
        SealError::KeyUnavailable => WriteError::Unavailable {
            code: "KEY_UNAVAILABLE",
            detail: "The encryption key service did not answer; nothing was written".to_owned(),
            retry_after_secs: 5,
        },
        SealError::KeyRevoked => WriteError::Conflict {
            code: "TENANT_KEY_REVOKED",
            detail: "This tenant's encryption keys are revoked; secrets cannot be written".to_owned(),
            meta: serde_json::Map::new(),
        },
        other => WriteError::Internal(format!("sealing a credential secret failed: {other}")),
    }
}

const PLATFORM_LIST: kn_jsonapi::Policy = kn_jsonapi::Policy::new().page().filter();

/// Adds the vault's routes (stage C).
pub fn add<S>(routes: kn_service::Routes<S>) -> kn_service::Routes<S>
where
    S: Clone + Send + Sync + 'static,
    VaultState: axum::extract::FromRef<S>,
{
    routes
        .post(capability::PATH, capability::read)
        .post(web_enrollment::PATH, web_enrollment::enroll)
        .post_api(
            module_read::PATH,
            &kn_jsonapi::Policy::NONE,
            core_authz::error::enveloped(module_read::read),
        )
        .get_api(CREDENTIAL_TESTS_PATH, &core_api::routes::LIST, list_tests)
        .post_api(CREDENTIAL_TESTS_PATH, &kn_jsonapi::Policy::NONE, create_test)
        .get_api(
            PLATFORM_CREDENTIALS_PATH,
            &PLATFORM_LIST,
            core_authz::error::enveloped(platform::list),
        )
        .post_api(
            PLATFORM_CREDENTIALS_PATH,
            &kn_jsonapi::Policy::NONE,
            core_authz::error::enveloped(platform::create),
        )
        .get_api(
            PLATFORM_CREDENTIAL_PATH,
            &kn_jsonapi::Policy::NONE,
            core_authz::error::enveloped(platform::get),
        )
        .patch_api(
            PLATFORM_CREDENTIAL_PATH,
            &kn_jsonapi::Policy::NONE,
            core_authz::error::enveloped(platform::update),
        )
        .delete_api(
            PLATFORM_CREDENTIAL_PATH,
            &kn_jsonapi::Policy::NONE,
            core_authz::error::enveloped(platform::delete),
        )
        .get_api(
            PLATFORM_CREDENTIAL_TESTS_PATH,
            &PLATFORM_LIST,
            core_authz::error::enveloped(platform::list_tests),
        )
        .post_api(
            PLATFORM_CREDENTIAL_TESTS_PATH,
            &kn_jsonapi::Policy::NONE,
            core_authz::error::enveloped(platform::create_test),
        )
        .get_api(
            PLATFORM_CREDENTIAL_TEST_PATH,
            &kn_jsonapi::Policy::NONE,
            core_authz::error::enveloped(platform::get_test),
        )
}

/// `GET /{slug}/api/credential-tests`: the generic log list (the static `POST` would otherwise
/// shadow it).
async fn list_tests(
    axum::extract::State(state): axum::extract::State<VaultState>,
    request_id: kn_service::RequestId,
    head: core_settings::api::RequestHead,
    axum::extract::Path(slug): axum::extract::Path<String>,
) -> axum::response::Response {
    core_api::records::list(
        axum::extract::State(state.records.clone()),
        request_id,
        head,
        axum::extract::Path((slug, credential_test::CREDENTIAL_TESTS.to_owned())),
    )
    .await
}

/// `POST /{slug}/api/credential-tests` (C15): see [`credential_test`].
async fn create_test(
    axum::extract::State(state): axum::extract::State<VaultState>,
    request_id: kn_service::RequestId,
    head: core_settings::api::RequestHead,
    bytes: axum::body::Bytes,
) -> axum::response::Response {
    let ctx = core_api::records::context(request_id, &head, &state.settings);
    let mut response = match credential_test::tenant(&state, &ctx, &head, &bytes).await {
        Ok(response) => response,
        Err(error) => ctx.error(error),
    };
    response.headers_mut().insert(
        axum::http::header::CACHE_CONTROL,
        axum::http::HeaderValue::from_static("no-store"),
    );
    response
}

/// The config type of tenant credentials.
pub const CREDENTIALS: &str = "credentials";
/// The catalog of credential types.
pub const CREDENTIAL_TYPES: &str = "credential-types";
/// The input-only attribute of a credential write.
pub const SECRET: &str = "secret";
/// The platform setting that caps a secret's RFC 8785 form (C22).
pub const MAX_BYTES: &str = "vault.secret.max-bytes";
/// The default of [`MAX_BYTES`], used when its value cannot be read.
const DEFAULT_MAX_BYTES: usize = 16_384;
/// The constraint code of a type whose `scopes` lack the row's scope (C8).
pub const CREDENTIAL_TYPE_NOT_ALLOWED: &str = "credentialTypeNotAllowed";
/// The constraint code of a credential whose stored type the catalog cannot read (C1), and of a
/// `credential-types` write outside the entry contract.
pub const CREDENTIAL_TYPE_INVALID: &str = "credentialTypeInvalid";
/// The `meta` member of a write that cleared the secret (C7).
pub const SECRET_CLEARED: &str = "secretCleared";

/// The access hook of `credentials` (C10).
pub const CONSENT_HOOK: &str = "vault-consent";
/// The validator of `credentials` (C2, C3, C8).
pub const RULES_HOOK: &str = "vault-rules";
/// The effect hook of `credentials` (C4, C7, C19).
pub const STORE_HOOK: &str = "vault-store";
/// The delete guard of `credentials` whose `prepare` audits the delete (C19).
pub const DELETED_HOOK: &str = "vault-deleted";
/// The delete guard of `credentials` that refuses a credential a tenant setting names (spec p3/15 C1).
pub const CONNECTED_HOOK: &str = "vault-connected";
/// The validator of `credential-types` (C1): every write keeps the entry contract.
pub const TYPE_RULES_HOOK: &str = "vault-type-rules";

/// Binds the vault's hooks on `credentials` and `credential-types`: bind after the permission and
/// consent hooks.
pub fn bind(builder: HooksBuilder, settings: &Settings) -> HooksBuilder {
    builder
        .validator(CREDENTIAL_TYPES, TYPE_RULES_HOOK, Arc::new(TypeRules))
        .access(CREDENTIALS, CONSENT_HOOK, Arc::new(Consent(settings.clone())))
        .pre_lock(CREDENTIALS, "web-push-app-fence", Arc::new(WebPushAppFence))
        .validator(CREDENTIALS, RULES_HOOK, Arc::new(Rules(settings.clone())))
        .effect(CREDENTIALS, STORE_HOOK, Arc::new(Store(settings.clone())))
        .delete_guard(CREDENTIALS, CONNECTED_HOOK, Arc::new(Connected(settings.clone())))
        .delete_guard(CREDENTIALS, DELETED_HOOK, Arc::new(Deleted))
}

/// The record extension of `credentials`, registered on the record routes in `main()`.
#[derive(Debug, Default)]
pub struct Extension;

impl RecordExtension for Extension {
    fn input_only(&self) -> &'static [&'static str] {
        &[SECRET]
    }

    fn computed<'a>(&'a self, tx: &'a mut TenantTx<'_>, ids: &'a [Uuid]) -> BoxFuture<'a, Result<Computed, ApiError>> {
        Box::pin(async move { store::computed(tx, ids).await.map_err(|e| ApiError::internal(&e)) })
    }
}

fn text<'r>(record: &'r Record, name: &str) -> Option<&'r str> {
    record.get(name).and_then(Value::as_str)
}

fn id_of(record: &Record) -> Result<Uuid, WriteError> {
    text(record, "id")
        .and_then(|id| Uuid::parse_str(id).ok())
        .ok_or_else(|| WriteError::Internal("a credential without an id".into()))
}

fn properties(record: Option<&Record>) -> Value {
    record
        .and_then(|r| r.get("properties"))
        .filter(|v| !v.is_null())
        .cloned()
        .unwrap_or_else(|| Value::Object(Map::new()))
}

/// The regex backtrack limit of `credentials.properties`.
fn backtrack(collection: &Collection) -> usize {
    collection
        .field("properties")
        .map_or(core_model::registry::DEFAULT_REGEX_BACKTRACK_LIMIT, |f| {
            f.backtrack_limit()
        })
}

/// The type `key` names, read from the tenant's catalog in the write's transaction; `None` when
/// the catalog has no such row (the reference guard answers that). A stored row the catalog
/// cannot read (stored before its write was checked) is `400 credentialTypeInvalid` at
/// `credentialType`, never a `500`: the problem is the type's, and the detail says so.
async fn credential_type(
    context: &HookContext<'_>,
    tx: &mut Tx<'_, '_>,
    key: &str,
) -> Result<Option<CredentialType>, WriteError> {
    let Some(catalog) = context.registry.get(CREDENTIAL_TYPES) else {
        return Err(WriteError::Internal(
            "the credential-types catalog is not registered".into(),
        ));
    };
    let rows = records::find_by(tx, catalog, "key", &Value::String(key.to_owned())).await?;
    let Some(row) = rows.first() else {
        return Ok(None);
    };
    let types = CredentialTypes::from_records([row], backtrack(context.collection)).map_err(|problems| {
        tracing::warn!(credential_type = key, problems = %problems.join("; "), "a stored credential type breaks the entry contract");
        WriteError::Validation(vec![FieldError::new(
            "credentialType",
            CREDENTIAL_TYPE_INVALID,
            format!("Credential type '{key}' is not valid: {}", problems.join("; ")),
        )])
    })?;
    Ok(types.get(key).cloned())
}

/// The type of the credential `after` (create) or `before` (update): `credentialType` is
/// immutable, so the stored one wins.
fn type_key<'r>(before: Option<&'r Record>, after: &'r Record) -> Option<&'r str> {
    before
        .and_then(|b| text(b, "credentialType"))
        .or_else(|| text(after, "credentialType"))
}

/// The supplied secret of this write: `None` when omitted, `Some(None)` on `null`.
fn supplied<'p>(context: &HookContext<'p>) -> Option<Option<&'p SecretValue>> {
    let input = context.pipeline.input_only(CREDENTIALS)?;
    let value = input.get(SECRET)?;
    Some((!value.expose().is_null()).then_some(value))
}

async fn max_bytes(settings: &Settings, tx: &mut Tx<'_, '_>) -> Result<usize, WriteError> {
    let view = core_settings::hooks::view_for_tx(settings, tx).await?;
    Ok(view
        .get::<u64>(MAX_BYTES)
        .ok()
        .and_then(|n| usize::try_from(n).ok())
        .unwrap_or(DEFAULT_MAX_BYTES))
}

/// Spec p3/05 C10: see the module docs.
pub struct Consent(Settings);

impl std::fmt::Debug for Consent {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Consent").finish_non_exhaustive()
    }
}

impl AccessHook for Consent {
    fn check<'a>(
        &'a self,
        context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        access: Access,
        stored: Option<&'a Record>,
        body: Option<&'a Record>,
    ) -> BoxFuture<'a, Result<(), WriteError>> {
        Box::pin(async move {
            if access == Access::Delete {
                return Ok(());
            }
            let mut needs = supplied(&context).is_some();
            if !needs
                && access == Access::Update
                && let (Some(stored), Some(body)) = (stored, body)
                && body.contains_key("properties")
                && let Some(key) = text(stored, "credentialType")
                && let Some(kind) = credential_type(&context, tx, key).await?
            {
                needs = kind.binding_changed(&properties(Some(stored)), &properties(Some(body)));
            }
            if needs {
                core_authz::hooks::require_session_or_consent(&self.0, &context, tx).await?;
            }
            Ok(())
        })
    }

    fn reads(&self, collection: &Collection) -> Vec<StoredRead> {
        // An update that sends `properties` compares its binding with the stored one.
        let trigger = || Trigger::Field("properties".to_owned());
        vec![
            StoredRead::new(trigger(), collection.name(), "properties"),
            StoredRead::new(trigger(), collection.name(), "credentialType"),
        ]
    }
}

/// Spec p3/05 C1: a `credential-types` row keeps the entry contract (kn-protocol
/// `credential-type-schema.v1`) on every write, each problem at its pointer, so the catalog never
/// holds a type a credential write cannot read.
#[derive(Debug)]
pub struct TypeRules;

impl ValidatorHook for TypeRules {
    fn validate<'a>(
        &'a self,
        context: HookContext<'a>,
        _tx: &'a mut Tx<'_, '_>,
        _before: Option<&'a Record>,
        after: &'a Record,
    ) -> BoxFuture<'a, Result<Vec<FieldError>, WriteError>> {
        Box::pin(async move {
            let limit = context
                .collection
                .field("propertiesSchema")
                .map_or(core_model::registry::DEFAULT_REGEX_BACKTRACK_LIMIT, |f| {
                    f.backtrack_limit()
                });
            Ok(core_vault::types::entry_findings(after, limit)
                .into_iter()
                .map(|problem| {
                    FieldError::new(
                        problem.pointer.trim_start_matches('/'),
                        CREDENTIAL_TYPE_INVALID,
                        problem.detail,
                    )
                })
                .collect())
        })
    }

    fn reads(&self, collection: &Collection) -> Vec<StoredRead> {
        // An update checks the merged row.
        ["key", "owner", "scopes", "propertiesSchema", "secretSchema", "testable"]
            .into_iter()
            .map(|field| StoredRead::new(Trigger::AnyUpdate, collection.name(), field))
            .collect()
    }
}

/// Spec p3/05 C2, C3, C8: see the module docs.
pub struct Rules(Settings);

impl std::fmt::Debug for Rules {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Rules").finish_non_exhaustive()
    }
}

/// The current key reader locks the connected app before locking candidate credential rows.
/// Key updates/deletions use the same row exclusively, including activation and retirement.
/// `PreLocked` checks the observed properties after the credential row is locked.
struct WebPushAppFence;

impl PreLockHook for WebPushAppFence {
    fn lock<'a>(
        &'a self,
        context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        id: Uuid,
    ) -> BoxFuture<'a, Result<Option<PreLocked>, WriteError>> {
        Box::pin(async move {
            let Some(before) = records::find(tx, context.collection, id, false).await? else {
                return Ok(None);
            };
            if text(&before, "credentialType") != Some(core_vault::web_push::TYPE) {
                return Ok(None);
            }
            let Some(raw) = before.get("properties") else {
                return Ok(None);
            };
            if let Some(app_id) = raw.get("appId").and_then(Value::as_str) {
                web_push::lock_app_for_key_write(tx, app_id).await?;
            }
            Ok(Some(PreLocked {
                attribute: "properties",
                value: raw.clone(),
            }))
        })
    }
}

impl ValidatorHook for Rules {
    fn validate<'a>(
        &'a self,
        context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        before: Option<&'a Record>,
        after: &'a Record,
    ) -> BoxFuture<'a, Result<Vec<FieldError>, WriteError>> {
        Box::pin(async move {
            let Some(key) = type_key(before, after) else {
                return Ok(Vec::new());
            };
            let Some(kind) = credential_type(&context, tx, key).await? else {
                // The reference guard refuses a type the catalog does not hold.
                return Ok(Vec::new());
            };
            let mut errors = Vec::new();
            if !kind.allows(Scope::Tenant) {
                errors.push(FieldError::new(
                    "credentialType",
                    CREDENTIAL_TYPE_NOT_ALLOWED,
                    format!("Credential type '{key}' cannot be used by a tenant credential"),
                ));
            }
            for violation in kind.validate_properties(&properties(Some(after)), backtrack(context.collection)) {
                errors.push(FieldError::new(
                    &format!("properties{}", violation.path),
                    violation.code,
                    violation.message,
                ));
            }
            if key == core_vault::web_push::TYPE {
                let proposed = core_vault::web_push::Properties::parse(&properties(Some(after)));
                match proposed {
                    Some(proposed) => {
                        if (before.is_none() || matches!(supplied(&context), Some(Some(_))))
                            && !web_push::app_registered(tx, &proposed).await?
                        {
                            errors.push(FieldError::new("properties/appId", "reference", "The app must be an active public connected app of this tenant with the registered HTTPS origin"));
                        }
                        if before.is_some_and(|old| {
                            core_vault::web_push::Properties::parse(&properties(Some(old))).is_none_or(|previous| {
                                previous.app_id != proposed.app_id
                                    || previous.origin != proposed.origin
                                    || previous.key_version != proposed.key_version
                                    || previous.public_key != proposed.public_key
                            })
                        }) {
                            errors.push(FieldError::new(
                                "properties",
                                "immutable",
                                "Create a new VAPID key version to change the application, origin or public key",
                            ));
                        }
                        if let Some(Some(secret)) = supplied(&context)
                            && !proposed.matches_key(secret.expose())
                        {
                            errors.push(FieldError::new(
                                SECRET,
                                "keyMismatch",
                                "The private scalar must match the P-256 public key",
                            ));
                        }
                    }
                    None => errors.push(FieldError::new("properties", "format", "Invalid VAPID key binding")),
                }
            }
            if let Some(Some(secret)) = supplied(&context) {
                let max = max_bytes(&self.0, tx).await?;
                for error in kind.validate_secret(secret, max, backtrack(context.collection)) {
                    errors.push(FieldError::new(
                        &format!("{SECRET}{}", error.pointer),
                        error.code,
                        error.detail,
                    ));
                }
            }
            Ok(errors)
        })
    }

    fn reads(&self, collection: &Collection) -> Vec<StoredRead> {
        // An update validates the merged properties of the stored type.
        vec![
            StoredRead::new(Trigger::AnyUpdate, collection.name(), "credentialType"),
            StoredRead::new(Trigger::AnyUpdate, collection.name(), "properties"),
        ]
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct CreatedDetails<'a> {
    credential_type: &'a str,
    secret_set: bool,
    properties: &'a Value,
}

#[derive(Serialize)]
struct UpdatedDetails<'a> {
    changed: Vec<String>,
    properties: &'a Value,
}

#[derive(Serialize)]
struct NoDetails {}

#[derive(Serialize)]
struct ClearedDetails {
    reason: &'static str,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct DeletedDetails<'a> {
    credential_type: &'a str,
}

/// The audit builder of a credential event.
fn event(context: &HookContext<'_>, name: &str, record: &Record) -> Result<kn_audit::AuditEventBuilder, WriteError> {
    let id = id_of(record)?;
    Ok(
        audit::builder(name, context.actor, context.correlation_id, context.client).target(Some(Target::new(
            "credential",
            id.to_string(),
            text(record, "name").map(str::to_owned),
        ))),
    )
}

/// Kn-dev spec p10/16 R40: the secret of a `connector-webhook-secret` credential was set, a
/// security event of its own beside the credential's `vault-credential.secret-set`.
async fn webhook_secret_set(
    context: &HookContext<'_>,
    tx: &mut Tx<'_, '_>,
    stored: &Record,
) -> Result<Option<PendingReceipt>, WriteError> {
    if text(stored, "credentialType") != Some(core_vault::capabilities::WEBHOOK_SECRET_TYPE) {
        return Ok(None);
    }
    let connector = properties(Some(stored))
        .get("connector")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    let details = serde_json::json!({"connector": connector});
    record_event(context, tx, "connector-webhook-secret.set", stored, &details)
        .await
        .map(Some)
}

async fn record_event<T: Serialize>(
    context: &HookContext<'_>,
    tx: &mut Tx<'_, '_>,
    name: &str,
    record: &Record,
    details: &T,
) -> Result<PendingReceipt, WriteError> {
    let queue = audit::queue(context)?;
    let built = event(context, name, record)?.details(details).build();
    audit::record(queue, tx, built.map_err(audit::refused)?).await
}

/// Spec p3/05 C4, C7, C19: see the module docs.
pub struct Store(Settings);

impl std::fmt::Debug for Store {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Store").finish_non_exhaustive()
    }
}

impl Store {
    /// Seals `secret` under `stored`'s binding and stores it.
    async fn seal(
        &self,
        context: &HookContext<'_>,
        tx: &mut Tx<'_, '_>,
        kind: &CredentialType,
        stored: &Record,
        secret: &SecretValue,
    ) -> Result<(), WriteError> {
        let tenant = tx
            .tenant()
            .ok_or_else(|| WriteError::Internal("a credential needs a tenant transaction".into()))?;
        let keys = context
            .pipeline
            .field_keys()
            .ok_or_else(|| WriteError::Internal("the vault needs the field-protection ring".into()))?;
        let credential = id_of(stored)?;
        let props = properties(Some(stored));
        let binding = kind
            .binding_digest(&props)
            .ok_or_else(|| WriteError::Internal("a credential's binding properties do not normalize".into()))?;
        let slot = Slot {
            scope: VaultScope::Tenant(tenant.as_uuid()),
            credential,
            credential_type: kind.key(),
            binding,
        };
        let max = max_bytes(&self.0, tx).await?;
        // Validated at stage 8; a failure here names no value.
        let sealed = core_vault::seal(keys, &slot, secret, max).await.map_err(seal_error)?;
        store::put(tx, tenant.as_uuid(), credential, &sealed, context.actor.stamp(tenant)).await
    }

    async fn clear(&self, tx: &mut Tx<'_, '_>, stored: &Record) -> Result<bool, WriteError> {
        let tenant = tx
            .tenant()
            .ok_or_else(|| WriteError::Internal("a credential needs a tenant transaction".into()))?;
        store::remove(tx, tenant.as_uuid(), id_of(stored)?).await
    }
}

impl EffectHook for Store {
    fn after_write<'a>(
        &'a self,
        context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        previous: Option<&'a Record>,
        stored: &'a Record,
    ) -> BoxFuture<'a, Result<Vec<PendingReceipt>, WriteError>> {
        Box::pin(async move {
            let key = type_key(previous, stored)
                .ok_or_else(|| WriteError::Internal("a credential without a type".into()))?
                .to_owned();
            let kind = credential_type(&context, tx, &key)
                .await?
                .ok_or_else(|| WriteError::Internal(format!("credential type {key} is not in the catalog")))?;
            let secret = supplied(&context);
            let props = properties(Some(stored));
            let mut pending = Vec::new();
            let Some(previous) = previous else {
                let sealed = if let Some(Some(secret)) = secret {
                    self.seal(&context, tx, &kind, stored, secret).await?;
                    true
                } else {
                    false
                };
                let details = CreatedDetails {
                    credential_type: &key,
                    secret_set: sealed,
                    properties: &props,
                };
                pending.push(record_event(&context, tx, "vault-credential.created", stored, &details).await?);
                if sealed {
                    pending
                        .push(record_event(&context, tx, "vault-credential.secret-set", stored, &NoDetails {}).await?);
                    pending.extend(webhook_secret_set(&context, tx, stored).await?);
                }
                return Ok(pending);
            };
            let changed: Vec<String> = core_metadata::history::changed_fields(context.collection, previous, stored)
                .into_iter()
                .filter(|name| !matches!(name.as_str(), "updatedAt" | "updatedBy"))
                .collect();
            if !changed.is_empty() {
                let details = UpdatedDetails {
                    changed,
                    properties: &props,
                };
                pending.push(record_event(&context, tx, "vault-credential.updated", stored, &details).await?);
            }
            let cleared = match secret {
                Some(Some(secret)) => {
                    // A rebind with a secret seals the new one under the new binding.
                    self.seal(&context, tx, &kind, stored, secret).await?;
                    pending
                        .push(record_event(&context, tx, "vault-credential.secret-set", stored, &NoDetails {}).await?);
                    pending.extend(webhook_secret_set(&context, tx, stored).await?);
                    None
                }
                Some(None) => self.clear(tx, stored).await?.then_some("explicit"),
                None if kind.binding_changed(&properties(Some(previous)), &props) => {
                    self.clear(tx, stored).await?.then_some("binding-changed")
                }
                None => None,
            };
            if let Some(reason) = cleared {
                let details = ClearedDetails { reason };
                pending.push(record_event(&context, tx, "vault-credential.secret-cleared", stored, &details).await?);
                if let Some(input) = context.pipeline.input_only(CREDENTIALS) {
                    input.report(SECRET_CLEARED, json!(true));
                }
            }
            Ok(pending)
        })
    }
}

/// Spec p3/15 C1: a credential a tenant setting names (a definition whose `x-kn-ref` is
/// `credentials`, `config.git.credential` among them) is `409 IN_USE`. The values are read in the
/// delete's transaction, and a setting write reads the credential `FOR SHARE`, so the two order.
pub struct Connected(Settings);

impl std::fmt::Debug for Connected {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Connected").finish_non_exhaustive()
    }
}

/// The keys of `keys` whose definition names a tenant credential.
fn credential_keys(registry: &kn_settings::Registry, keys: Vec<String>) -> Vec<String> {
    keys.into_iter()
        .filter(|key| {
            registry
                .definition(key)
                .is_some_and(|d| core_settings::service::tenant_credential_types(&d.schema).is_some())
        })
        .collect()
}

impl DeleteGuard for Connected {
    fn check<'a>(
        &'a self,
        _context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        record: &'a Record,
        _confirmed: bool,
    ) -> BoxFuture<'a, Result<(), WriteError>> {
        Box::pin(async move {
            let Some(name) = text(record, "name") else {
                return Ok(());
            };
            // A tenant's credentials are written only in its own `TenantTx`.
            let Tx::Tenant(tenant) = tx else {
                return Ok(());
            };
            let keys: Vec<String> = sqlx::query_scalar(
                "SELECT DISTINCT key FROM setting_value WHERE tenant_id = $1 AND value = to_jsonb($2::text) ORDER BY key",
            )
            .bind(tenant.tenant().as_uuid())
            .bind(name)
            .fetch_all(tenant.conn())
            .await?;
            let keys = credential_keys(&self.0.registry(), keys);
            if keys.is_empty() {
                return Ok(());
            }
            let mut meta = Map::new();
            meta.insert("settings".into(), json!(keys));
            Err(WriteError::Conflict {
                code: core_metadata::guards::references::IN_USE,
                detail: format!("Credential '{name}' is named by the setting {}", keys.join(", ")),
                meta,
            })
        })
    }

    fn reads(&self, collection: &Collection) -> Vec<StoredRead> {
        vec![StoredRead::new(Trigger::Delete, collection.name(), "name")]
    }
}

/// Spec p3/05 C19: the delete's audit, enqueued once every guard passed.
#[derive(Debug)]
pub struct Deleted;

impl DeleteGuard for Deleted {
    fn check<'a>(
        &'a self,
        _context: HookContext<'a>,
        _tx: &'a mut Tx<'_, '_>,
        _record: &'a Record,
        _confirmed: bool,
    ) -> BoxFuture<'a, Result<(), WriteError>> {
        Box::pin(async { Ok(()) })
    }

    fn reads(&self, collection: &Collection) -> Vec<StoredRead> {
        // The audit names the deleted credential's type.
        vec![StoredRead::new(Trigger::Delete, collection.name(), "credentialType")]
    }

    fn prepare<'a>(
        &'a self,
        context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        record: &'a Record,
    ) -> BoxFuture<'a, Result<Vec<PendingReceipt>, WriteError>> {
        Box::pin(async move {
            let details = DeletedDetails {
                credential_type: text(record, "credentialType").unwrap_or_default(),
            };
            Ok(vec![
                record_event(&context, tx, "vault-credential.deleted", record, &details).await?,
            ])
        })
    }
}
