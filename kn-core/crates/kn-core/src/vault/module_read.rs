//! The `modules.credential` read capability (kn-dev spec p4/04 C24, C25): spec p3/05 C13's shape
//! for a module. Its one consumer is an install's service principal, over
//! `POST /{slug}/api/module-credential-reads` (kn-protocol `openapi/core/module-tasks.yaml`,
//! `schemas/modules/module-credential-read.v1.schema.json`): attributes `key` and an optional
//! `purpose`, nothing else.
//!
//! The checks run in this order, each before anything is opened ([`open`]):
//!
//! 1. the caller is the `SERVICE` principal of an install, on its principal token, else
//!    `403 FORBIDDEN`;
//! 2. the install's `status` is `active`, else `409 MODULE_NOT_ACTIVE`;
//! 3. `key` is in the `credentials` of the install's last apply, the consent record, else
//!    `403 CREDENTIAL_NOT_DECLARED`: the manifest is never read;
//! 4. the tenant's credential named `key` exists, is active, is of the consented type and has a
//!    secret, else `422 CREDENTIAL_UNAVAILABLE`;
//! 5. each host-valued binding property of the credential's type names a consented egress host
//!    ([`core_modules::contributors::credentials::bound_to`], C25), else
//!    `422 CREDENTIAL_BINDING_MISMATCH`;
//! 6. the install's read rate (`modules.credential-reads.max-per-minute`), else
//!    `429 RATE_LIMIT_EXCEEDED` with `Retry-After`.
//!
//! Only a tenant credential is readable: the row is read from `credential` in the caller's own
//! `TenantTx`, and the envelope is opened for a [`VaultScope::Tenant`] slot of that tenant, so a
//! platform credential cannot be reached by any `key`.
//!
//! The answer is `201` with `key`, `credentialType`, `properties` and `secret`,
//! `Cache-Control: no-store` and no `Location`; its id is fresh and stored nowhere. The secret
//! leaves core through the one `expose` of this module, in the route's handler. No handler or
//! layer logs a request or an answer body, and a refusal is counted
//! (`kn_vault_reads_total{capability="modules.credential", outcome}`) and logged with its reason,
//! never a value. A read sets `lastUsedAt` and is audited
//! `vault-credential.read` through spec p3/05 C19's coalescing window, with the principal as the
//! actor, the consumer `module:<moduleId>`, and the install, the module id and `purpose` on the
//! window's first event.

use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use core_authz::caller::Caller;
use core_authz::error::{ApiError, document};
use core_metadata::store::{self as records, Record, Tx};
use core_modules::contributors::credentials::bound_to;
use core_modules::installs::store as installs;
use core_modules::status::Status;
use core_outbox::Emitter;
use core_protection::vault::VaultScope;
use core_vault::types::Scope;
use core_vault::{CredentialType, CredentialTypes, SecretValue, Slot};
use kn_audit::AuditEvent;
use kn_audit::details::{Coalescing, VaultCredentialRead};
use kn_db::TenantTx;
use kn_outbox::PendingReceipt;
use kn_service::assertion::Amr;
use serde_json::{Map, Value, json};
use uuid::Uuid;

use super::capability::{BINDING_MISMATCH, READ_AUDIT_WINDOW, UNAVAILABLE};
use super::store::{self, Read, Window};
use super::{CREDENTIAL_TYPES, CREDENTIALS, VaultState, config_git};

/// The capability's key.
pub const MODULES_CREDENTIAL: &str = "modules.credential";
/// The resource type of a read.
pub const READS: &str = "module-credential-reads";
/// The route.
pub const PATH: &str = "/{slug}/api/module-credential-reads";
/// The platform setting of an install's reads per minute (default 60, 1 to 6000).
pub const MAX_PER_MINUTE: &str = "modules.credential-reads.max-per-minute";

/// The refusals of this capability alone (kn-protocol `errors.yaml`).
pub const NOT_DECLARED: &str = "CREDENTIAL_NOT_DECLARED";
/// See [`NOT_DECLARED`].
pub const NOT_ACTIVE: &str = "MODULE_NOT_ACTIVE";
/// See [`NOT_DECLARED`].
pub const FORBIDDEN: &str = "FORBIDDEN";
/// See [`NOT_DECLARED`].
pub const RATE_LIMITED: &str = "RATE_LIMIT_EXCEEDED";

/// The longest `key` (kn-protocol manifest v2 `$defs/key`).
const KEY_MAX: usize = 100;
/// The longest `purpose`.
const PURPOSE_MAX: usize = 64;

/// A read's request: the closed body.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Request {
    /// The credential's name, a `credentials[].key` of the consent.
    key: String,
    /// Why, for the audit event.
    purpose: Option<String>,
}

fn invalid(detail: &str, pointer: &str) -> ApiError {
    ApiError::at(StatusCode::BAD_REQUEST, "INVALID_PAYLOAD", detail, pointer)
}

/// The first member of `object` that is not one of `allowed`.
fn unknown<'a>(object: &'a Map<String, Value>, allowed: &[&str]) -> Option<&'a str> {
    object
        .keys()
        .map(String::as_str)
        .find(|member| !allowed.contains(member))
}

/// `^[a-z][a-z0-9-]*(?:\.[a-z][a-z0-9-]*)*$`, at most 100: a manifest key.
fn is_key(text: &str) -> bool {
    !text.is_empty()
        && text.len() <= KEY_MAX
        && text.split('.').all(|part| {
            part.starts_with(|c: char| c.is_ascii_lowercase())
                && part
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        })
}

/// `^[A-Za-z0-9_.:-]{1,64}$`.
fn is_purpose(text: &str) -> bool {
    (1..=PURPOSE_MAX).contains(&text.len())
        && text
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b':' | b'-'))
}

/// The request of `bytes`: `{data: {type, attributes: {key, purpose?}}}` and no other member.
/// A detail names a member's place, never its value.
pub(crate) fn parse(bytes: &[u8]) -> Result<Request, ApiError> {
    let body: Value = serde_json::from_slice(bytes).map_err(|_| invalid("The body is not a JSON:API document", ""))?;
    let top = body
        .as_object()
        .ok_or_else(|| invalid("The body is not a JSON:API document", ""))?;
    if let Some(member) = unknown(top, &["data"]) {
        return Err(invalid(
            "A credential read takes data only",
            &format!("/{}", pointer_token(member)),
        ));
    }
    let data = top
        .get("data")
        .and_then(Value::as_object)
        .ok_or_else(|| invalid("A document needs data", "/data"))?;
    if data.get("type").and_then(Value::as_str) != Some(READS) {
        return Err(invalid(&format!("The type must be {READS}"), "/data/type"));
    }
    if let Some(member) = unknown(data, &["type", "attributes"]) {
        return Err(invalid(
            "A credential read takes a type and attributes only",
            &format!("/data/{}", pointer_token(member)),
        ));
    }
    let attributes = data
        .get("attributes")
        .and_then(Value::as_object)
        .ok_or_else(|| invalid("A credential read needs attributes", "/data/attributes"))?;
    if let Some(member) = unknown(attributes, &["key", "purpose"]) {
        return Err(invalid(
            "A credential read takes key and purpose only",
            &format!("/data/attributes/{}", pointer_token(member)),
        ));
    }
    let key = attributes
        .get("key")
        .and_then(Value::as_str)
        .filter(|key| is_key(key))
        .ok_or_else(|| invalid("key is a credential key", "/data/attributes/key"))?;
    let purpose = match attributes.get("purpose") {
        None => None,
        Some(Value::String(purpose)) if is_purpose(purpose) => Some(purpose.clone()),
        Some(_) => {
            return Err(invalid(
                "purpose is 1 to 64 of A-Z a-z 0-9 _ . : -",
                "/data/attributes/purpose",
            ));
        }
    };
    Ok(Request {
        key: key.to_owned(),
        purpose,
    })
}

/// A member name as a JSON pointer token (RFC 6901).
fn pointer_token(member: &str) -> String {
    member.replace('~', "~0").replace('/', "~1")
}

/// A refusal: its status and code, the reason for the log (never a value), and the seconds of a
/// `429`'s `Retry-After`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Refusal {
    /// The answer's status.
    pub status: StatusCode,
    /// The answer's code.
    pub code: &'static str,
    /// Why, for the log.
    pub reason: &'static str,
    /// `Retry-After`, for a spent rate.
    pub retry_after: Option<u32>,
}

const fn refused(status: StatusCode, code: &'static str, reason: &'static str) -> Refusal {
    Refusal {
        status,
        code,
        reason,
        retry_after: None,
    }
}

const fn unavailable(reason: &'static str) -> Refusal {
    refused(StatusCode::UNPROCESSABLE_ENTITY, UNAVAILABLE, reason)
}

/// The answer's detail of `code`: the same words for every request.
fn detail(code: &str) -> &'static str {
    match code {
        FORBIDDEN => "Only a module's service principal reads a module credential",
        NOT_ACTIVE => "The module install is not active",
        NOT_DECLARED => "The module's consent does not list this credential",
        BINDING_MISMATCH => "The credential is bound to another destination",
        RATE_LIMITED => "Too many credential reads by this install; retry later",
        _ => "The credential is not available",
    }
}

impl Refusal {
    fn into_error(self) -> ApiError {
        let error = ApiError::new(self.status, self.code, detail(self.code));
        match self.retry_after {
            Some(seconds) => error.with_retry_after(seconds.max(1)),
            None => error,
        }
    }
}

/// An opened credential: what the answer carries. The secret stays a [`SecretValue`] until
/// the handler exposes it.
struct Opened {
    key: String,
    credential_type: String,
    properties: Value,
    secret: SecretValue,
}

/// The tenant credential row the capability reads.
struct Row {
    id: Uuid,
    name: String,
    credential_type: String,
    active: bool,
    properties: Value,
}

/// The one statement that chooses a credential: a tenant's `credential` row, by name.
const BY_NAME: &str =
    "SELECT id, name, credential_type, active, properties FROM credential WHERE tenant_id = $1 AND name = $2";

async fn by_name(tx: &mut TenantTx<'_>, name: &str) -> Result<Option<Row>, sqlx::Error> {
    let found: Option<(Uuid, String, String, bool, Value)> = sqlx::query_as(BY_NAME)
        .bind(tx.tenant().as_uuid())
        .bind(name)
        .fetch_optional(tx.conn())
        .await?;
    Ok(found.map(|(id, name, credential_type, active, properties)| Row {
        id,
        name,
        credential_type,
        active,
        properties,
    }))
}

/// The tenant catalog's `credential-types` row `key` and its parsed type; `None` when the catalog
/// has no such row or the row is not a type.
async fn tenant_type(
    state: &VaultState,
    tx: &mut TenantTx<'_>,
    key: &str,
) -> Result<Option<(Record, CredentialType)>, ApiError> {
    let registry = state.records.engine().pipeline().registry();
    let catalog = registry
        .get(CREDENTIAL_TYPES)
        .ok_or_else(|| ApiError::internal(&"the credential-types catalog is not registered"))?;
    let collection = registry
        .get(CREDENTIALS)
        .ok_or_else(|| ApiError::internal(&"the credentials collection is not registered"))?;
    let mut rows = records::find_by(&mut Tx::Tenant(tx), catalog, "key", &Value::String(key.to_owned())).await?;
    let Some(row) = rows.pop() else {
        return Ok(None);
    };
    let kind = CredentialTypes::from_records([&row], super::backtrack(collection))
        .ok()
        .and_then(|types| types.get(key).cloned());
    Ok(kind.map(|kind| (row, kind)))
}

/// The checks of C24 and C25 in order, then the open, `lastUsedAt` and the window's audit, all in
/// one `TenantTx` of the caller's tenant. A refusal commits nothing but a spent rate's count.
async fn open(state: &VaultState, caller: &Caller, request: &Request) -> Result<Result<Opened, Refusal>, ApiError> {
    let platform = state.settings.platform();
    let max = platform.u64_or(MAX_PER_MINUTE, 60).clamp(1, 6000);
    let seconds = platform.u64_or(READ_AUDIT_WINDOW, 3600).clamp(60, 86_400);
    let scope = caller.tenant.scope();
    let principal = caller.principal.user_id;

    // (1) The caller is an install's service principal, on its principal token.
    if caller.amr != Some(Amr::Service) {
        return Ok(Err(refused(
            StatusCode::FORBIDDEN,
            FORBIDDEN,
            "the caller is not on a service principal token",
        )));
    }
    if caller.principal.user_type != core_identity_data::users::SERVICE {
        return Ok(Err(refused(
            StatusCode::FORBIDDEN,
            FORBIDDEN,
            "the caller is not a service principal",
        )));
    }
    let mut tx = state
        .db
        .begin_tenant(&scope, kn_db::NodeBinding::root("kn-core:vault/module_read"))
        .await?;
    let Some(install) = installs::by_principal(&mut tx, principal).await? else {
        return Ok(Err(refused(
            StatusCode::FORBIDDEN,
            FORBIDDEN,
            "the caller is no install's principal",
        )));
    };

    // (2) The install is active.
    if install.status != Status::Active.as_str() {
        return Ok(Err(refused(
            StatusCode::CONFLICT,
            NOT_ACTIVE,
            "the install is not active",
        )));
    }

    // (3) The consent record of the install's last apply lists the key. The manifest is not read.
    let not_declared = |reason| refused(StatusCode::FORBIDDEN, NOT_DECLARED, reason);
    let Some(apply) = install.last_apply_id else {
        return Ok(Err(not_declared("the install has no apply")));
    };
    let Some(consent) = installs::consent(&mut tx, install.id, apply).await? else {
        return Ok(Err(not_declared("the install's last apply is not stored")));
    };
    let Some(consented_type) = consent.credential_type(&request.key) else {
        return Ok(Err(not_declared("the consent does not list the key")));
    };

    // (4) The tenant's credential of that name: it exists, is active, is of the consented type
    // (a tenant type the catalog holds) and has a secret.
    let Some(row) = by_name(&mut tx, &request.key).await? else {
        return Ok(Err(unavailable("the credential does not exist")));
    };
    if !row.active {
        return Ok(Err(unavailable("the credential is inactive")));
    }
    if row.credential_type != consented_type {
        return Ok(Err(unavailable("the credential is not of the consented type")));
    }
    let Some((type_row, kind)) = tenant_type(state, &mut tx, &row.credential_type).await? else {
        return Ok(Err(unavailable("the credential's type is not in the catalog")));
    };
    if !kind.allows(Scope::Tenant) {
        return Ok(Err(unavailable("the credential's type is not a tenant type")));
    }
    let Some(envelope) = store::tenant_envelope(&mut tx, row.id).await? else {
        return Ok(Err(unavailable("the credential has no secret")));
    };

    // (5) The destination check: the secret is bound to a consented egress host.
    if let Err(not_bound) = bound_to(&type_row, &row.properties, &consent.egress) {
        return Ok(Err(refused(
            StatusCode::UNPROCESSABLE_ENTITY,
            BINDING_MISMATCH,
            not_bound.0,
        )));
    }

    // (6) The install's read rate. A spent rate keeps its count.
    if let Err(left) = installs::take_budget(&mut tx, install.id, installs::Budget::CredentialRead, max).await? {
        tx.commit().await?;
        return Ok(Err(Refusal {
            retry_after: Some(left),
            ..refused(
                StatusCode::TOO_MANY_REQUESTS,
                RATE_LIMITED,
                "the install's read rate is spent",
            )
        }));
    }

    // Every check passed: open the envelope for this tenant's slot, as the write sealed it.
    let Some(digest) = kind.binding_digest(&row.properties) else {
        return Ok(Err(unavailable("the credential's binding does not normalize")));
    };
    let slot = Slot {
        scope: VaultScope::Tenant(scope.id().as_uuid()),
        credential: row.id,
        credential_type: &row.credential_type,
        binding: digest,
    };
    let Ok(secret) = core_vault::open(&state.keys, &slot, &envelope).await else {
        return Ok(Err(unavailable("the credential's envelope does not open")));
    };
    store::mark_used(&mut Tx::Tenant(&mut tx), row.id).await?;
    let consumer = format!("module:{}", install.module_id);
    let reader = format!("user:{principal}");
    let (closed, read) = store::tenant_read_window(
        &mut tx,
        row.id,
        &row.name,
        MODULES_CREDENTIAL,
        &consumer,
        &reader,
        seconds,
    )
    .await?;
    let internal = |error: kn_service::BoxError| ApiError::internal(&error);
    let mut pending = Vec::new();
    if let Some(closed) = closed {
        pending.push(
            config_git::close(&state.emitter, &mut tx, &closed, &reader)
                .await
                .map_err(internal)?,
        );
    }
    if let Read::Opened(window) = read {
        let first = First {
            window: &window,
            principal,
            install: install.id,
            module_id: &install.module_id,
            purpose: request.purpose.as_deref(),
        };
        pending.push(open_event(&state.emitter, &mut tx, &first).await.map_err(internal)?);
    }
    state
        .emitter
        .outbox()
        .commit(tx, pending)
        .await
        .map_err(|error| ApiError::internal(&error))?;
    Ok(Ok(Opened {
        key: row.name,
        credential_type: row.credential_type,
        properties: row.properties,
        secret,
    }))
}

/// What the first event of a module's window says.
struct First<'a> {
    window: &'a Window,
    principal: Uuid,
    install: Uuid,
    module_id: &'a str,
    purpose: Option<&'a str>,
}

/// The first event of a module's window, with the id the window recorded: the principal as the
/// actor, the install, the module id and the read's `purpose`.
async fn open_event(
    emitter: &Emitter,
    tx: &mut TenantTx<'_>,
    first: &First<'_>,
) -> Result<PendingReceipt, kn_service::BoxError> {
    let window = first.window;
    let details = VaultCredentialRead {
        capability: window.capability.clone(),
        consumer: window.consumer.clone(),
        tenant_module: Some(first.install),
        module_id: Some(first.module_id.to_owned()),
        purpose: first.purpose.map(str::to_owned),
        coalescing: Coalescing::first(window.id, window.ends_at.clone(), false),
        repeats: None,
    };
    let event = AuditEvent::builder("vault-credential.read")
        .id(window.first_event)
        .actor(kn_audit::Actor::user(first.principal))
        .target(config_git::target(window))
        .details(&details);
    config_git::enqueue(emitter, tx, event).await
}

fn no_store(response: &mut Response) {
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
}

/// `POST /{slug}/api/module-credential-reads`: see the module docs. Every answer, a refusal
/// included, is `Cache-Control: no-store`.
pub async fn read(
    State(state): State<VaultState>,
    head: core_settings::api::RequestHead,
    Path(_slug): Path<String>,
    bytes: Bytes,
) -> Response {
    let mut response = match answer(&state, &head, &bytes).await {
        Ok(response) => response,
        Err(error) => error.into_response(),
    };
    no_store(&mut response);
    response
}

async fn answer(
    state: &VaultState,
    head: &core_settings::api::RequestHead,
    bytes: &[u8],
) -> Result<Response, ApiError> {
    let caller = core_authz::package_apply::signed_in(&state.authz, head).await?;
    let request = parse(bytes)?;
    match open(state, &caller, &request).await {
        Ok(Ok(opened)) => {
            state.metrics.count(MODULES_CREDENTIAL, "OK");
            // The one place the secret leaves core (rule 5).
            let body = json!({ "data": {
                "type": READS,
                "id": Uuid::now_v7(),
                "attributes": {
                    "key": opened.key,
                    "credentialType": opened.credential_type,
                    "properties": opened.properties,
                    "secret": opened.secret.expose(),
                },
            }});
            drop(opened.secret);
            Ok(document(StatusCode::CREATED, body))
        }
        Ok(Err(refusal)) => {
            state.metrics.count(MODULES_CREDENTIAL, refusal.code);
            tracing::info!(
                capability = MODULES_CREDENTIAL,
                code = refusal.code,
                reason = refusal.reason,
                "a capability read was refused"
            );
            Err(refusal.into_error())
        }
        Err(error) => {
            state.metrics.count(MODULES_CREDENTIAL, "ERROR");
            tracing::warn!(
                capability = MODULES_CREDENTIAL,
                code = error.code(),
                "a capability read failed"
            );
            Err(error)
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    fn body(value: &Value) -> Vec<u8> {
        serde_json::to_vec(value).unwrap()
    }

    #[test]
    fn a_read_names_a_key_and_an_optional_purpose() {
        let good = json!({"data": {"type": READS, "attributes": {"key": "stripe", "purpose": "checkout:v1"}}});
        assert_eq!(
            parse(&body(&good)).unwrap(),
            Request {
                key: "stripe".into(),
                purpose: Some("checkout:v1".into())
            }
        );
        let plain = json!({"data": {"type": READS, "attributes": {"key": "billing.stripe-live"}}});
        assert_eq!(parse(&body(&plain)).unwrap().purpose, None);
    }

    #[test]
    fn any_other_member_is_refused_at_its_pointer() {
        let attributes = |attributes: Value| json!({"data": {"type": READS, "attributes": attributes}});
        for (bad, at) in [
            (json!([]), "\"\""),
            (json!({}), "/data"),
            (
                json!({"data": {"type": READS, "attributes": {"key": "a"}}, "meta": {}}),
                "/meta",
            ),
            (
                json!({"data": {"type": "nope", "attributes": {"key": "a"}}}),
                "/data/type",
            ),
            (json!({"data": {"type": READS}}), "/data/attributes"),
            (
                json!({"data": {"type": READS, "id": "x", "attributes": {"key": "a"}}}),
                "/data/id",
            ),
            (
                json!({"data": {"type": READS, "attributes": {"key": "a"}, "relationships": {}}}),
                "/data/relationships",
            ),
            (attributes(json!({})), "/data/attributes/key"),
            (attributes(json!({"key": 7})), "/data/attributes/key"),
            (attributes(json!({"key": "Upper"})), "/data/attributes/key"),
            (attributes(json!({"key": "a..b"})), "/data/attributes/key"),
            (attributes(json!({"key": "a".repeat(101)})), "/data/attributes/key"),
            (
                attributes(json!({"key": "a", "purpose": ""})),
                "/data/attributes/purpose",
            ),
            (
                attributes(json!({"key": "a", "purpose": "has space"})),
                "/data/attributes/purpose",
            ),
            (
                attributes(json!({"key": "a", "purpose": "p".repeat(65)})),
                "/data/attributes/purpose",
            ),
            (
                attributes(json!({"key": "a", "purpose": null})),
                "/data/attributes/purpose",
            ),
            (
                attributes(json!({"key": "a", "scope": "platform"})),
                "/data/attributes/scope",
            ),
            (attributes(json!({"key": "a", "a/b": 1})), "/data/attributes/a~1b"),
        ] {
            let error = parse(&body(&bad)).unwrap_err();
            assert_eq!(error.status(), StatusCode::BAD_REQUEST, "{bad}");
            assert!(format!("{error:?}").contains(at), "{bad}: {error:?}");
        }
        assert!(parse(b"{").is_err());
    }

    #[test]
    fn a_refusal_answers_its_code_and_a_static_detail() {
        let spent = Refusal {
            retry_after: Some(0),
            ..refused(StatusCode::TOO_MANY_REQUESTS, RATE_LIMITED, "spent")
        };
        let error = spent.into_error();
        assert_eq!(
            (error.status(), error.code(), error.retry_after_secs()),
            (StatusCode::TOO_MANY_REQUESTS, RATE_LIMITED, Some(1))
        );
        let error = unavailable("no secret").into_error();
        assert_eq!(
            (error.status(), error.code()),
            (StatusCode::UNPROCESSABLE_ENTITY, UNAVAILABLE)
        );
        assert!(!format!("{error:?}").contains("no secret"));
    }
}
