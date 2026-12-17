//! Credential tests (spec p3/05 C15–C17): `POST /{slug}/api/credential-tests` (a tenant's) and
//! `POST /{slug}/api/admin/platform-credential-tests` (the platform admin's, [`super::platform`]).
//!
//! A test runs in three steps, so no transaction is open while the destination answers:
//!
//! 1. **tx1** locks the credential's state row: a test that started less than
//!    `vault.test.min-interval-seconds` ago is `429 CREDENTIAL_TEST_TOO_SOON`; one more test past
//!    the owner's `vault.test.max-per-minute` is the same `429`; both carry `Retry-After`. It opens
//!    the secret: none is `SECRET_MISSING`, an envelope that does not open `SECRET_UNAVAILABLE`,
//!    and neither calls out. A type without a test was refused before (`422
//!    CREDENTIAL_TYPE_NOT_TESTABLE`), so it spends no budget.
//! 2. **The call**, outside any transaction, by the type's owner: core's `github-token`
//!    ([`super::github`], through `kn-egress`), or a type owned by `module:<id>` by that module as
//!    a native call ([`super::native`], kn-dev spec p4/07 C23: kn-notify's `smtp-login`).
//!    The secret is dropped when it ends.
//! 3. **tx2** stores the row (never the destination's body), copies `status`, `code` and
//!    `testedAt` to the credential, keeps the newest `vault.tests.keep-per-credential`, and audits
//!    `*.tested`.
//!
//! Test rows are written by the vault's store, like `config_apply` rows (the log collections'
//! pattern), not by the record pipeline: the collection is read-only to every writer but this.

use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::body::Bytes;
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::Response;
use core_api::error::ApiError;
use core_api::{Context, Gate, Operation};
use core_metadata::WriteError;
use core_metadata::store::{self as records, Tx};
use core_protection::vault::VaultScope;
use core_query::Fresh;
use core_vault::{CredentialType, SecretValue, Slot};
use kn_audit::Target;
use kn_audit::details::VaultCredentialTested;
use kn_egress::{Egress, Policy};
use kn_jsonapi::Source;
use kn_settings::{Settings, View};
use serde_json::{Value, json};
use uuid::Uuid;

use super::store::{self, TestRow};
use super::{CREDENTIALS, VaultState, native};

/// The tests' collection.
pub const CREDENTIAL_TESTS: &str = "credential-tests";

/// `vault.test.timeout-ms` (C22).
pub const TIMEOUT_MS: &str = "vault.test.timeout-ms";
/// `vault.test.min-interval-seconds` (C22).
pub const MIN_INTERVAL: &str = "vault.test.min-interval-seconds";
/// `vault.test.max-per-minute` (C22).
pub const MAX_PER_MINUTE: &str = "vault.test.max-per-minute";
/// `vault.tests.keep-per-credential` (C22).
pub const KEEP: &str = "vault.tests.keep-per-credential";
/// The egress policy's settings (C18, C22).
pub const ALLOWED_PORTS: &str = "net.egress.allowed-ports";
/// See [`ALLOWED_PORTS`].
pub const ALLOWED_HOSTS: &str = "net.egress.allowed-hosts";
/// See [`ALLOWED_PORTS`].
pub const DENIED_CIDRS: &str = "net.egress.denied-cidrs";

/// `422`: the type has no test.
pub const NOT_TESTABLE: &str = "CREDENTIAL_TYPE_NOT_TESTABLE";
/// `429`: inside the cooldown or past the budget.
pub const TOO_SOON: &str = "CREDENTIAL_TEST_TOO_SOON";

/// Every code a test records (kn-protocol `credential-test.v1` `$defs/code`).
pub const CODES: [&str; 11] = [
    "OK",
    "SECRET_MISSING",
    "SECRET_UNAVAILABLE",
    "TLS_REQUIRED",
    "DESTINATION_BLOCKED",
    "UNREACHABLE",
    "TIMEOUT",
    "TLS_FAILED",
    "REJECTED",
    "INSUFFICIENT_ACCESS",
    "UNEXPECTED_ANSWER",
];

/// `code` when it is one of [`CODES`], else `UNEXPECTED_ANSWER`.
pub(crate) fn known_code(code: &str) -> &'static str {
    CODES
        .iter()
        .find(|known| **known == code)
        .copied()
        .unwrap_or("UNEXPECTED_ANSWER")
}

/// A test's result (C16).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Outcome {
    /// One of [`CODES`].
    pub code: &'static str,
    /// The destination's HTTP status, when an HTTP answer arrived.
    pub http_status: Option<u16>,
}

impl Outcome {
    /// A result without an HTTP answer.
    pub(crate) fn of(code: &'static str) -> Self {
        Self {
            code,
            http_status: None,
        }
    }

    /// `PASSED` for `OK`, else `FAILED`.
    pub(crate) fn status(&self) -> &'static str {
        if self.code == "OK" { "PASSED" } else { "FAILED" }
    }
}

/// The outbound half of a test: the guarded client and the owners' native calls.
#[derive(Clone)]
pub(crate) struct Runner {
    egress: Arc<Egress>,
    owners: native::Owners,
    settings: Settings,
}

impl std::fmt::Debug for Runner {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Runner")
            .field("owners", &self.owners)
            .finish_non_exhaustive()
    }
}

/// The egress policy of the platform's `net.egress.*` values; `None` when they do not parse,
/// which refuses every destination.
pub(crate) fn policy(view: &View) -> Option<Policy> {
    let ports: Vec<u16> = view.get(ALLOWED_PORTS).ok()?;
    let hosts: Vec<String> = view.get(ALLOWED_HOSTS).unwrap_or_default();
    let cidrs: Vec<String> = view.get(DENIED_CIDRS).ok()?;
    Policy::new(&ports, &hosts, &cidrs).ok()
}

impl Runner {
    /// The runner of `egress` (core's own types) and `owners` (a module-owned type's test, kn-dev
    /// spec p4/07 C23).
    pub(crate) fn new(egress: Arc<Egress>, owners: native::Owners, settings: Settings) -> Self {
        Self {
            egress,
            owners,
            settings,
        }
    }

    /// Calls the destination of a `kind` credential in `scope` with `properties` and `secret`:
    /// core's `github-token` through `kn-egress`; a type owned by `module:<id>`, by that module
    /// as a native call. A test that cannot be run (the owner not deployed or failing, a type
    /// without an engine) is `Err`.
    pub(crate) async fn run(
        &self,
        kind: &CredentialType,
        scope: native::TestScope,
        properties: &Value,
        secret: &SecretValue,
    ) -> Result<Outcome, native::Unavailable> {
        let platform = self.settings.platform();
        let timeout_ms = platform.u64_or(TIMEOUT_MS, 10_000).clamp(1_000, 30_000);
        if let Some(module_id) = kind.owner().strip_prefix("module:") {
            return self
                .owners
                .test(module_id, kind.key(), scope, properties, secret, timeout_ms)
                .await;
        }
        match kind.key() {
            "github-token" => {
                let Some(policy) = policy(&platform) else {
                    return Ok(Outcome::of("DESTINATION_BLOCKED"));
                };
                let timeout = Duration::from_millis(timeout_ms);
                Ok(super::github::test(&self.egress, &policy, properties, secret, timeout).await)
            }
            _ => Err(native::Unavailable),
        }
    }
}

/// What tx1 left for the call: a result already, or an opened secret.
pub(crate) enum Prepared {
    /// No call: `SECRET_MISSING` or `SECRET_UNAVAILABLE`.
    Done(Outcome),
    /// Call the destination with this secret.
    Call(SecretValue),
}

/// Opens `envelope` (none: `SECRET_MISSING`) for `slot`'s credential.
pub(crate) async fn prepare(keys: &core_protection::FieldKeys, slot: &Slot<'_>, envelope: Option<Vec<u8>>) -> Prepared {
    match envelope {
        None => Prepared::Done(Outcome::of("SECRET_MISSING")),
        Some(envelope) => match core_vault::open(keys, slot, &envelope).await {
            Ok(secret) => Prepared::Call(secret),
            Err(_) => Prepared::Done(Outcome::of("SECRET_UNAVAILABLE")),
        },
    }
}

/// The relationship id of a `<type>` test document's `credential`, checked.
pub(crate) fn parse(
    bytes: &[u8],
    test_type: &str,
    credential_type: &str,
    stored: impl FnOnce(&str) -> Option<Uuid>,
) -> Result<Uuid, ApiError> {
    let malformed = |pointer: &str| {
        ApiError::new(
            StatusCode::BAD_REQUEST,
            "INVALID_PAYLOAD",
            format!("Malformed {test_type} document"),
        )
        .with_source(Source::Pointer(pointer.to_owned()))
    };
    let document: Value = serde_json::from_slice(bytes).map_err(|_| malformed("/data"))?;
    let data = document
        .get("data")
        .and_then(Value::as_object)
        .ok_or_else(|| malformed("/data"))?;
    if data.get("type").and_then(Value::as_str) != Some(test_type) {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "TYPE_MISMATCH",
            format!("The resource type must be {test_type}"),
        )
        .with_source(Source::Pointer("/data/type".to_owned())));
    }
    if data
        .get("attributes")
        .is_some_and(|a| a.as_object().is_none_or(|a| !a.is_empty()))
    {
        return Err(malformed("/data/attributes"));
    }
    let linkage = document
        .pointer("/data/relationships/credential/data")
        .ok_or_else(|| malformed("/data/relationships/credential"))?;
    if linkage.get("type").and_then(Value::as_str) != Some(credential_type) {
        return Err(malformed("/data/relationships/credential/data/type"));
    }
    linkage
        .get("id")
        .and_then(Value::as_str)
        .and_then(stored)
        .ok_or_else(|| malformed("/data/relationships/credential/data/id"))
}

/// A database failure: `500`.
pub(crate) fn db_error(error: sqlx::Error) -> ApiError {
    ApiError::from(WriteError::Database(error))
}

/// `429 CREDENTIAL_TEST_TOO_SOON` with `Retry-After: seconds`.
pub(crate) fn too_soon(seconds: u32) -> WriteError {
    WriteError::Limited {
        code: TOO_SOON,
        detail: "This credential was tested too recently, or too many tests ran this minute; retry later".to_owned(),
        retry_after_secs: seconds.max(1),
    }
}

/// `422 CREDENTIAL_TYPE_NOT_TESTABLE`.
pub(crate) fn not_testable_detail(key: &str) -> String {
    format!("Credential type '{key}' has no test")
}

/// `503`: the type's owner could not run the test; nothing was recorded.
pub(crate) fn unavailable() -> WriteError {
    WriteError::Unavailable {
        code: "SERVICE_UNAVAILABLE",
        detail: "The credential test cannot run now; retry shortly".to_owned(),
        retry_after_secs: 1,
    }
}

fn milliseconds(started: Option<Instant>) -> u32 {
    started.map_or(0, |started| {
        u32::try_from(started.elapsed().as_millis()).unwrap_or(u32::MAX)
    })
}

/// Runs the call of `prepared` and measures it; the secret is dropped at its end.
pub(crate) async fn call(
    runner: &Runner,
    kind: &CredentialType,
    scope: native::TestScope,
    properties: &Value,
    prepared: Prepared,
) -> Result<(Outcome, u32), native::Unavailable> {
    match prepared {
        Prepared::Done(outcome) => Ok((outcome, 0)),
        Prepared::Call(secret) => {
            let started = Instant::now();
            let outcome = runner.run(kind, scope, properties, &secret).await;
            drop(secret);
            Ok((outcome?, milliseconds(Some(started))))
        }
    }
}

/// The tenant's test: see the module docs.
pub(crate) async fn tenant(
    state: &VaultState,
    ctx: &Context,
    head: &core_settings::api::RequestHead,
    bytes: &Bytes,
) -> Result<Response, ApiError> {
    let records_state = &state.records;
    let gate = records_state.gate();
    let identity = gate.identify(head).await?;
    let Some(user) = gate.subject(&identity) else {
        return Err(ApiError::no_credential());
    };
    let credential = parse(bytes, CREDENTIAL_TESTS, CREDENTIALS, |id| {
        records_state
            .stored_id(CREDENTIALS, id)
            .or_else(|| Uuid::try_parse(id).ok())
    })?;
    let scope = gate.scope(&identity);
    let db = records_state.db();
    let mut tx = db
        .begin_tenant(&scope, kn_db::NodeBinding::root("kn-core:vault/credential_test"))
        .await
        .map_err(|e| ApiError::internal(&e))?;
    gate.lock_caller(&identity, &mut tx).await?;
    let caller = gate.caller(&identity, &mut tx).await?;
    let actor = gate.actor(&caller).ok_or_else(ApiError::unauthorized)?;
    let engine = records_state
        .engine()
        .with_user_authorization(gate.authorization(&identity, &caller));
    let resolved = engine.resolve(&mut tx, CREDENTIALS, Fresh::Registry).await?;
    let collection = resolved.collection.clone();
    let agent = head
        .headers
        .get(header::USER_AGENT)
        .and_then(|value| value.to_str().ok());
    let ip = gate.client_ip(&identity);
    let client = (ip.is_some() || agent.is_some()).then(|| kn_audit::Client::new(ip, agent));
    // C9, C15: the caller must see the credential (else `404`), then may test it only where a
    // `PATCH` of it is admitted (spec p2/24): outside the edit scope `404`, without the type's
    // write permission `403`.
    let read = gate.access(&caller, &mut tx, &collection, Operation::Read).await?;
    let id = records_state.wire_id(CREDENTIALS, credential);
    engine.get(&mut tx, &collection, &id, &read).await?;
    let correlation = Some(ctx.request_id.as_str());
    let stored = core_api::records::admit_update(
        gate,
        &engine,
        &mut tx,
        &caller,
        &collection,
        &id,
        correlation,
        client.as_ref(),
    )
    .await?;
    let key = stored
        .get("credentialType")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    let properties = super::properties(Some(&stored));
    let kind = tenant_type(&engine, &mut tx, &key).await?;
    if !kind.testable() {
        return Err(ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            NOT_TESTABLE,
            not_testable_detail(&key),
        ));
    }
    let tenant = tx.tenant().as_uuid();
    let view = records_state
        .settings()
        .tenant(tx.tenant())
        .await
        .map_err(|e| ApiError::internal(&e))?;
    let min_interval = view.u64_or(MIN_INTERVAL, 10);
    let max = view.u64_or(MAX_PER_MINUTE, 30).max(1);
    let keep = view.u64_or(KEEP, 20).max(1);
    let mut owner = Tx::Tenant(&mut tx);
    if let Err(seconds) = store::start_test(&mut owner, credential, min_interval)
        .await
        .map_err(db_error)?
    {
        return Err(too_soon(seconds).into());
    }
    if let Err(seconds) = store::take_budget(&mut owner, max).await.map_err(db_error)? {
        return Err(too_soon(seconds).into());
    }
    let envelope = store::envelope(&mut owner, credential).await.map_err(db_error)?;
    let prepared = match kind.binding_digest(&properties) {
        Some(binding) => {
            let slot = Slot {
                scope: VaultScope::Tenant(tenant),
                credential,
                credential_type: kind.key(),
                binding,
            };
            prepare(&state.keys, &slot, envelope).await
        }
        None => Prepared::Done(Outcome::of(if envelope.is_some() {
            "SECRET_UNAVAILABLE"
        } else {
            "SECRET_MISSING"
        })),
    };
    tx.commit().await.map_err(|e| ApiError::internal(&e))?;
    let (outcome, duration_ms) = call(
        &state.runner,
        &kind,
        native::TestScope::Tenant(tenant),
        &properties,
        prepared,
    )
    .await
    .map_err(|_| ApiError::from(unavailable()))?;
    // tx2.
    let mut tx = db
        .begin_tenant(&scope, kn_db::NodeBinding::root("kn-core:vault/credential_test"))
        .await
        .map_err(|e| ApiError::internal(&e))?;
    let row = TestRow {
        id: Uuid::now_v7(),
        credential,
        status: outcome.status(),
        code: outcome.code,
        http_status: outcome.http_status,
        duration_ms,
        tested_by: Some(user),
    };
    if !store::record_test(&mut Tx::Tenant(&mut tx), &row, keep)
        .await
        .map_err(db_error)?
    {
        return Err(WriteError::NotFound.into());
    }
    let emitter = engine.pipeline().emitter();
    let queue = emitter
        .audit()
        .ok_or_else(|| ApiError::internal(&"the vault needs the audit queue"))?;
    let event = core_metadata::audit::builder(
        "vault-credential.tested",
        &actor,
        Some(ctx.request_id.as_str()),
        client.as_ref(),
    )
    .target(Some(Target::new(
        "credential",
        credential.to_string(),
        stored.get("name").and_then(Value::as_str).map(str::to_owned),
    )))
    .details(&VaultCredentialTested {
        status: row.status.to_owned(),
        code: row.code.to_owned(),
    })
    .build()
    .map_err(|e| ApiError::from(core_metadata::audit::refused(e)))?;
    let pending = core_metadata::audit::record(queue, &mut Tx::Tenant(&mut tx), event).await?;
    let tests = engine.resolve(&mut tx, CREDENTIAL_TESTS, Fresh::Registry).await?;
    let written = records::find(&mut Tx::Tenant(&mut tx), &tests.collection, row.id, false)
        .await?
        .ok_or_else(|| ApiError::internal(&"a recorded credential test is missing"))?;
    let resource = core_metadata::resource::resource(&tests.collection, &written, &ctx.links)
        .map_err(|e| ApiError::internal(&e))?;
    emitter
        .outbox()
        .commit(tx, vec![pending])
        .await
        .map_err(|e| ApiError::internal(&e))?;
    Ok(created(ctx, json!({ "data": resource })))
}

/// A `201` with `Location` (the resource's `links.self`) and `Cache-Control: no-store`.
pub(crate) fn created(ctx: &Context, body: Value) -> Response {
    let location = body
        .pointer("/data/links/self")
        .and_then(Value::as_str)
        .and_then(|l| HeaderValue::from_str(l).ok());
    let mut response = ctx.document(StatusCode::CREATED, &body);
    if let Some(location) = location {
        response.headers_mut().insert(header::LOCATION, location);
    }
    response
}

/// The tenant catalog's type `key`, read in `tx`.
async fn tenant_type(
    engine: &core_query::Engine,
    tx: &mut kn_db::TenantTx<'_>,
    key: &str,
) -> Result<CredentialType, ApiError> {
    let registry = engine.pipeline().registry();
    let catalog = registry
        .get(super::CREDENTIAL_TYPES)
        .ok_or_else(|| ApiError::internal(&"the credential-types catalog is not registered"))?;
    let rows = records::find_by(&mut Tx::Tenant(tx), catalog, "key", &Value::String(key.to_owned())).await?;
    let collection = registry
        .get(CREDENTIALS)
        .ok_or_else(|| ApiError::internal(&"the credentials collection is not registered"))?;
    let types = core_vault::CredentialTypes::from_records(rows.iter(), super::backtrack(collection))
        .map_err(|problems| ApiError::internal(&problems.join("; ")))?;
    types
        .get(key)
        .cloned()
        .ok_or_else(|| ApiError::internal(&format!("credential type {key} is not in the catalog")))
}
