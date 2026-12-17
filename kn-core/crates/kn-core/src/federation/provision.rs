//! `POST /internal/tenants/{tenantId}/federated-users` (kn-dev spec p5/07 → The route):
//! just-in-time provisioning of a federated sign-in's user. **Security path** (CODEOWNERS; kn-dev
//! CLAUDE.md rule 10). Contract: kn-protocol `openapi/internal/federated-users.yaml` and
//! `schemas/internal/federated-user.v1.schema.json`.
//!
//! kn-identity calls it from the federation callback with the verified identity (the issuer, the
//! SHA-256 of `sub`, the verified email) and the claim values the provider's `provisioning` names.
//! Core evaluates the rules from its own provider row, never from the body, so kn-identity cannot
//! choose a profile. In one `TenantTx` of the URL's tenant, in order: the tenant is `ACTIVE`; the
//! provider is ready, has the body's issuer byte for byte and an enabled `oidc` method names it;
//! its `provisioning` allows the mode; then the create (domains, conditions, the receipt under a
//! transaction lock, the email, the user and its receipt) or the reapply (the user, conditions,
//! the profile, one update or nothing). Every write runs the `users` pipeline as
//! [`PlatformWriter::FEDERATION`] and is audited in the write's transaction, actor `system`. No
//! entry holds a claim value, the email, the subject's hash or a name; nothing of the body is
//! logged.
//!
//! Kn-dev spec p9/09 R15–R17: a provider whose `orgNodeId` names a node provisions only for the
//! `ACTIVE` email domains at that node or below (`409 PROVISIONING_DOMAIN_NOT_VERIFIED`; its
//! `emailDomains` is never read). A create places the user at the email domain's node: no root
//! assignment and one `ACTIVE` `org-assignments` row with the mapped profile. A reapply writes
//! only the profile of the user's assignment at that node, and the mapped attributes only when
//! every live assignment of the user lies in the provider's subtree. Either judges the profile
//! against `provisioning.ceiling` by spec p9/07 R6 (`409 PROVISIONING_CEILING`, `meta.reason`), in
//! the write's transaction, so nothing is written on a refusal. The answer and the audit name
//! `orgNode` and `assignment`.

use std::collections::BTreeMap;

use axum::extract::{Path, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use bytes::Bytes;
use core_authz::error::ApiError;
use core_identity_data::signin;
use core_metadata::store::{self, Record, Tx};
use core_metadata::{Actor, Pipeline, PlatformWriter, Request, WriteError, audit, auth_methods};
use core_tenancy::registry::TenantRegistry;
use kn_config::Secret;
use kn_db::{Db, TenantId, TenantTx};
use kn_outbox::PendingReceipt;
use kn_service::is_internal_caller;
use opentelemetry::KeyValue;
use opentelemetry::metrics::Counter;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use uuid::Uuid;

/// The route.
pub const PATH: &str = "/internal/tenants/{tenantId}/federated-users";

/// The body cap's setting (`federation` namespace, platform).
pub const MAX_REQUEST_BYTES: &str = "federation.provisioning.max-request-bytes";
const DEFAULT_MAX_REQUEST_BYTES: u64 = 65_536;

/// `404`: the provider is missing, not ready, has another issuer or no enabled method.
pub const PROVIDER_NOT_FOUND: &str = "PROVIDER_NOT_FOUND";
/// `409`: the provider's provisioning does not allow the mode.
pub const PROVISIONING_OFF: &str = "PROVISIONING_OFF";
/// `409`: the email's domain is not one of `emailDomains`.
pub const PROVISIONING_DOMAIN: &str = "PROVISIONING_DOMAIN";
/// `409`: a `require` condition does not hold (`meta.claim`).
pub const PROVISIONING_CONDITION: &str = "PROVISIONING_CONDITION";
/// `409`: a user of the tenant has the email, in any status.
pub const PROVISIONING_EMAIL_TAKEN: &str = "PROVISIONING_EMAIL_TAKEN";
/// `409`: a reapply's rules give no profile.
pub const PROVISIONING_UNMAPPED: &str = "PROVISIONING_UNMAPPED";
/// `409`: a reapply's user is missing, not `ACTIVE`, a `SERVICE` user or a grant holder.
pub const PROVISIONING_USER: &str = "PROVISIONING_USER";
/// `409`: a `users` field rule refused the write (`meta.pointer`).
pub const PROVISIONING_INVALID: &str = "PROVISIONING_INVALID";
/// `400`: the body breaks the request schema.
pub const INVALID_PAYLOAD: &str = "INVALID_PAYLOAD";

/// Kn-dev spec p9/09 R16: a node-bound create whose email domain is not `ACTIVE` in the
/// provider's subtree.
pub const PROVISIONING_DOMAIN_NOT_VERIFIED: &str = "PROVISIONING_DOMAIN_NOT_VERIFIED";
/// Kn-dev spec p10/14 R6: a placed tenant-wide provider's create or reapply resolves no node.
pub const PROVISIONING_NODE_UNRESOLVED: &str = "PROVISIONING_NODE_UNRESOLVED";
/// Kn-dev spec p9/09 R16, R17: the mapped profile is above the provider's ceiling.
pub const PROVISIONING_CEILING: &str = "PROVISIONING_CEILING";
/// The audit event of a create.
pub const PROVISIONED_EVENT: &str = "federated-user.provisioned";
/// Kn-dev spec p10/14 R4: the audit event of an activation.
pub const ACTIVATED_EVENT: &str = "federated-user.activated";
/// The audit event of a reapply that wrote.
pub const REMAPPED_EVENT: &str = "federated-user.remapped";

/// The most claim pointers a body carries.
pub const MAX_CLAIMS: usize = 71;

const FEDERATION: Actor = Actor::Platform(PlatformWriter::FEDERATION);

/// The users fields an attribute rule maps, in the order an entry lists them.
pub const ATTRIBUTES: [&str; 4] = ["firstName", "lastName", "locale", "timezone"];

/// The route's state.
#[derive(Clone)]
pub struct Provisioning {
    db: Db,
    pipeline: Pipeline,
    tenants: TenantRegistry,
    settings: kn_settings::Settings,
    token: Secret<String>,
    metrics: Metrics,
}

impl std::fmt::Debug for Provisioning {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Provisioning").finish_non_exhaustive()
    }
}

impl Provisioning {
    /// The route on `db` and `pipeline` (the tenant write pipeline, with the audit queue).
    pub fn new(
        db: Db,
        pipeline: Pipeline,
        tenants: TenantRegistry,
        settings: kn_settings::Settings,
        token: Secret<String>,
    ) -> Self {
        Self {
            db,
            pipeline,
            tenants,
            settings,
            token,
            metrics: Metrics::global(),
        }
    }
}

impl Provisioning {
    /// The internal token, for [`super::impersonation`]'s route.
    pub(crate) fn token(&self) -> &Secret<String> {
        &self.token
    }

    /// The tenants.
    pub(crate) fn tenants(&self) -> &TenantRegistry {
        &self.tenants
    }

    /// The settings.
    pub(crate) fn settings(&self) -> &kn_settings::Settings {
        &self.settings
    }

    /// The database.
    pub(crate) fn db(&self) -> &Db {
        &self.db
    }
}

/// `kn.core.federated_users{mode,outcome}`: an outcome or a refusal code; no tenant label.
#[derive(Clone, Debug)]
pub struct Metrics(Counter<u64>);

impl Metrics {
    /// The process's counter.
    pub fn global() -> Self {
        Self(
            opentelemetry::global::meter("kn-core")
                .u64_counter("kn.core.federated_users")
                .with_description("Federated users created or reapplied, by mode and outcome (kn-dev spec p5/07).")
                .build(),
        )
    }

    fn count(&self, mode: Mode, outcome: &str) {
        self.0.add(
            1,
            &[
                KeyValue::new("mode", mode.as_str()),
                KeyValue::new("outcome", outcome.to_owned()),
            ],
        );
    }
}

/// `create` or `reapply`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    /// A first sign-in that matched no user.
    Create,
    /// A linked user's sign-in.
    Reapply,
    /// Kn-dev spec p10/14 R3: an invited (`PENDING_ACTIVATION`) user's first sign-in through a
    /// provider with `activatePending`.
    Activate,
}

impl Mode {
    fn as_str(self) -> &'static str {
        match self {
            Mode::Create => "create",
            Mode::Reapply => "reapply",
            Mode::Activate => "activate",
        }
    }
}

/// The body (`federated-user.v1#/$defs/request`).
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Body {
    mode: Mode,
    provider: String,
    issuer: String,
    subject_sha256: String,
    #[serde(default)]
    email: Option<String>,
    #[serde(default)]
    user_id: Option<Uuid>,
    /// Mode create only: the ID token's `email_verified` (kn-dev spec p5/03 C9). Only `true`
    /// creates the user verified; absent is `false`.
    #[serde(default)]
    email_verified: Option<bool>,
    claims: Map<String, Value>,
}

/// What core did.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Outcome {
    /// A user and its receipt were created.
    Created,
    /// The receipt names a user; nothing was written.
    Existing,
    /// A reapply wrote.
    Updated,
    /// A reapply found nothing to change.
    Unchanged,
}

impl Outcome {
    fn as_str(self) -> &'static str {
        match self {
            Outcome::Created => "created",
            Outcome::Existing => "existing",
            Outcome::Updated => "updated",
            Outcome::Unchanged => "unchanged",
        }
    }
}

/// Whether `pointer` is an RFC 6901 pointer of 2–255 characters.
fn is_pointer(pointer: &str) -> bool {
    if !(2..=255).contains(&pointer.chars().count()) || !pointer.starts_with('/') {
        return false;
    }
    let mut chars = pointer.chars();
    while let Some(c) = chars.next() {
        if c == '~' && !matches!(chars.next(), Some('0' | '1')) {
            return false;
        }
    }
    true
}

fn is_claim_text(value: &Value) -> bool {
    value.as_str().is_some_and(|s| (1..=1024).contains(&s.chars().count()))
}

/// The body, checked against the request schema: `400 INVALID_PAYLOAD` otherwise.
pub fn parse(bytes: &[u8]) -> Result<Body, ApiError> {
    let invalid = |detail: &str, pointer: &str| ApiError::at(StatusCode::BAD_REQUEST, INVALID_PAYLOAD, detail, pointer);
    let mut body: Body =
        serde_json::from_slice(bytes).map_err(|_| invalid("The body is not a federated-user request", ""))?;
    let name_ok = body.provider.len() <= 63
        && body.provider.starts_with(|c: char| c.is_ascii_lowercase())
        && body
            .provider
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-');
    if !name_ok {
        return Err(invalid("The provider is not a provider name", "/provider"));
    }
    if !(1..=500).contains(&body.issuer.chars().count()) {
        return Err(invalid("The issuer is 1 to 500 characters", "/issuer"));
    }
    let hex = body.subject_sha256.len() == 64
        && body
            .subject_sha256
            .chars()
            .all(|c| c.is_ascii_digit() || ('a'..='f').contains(&c));
    if !hex {
        return Err(invalid(
            "The subject hash is 64 lower-case hex digits",
            "/subjectSha256",
        ));
    }
    if let Some(email) = &body.email
        && !(3..=320).contains(&email.chars().count())
    {
        return Err(invalid("The email is 3 to 320 characters", "/email"));
    }
    if body.claims.len() > MAX_CLAIMS {
        return Err(invalid("At most 71 claims", "/claims"));
    }
    if !body.claims.keys().all(|pointer| is_pointer(pointer)) {
        return Err(invalid("A claim is named by its JSON pointer", "/claims"));
    }
    // A value outside the claim forms (a string of 1–1024 characters, or 1–500 of them) is absent:
    // it holds no condition and maps no attribute.
    body.claims.retain(|_, value| match value {
        Value::String(_) => is_claim_text(value),
        Value::Array(items) => (1..=500).contains(&items.len()) && items.iter().all(is_claim_text),
        _ => false,
    });
    match body.mode {
        Mode::Create if body.email.is_none() || body.user_id.is_some() => {
            Err(invalid("A create carries the email and no user", "/email"))
        }
        Mode::Reapply if body.user_id.is_none() || body.email.is_some() => {
            Err(invalid("A reapply carries the user and no email", "/userId"))
        }
        Mode::Activate if body.user_id.is_none() || body.email.is_some() => {
            Err(invalid("An activation carries the user and no email", "/userId"))
        }
        Mode::Reapply if body.email_verified.is_some() => {
            Err(invalid("A reapply carries no email verification", "/emailVerified"))
        }
        _ => Ok(body),
    }
}

/// One `{claim, oneOf}` condition.
#[derive(Clone, Debug, Deserialize)]
pub struct Condition {
    claim: String,
    #[serde(rename = "oneOf")]
    one_of: Vec<String>,
}

/// One profile rule.
#[derive(Clone, Debug, Deserialize)]
pub struct Rule {
    claim: String,
    #[serde(rename = "oneOf")]
    one_of: Vec<String>,
    profile: String,
}

/// The `profile` member.
#[derive(Clone, Debug, Deserialize)]
pub struct ProfileRules {
    #[serde(default)]
    rules: Vec<Rule>,
    default: Option<String>,
}

fn default_status() -> String {
    "ACTIVE".to_owned()
}

fn default_attributes() -> BTreeMap<String, String> {
    BTreeMap::from([
        ("firstName".to_owned(), "/given_name".to_owned()),
        ("lastName".to_owned(), "/family_name".to_owned()),
    ])
}

/// A provider's `provisioning` (`oidc-provider-provisioning.v1`), as core evaluates it.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Rules {
    create: bool,
    #[serde(default = "default_status")]
    status: String,
    #[serde(default)]
    email_domains: Vec<String>,
    #[serde(default)]
    require: Vec<Condition>,
    profile: ProfileRules,
    #[serde(default = "default_attributes")]
    attributes: BTreeMap<String, String>,
    reapply: bool,
    /// Kn-dev spec p9/09 R14: a node-bound provider's granting profile, by name.
    #[serde(default)]
    ceiling: Option<String>,
    /// Kn-dev spec p10/14 R5: where a tenant-wide provider places its users.
    #[serde(default)]
    placement: Option<Placement>,
}

/// `provisioning.placement` (kn-dev spec p10/14 R5).
#[derive(Clone, Debug, Deserialize)]
pub struct Placement {
    by: String,
    #[serde(default)]
    claim: Option<String>,
}

/// Whether the claim at `pointer` holds: its string value is one of `one_of`, or its list holds
/// one of them. An absent claim fails.
fn holds(claims: &Map<String, Value>, pointer: &str, one_of: &[String]) -> bool {
    match claims.get(pointer) {
        Some(Value::String(value)) => one_of.iter().any(|v| v == value),
        Some(Value::Array(values)) => values
            .iter()
            .filter_map(Value::as_str)
            .any(|value| one_of.iter().any(|v| v == value)),
        _ => false,
    }
}

impl Rules {
    /// The first `require` condition that fails, by its pointer.
    pub fn failed_condition(&self, claims: &Map<String, Value>) -> Option<&str> {
        self.require
            .iter()
            .find(|condition| !holds(claims, &condition.claim, &condition.one_of))
            .map(|condition| condition.claim.as_str())
    }

    /// The profile name the rules give: the first rule that holds, else the default.
    pub fn profile(&self, claims: &Map<String, Value>) -> Option<&str> {
        self.profile
            .rules
            .iter()
            .find(|rule| holds(claims, &rule.claim, &rule.one_of))
            .map(|rule| rule.profile.as_str())
            .or(self.profile.default.as_deref())
    }

    /// Whether `email` (ASCII lower-cased) has a domain in `emailDomains`, matched exactly.
    pub fn domain_allowed(&self, email: &str) -> bool {
        email
            .rsplit_once('@')
            .is_some_and(|(_, domain)| self.email_domains.iter().any(|d| *d == domain.to_ascii_lowercase()))
    }

    /// The mapped attributes: each users field with a valid claim value, and the fields whose
    /// claim value broke the field's rules (`skipped`). An absent claim is neither.
    pub fn attributes(&self, claims: &Map<String, Value>) -> (Map<String, Value>, Vec<&'static str>) {
        let mut values = Map::new();
        let mut skipped = Vec::new();
        for field in ATTRIBUTES {
            let Some(pointer) = self.attributes.get(field) else {
                continue;
            };
            let Some(value) = claims.get(pointer) else {
                continue;
            };
            match value.as_str().map(str::trim).filter(|v| attribute_ok(field, v)) {
                Some(text) => {
                    values.insert(field.to_owned(), Value::String(text.to_owned()));
                }
                None => skipped.push(field),
            }
        }
        (values, skipped)
    }
}

/// Whether `value` passes the `users` field `field`'s own rules (core-model `kernel::users`): the
/// names 1–100 characters, a locale tag of at most 10 (`en`, `en-US`, `en_US`), an IANA zone of at
/// most 50; no control character.
pub fn attribute_ok(field: &str, value: &str) -> bool {
    if value.is_empty() || value.chars().any(char::is_control) {
        return false;
    }
    let length = value.chars().count();
    match field {
        "firstName" | "lastName" => length <= 100,
        "locale" => {
            let mut parts = value.split(['-', '_']);
            let language = parts.next().unwrap_or_default();
            length <= 10
                && (2..=3).contains(&language.len())
                && language.chars().all(|c| c.is_ascii_alphabetic())
                && parts.all(|p| (1..=8).contains(&p.len()) && p.chars().all(|c| c.is_ascii_alphanumeric()))
        }
        "timezone" => length <= 50 && jiff::tz::TimeZone::get(value).is_ok(),
        _ => false,
    }
}

/// The JSON answer, `no-store`.
pub(super) fn plain(body: Value) -> Response {
    let mut response = (StatusCode::OK, axum::Json(body)).into_response();
    let headers = response.headers_mut();
    headers.insert(header::CONTENT_TYPE, HeaderValue::from_static("application/json"));
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

fn conflict(code: &str, detail: &str) -> ApiError {
    ApiError::new(StatusCode::CONFLICT, code, detail)
}

/// `POST /internal/tenants/{tenantId}/federated-users`.
pub(crate) async fn route(
    State(state): State<super::Federation>,
    Path(tenant): Path<String>,
    headers: HeaderMap,
    bytes: Bytes,
) -> Response {
    let Some(state) = state.provisioning() else {
        return ApiError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "SERVICE_UNAVAILABLE",
            "Provisioning is not wired",
        )
        .into_response();
    };
    if !is_internal_caller(&headers, &state.token) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let cap = state
        .settings
        .platform()
        .u64_or(MAX_REQUEST_BYTES, DEFAULT_MAX_REQUEST_BYTES)
        .clamp(4096, 262_144);
    if u64::try_from(bytes.len()).unwrap_or(u64::MAX) > cap {
        return ApiError::new(
            StatusCode::PAYLOAD_TOO_LARGE,
            "PAYLOAD_TOO_LARGE",
            "The body is over federation.provisioning.max-request-bytes",
        )
        .into_response();
    }
    let body = match parse(&bytes) {
        Ok(body) => body,
        Err(error) => return error.into_response(),
    };
    let mode = body.mode;
    match provision(state, &tenant, &body).await {
        Ok((outcome, user, placed)) => {
            state.metrics.count(mode, outcome.as_str());
            let mut answer = json!({ "outcome": outcome.as_str(), "user": user });
            if let (Some(placed), Some(object)) = (placed, answer.as_object_mut()) {
                object.insert("orgNode".to_owned(), json!(placed.org_node));
                object.insert("assignment".to_owned(), json!(placed.assignment));
            }
            plain(answer)
        }
        Err(error) => {
            state.metrics.count(mode, error.code());
            error.into_response()
        }
    }
}

/// The provider row, as the route reads it.
struct Provider {
    name: String,
    provisioning: Option<Value>,
    /// Kn-dev spec p9/09 R12: the node the provider is bound to; `None` tenant-wide.
    org_node: Option<Uuid>,
    /// Kn-dev spec p10/14 R1: whether the provider activates invited users.
    activate_pending: bool,
}

/// Kn-dev spec p9/09 R16, R17: where a node-bound provider's create or reapply acted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Placed {
    /// The node of the email domain the user's email matched.
    pub org_node: Uuid,
    /// The user's assignment there, if any.
    pub assignment: Option<Uuid>,
}

/// Step 2: the provider named `name`, ready, with `issuer` byte for byte, and named by an
/// enabled `oidc` method.
async fn provider(tx: &mut TenantTx<'_>, name: &str, issuer: &str) -> Result<Provider, ApiError> {
    let tenant = tx.tenant();
    let found: Option<(String, Option<Value>, Option<Uuid>, bool)> = sqlx::query_as(
        "SELECT p.name, p.provisioning, p.org_node_id, p.activate_pending FROM oidc_provider p \
         WHERE p.tenant_id = $1 AND p.name = $2 AND p.issuer = $3 AND p.discovered_at IS NOT NULL \
         AND EXISTS (SELECT 1 FROM auth_method m WHERE m.tenant_id = p.tenant_id AND m.kind = 'oidc' \
         AND m.provider = p.name AND m.enabled)",
    )
    .bind(tenant.as_uuid())
    .bind(name)
    .bind(issuer)
    .fetch_optional(tx.conn())
    .await?;
    found
        .map(|(name, provisioning, org_node, activate_pending)| Provider {
            name,
            provisioning,
            org_node,
            activate_pending,
        })
        .ok_or_else(|| {
            ApiError::new(
                StatusCode::NOT_FOUND,
                PROVIDER_NOT_FOUND,
                "No ready provider has this issuer",
            )
        })
}

/// The `ACTIVE` tenant `raw` names (`404 TENANT_NOT_FOUND` otherwise).
pub(super) fn active(tenants: &TenantRegistry, raw: &str) -> Result<kn_db::TenantScope, ApiError> {
    TenantId::parse(raw)
        .ok()
        .and_then(|id| tenants.get(id))
        .filter(|tenant| tenant.is_routable())
        .map(|tenant| tenant.scope())
        .ok_or_else(|| {
            ApiError::new(
                StatusCode::NOT_FOUND,
                crate::internal::TENANT_NOT_FOUND,
                "The tenant is not active",
            )
        })
}

async fn provision(
    state: &Provisioning,
    tenant: &str,
    body: &Body,
) -> Result<(Outcome, Value, Option<Placed>), ApiError> {
    let scope = active(&state.tenants, tenant)?;
    let mut tx = state
        .db
        .begin_tenant(&scope, kn_db::NodeBinding::root("kn-core:federation/provision"))
        .await
        .map_err(|e| ApiError::busy(&e))?;
    let (outcome, answer, pending, placed) = run(&state.pipeline, &state.db, &mut tx, body).await?;
    if pending.is_empty() {
        tx.rollback().await.map_err(|e| ApiError::internal(&e))?;
    } else {
        state
            .pipeline
            .emitter()
            .outbox()
            .commit(tx, pending)
            .await
            .map_err(|e| ApiError::busy(&e))?;
    }
    Ok((outcome, answer, placed))
}

/// What [`run`] did: the outcome, the answered user, the events to commit (none: nothing was
/// written) and, for a node-bound provider, where it acted.
pub(crate) type Ran = (Outcome, Value, Vec<PendingReceipt>, Option<Placed>);

/// What a node-bound create or reapply did: the outcome, the user, the events and the placement.
type Acted = (Outcome, Uuid, Vec<PendingReceipt>, Option<Placed>);

/// Steps 2 to 6 in `tx`, the tenant's transaction. `db` reads step 5's platform-admin grant.
pub(crate) async fn run(pipeline: &Pipeline, db: &Db, tx: &mut TenantTx<'_>, body: &Body) -> Result<Ran, ApiError> {
    let found = provider(tx, &body.provider, &body.issuer).await?;
    let rules: Option<Rules> = found
        .provisioning
        .as_ref()
        .filter(|v| !v.is_null())
        .and_then(|v| serde_json::from_value(v.clone()).ok());
    // Kn-dev spec p10/14 R3: an activation reads the provider's `activatePending`, not `create`.
    if body.mode == Mode::Activate {
        let (outcome, user, pending) = activate(pipeline, db, tx, &found, rules.as_ref(), body).await?;
        let answer = answer(tx, user).await?;
        return Ok((outcome, answer, pending, None));
    }
    let allowed = rules.filter(|rules| match body.mode {
        Mode::Create => rules.create,
        Mode::Reapply => rules.reapply,
        Mode::Activate => false,
    });
    let Some(rules) = allowed else {
        return Err(conflict(PROVISIONING_OFF, "The provider does not provision this way"));
    };
    let place = node::Place::of(&found, &rules);
    let (outcome, user, pending, placed) = match (body.mode, place) {
        (Mode::Create, None) => {
            let (outcome, user, pending) = create(pipeline, tx, &found, &rules, body).await?;
            (outcome, user, pending, None)
        }
        (Mode::Reapply, None) => {
            let (outcome, user, pending) = reapply(pipeline, db, tx, &found, &rules, body).await?;
            (outcome, user, pending, None)
        }
        (Mode::Create, Some(place)) => node_create(pipeline, tx, &found, &place, &rules, body).await?,
        (Mode::Reapply, Some(place)) => node_reapply(pipeline, db, tx, &found, &place, &rules, body).await?,
        // Handled above: an activation never reaches the create and reapply paths.
        (Mode::Activate, _) => return Err(ApiError::internal(&"an activation reached the provisioning paths")),
    };
    let answer = answer(tx, user).await?;
    Ok((outcome, answer, pending, placed))
}

/// The answered user: the user-lookup.v1 object and its status.
async fn answer(tx: &mut TenantTx<'_>, user: Uuid) -> Result<Value, ApiError> {
    let Some((found, status)) = signin::by_id(tx, user).await? else {
        return Err(ApiError::internal(&"the provisioned user is gone"));
    };
    let mut doc = found.doc();
    if let Some(object) = doc.as_object_mut() {
        object.insert("status".to_owned(), Value::String(status));
    }
    Ok(doc)
}

fn subject_bytes(hex: &str) -> Vec<u8> {
    (0..hex.len())
        .step_by(2)
        .filter_map(|i| u8::from_str_radix(hex.get(i..i + 2).unwrap_or("zz"), 16).ok())
        .collect()
}

/// The profile named `name`: its id.
async fn profile_id(tx: &mut TenantTx<'_>, name: &str) -> Result<Option<Uuid>, ApiError> {
    let tenant = tx.tenant();
    Ok(
        sqlx::query_scalar("SELECT id FROM profile WHERE tenant_id = $1 AND name = $2")
            .bind(tenant.as_uuid())
            .bind(name)
            .fetch_optional(tx.conn())
            .await?,
    )
}

fn condition_refused(claim: &str) -> ApiError {
    conflict(PROVISIONING_CONDITION, "A required claim condition does not hold")
        .with_meta(Map::from_iter([("claim".to_owned(), json!(claim))]))
}

/// Step 6: a pipeline refusal as the route answers it. Nothing is committed.
fn refused(error: WriteError) -> ApiError {
    match &error {
        WriteError::Conflict { code, .. }
            if *code == core_metadata::quota::QUOTA_EXCEEDED || *code == auth_methods::LOCKOUT =>
        {
            ApiError::from(error)
        }
        WriteError::Validation(errors) | WriteError::Rule(errors) => {
            let first = errors.first();
            if first.is_some_and(|e| e.field.as_deref() == Some("email") && e.code() == "unique") {
                return conflict(PROVISIONING_EMAIL_TAKEN, "A user has this email");
            }
            let pointer = first.map(|e| format!("/{}", e.field.as_deref().unwrap_or("_record")));
            conflict(PROVISIONING_INVALID, "A users field rule refused the write")
                .with_meta(Map::from_iter([("pointer".to_owned(), json!(pointer))]))
        }
        WriteError::Forbidden(_) | WriteError::Refused { .. } | WriteError::Conflict { .. } => {
            conflict(PROVISIONING_INVALID, "The users rules refused the write")
        }
        _ => ApiError::from(error),
    }
}

/// Step 4.
async fn create(
    pipeline: &Pipeline,
    tx: &mut TenantTx<'_>,
    provider: &Provider,
    rules: &Rules,
    body: &Body,
) -> Result<(Outcome, Uuid, Vec<PendingReceipt>), ApiError> {
    let email = body.email.as_deref().unwrap_or_default().trim().to_ascii_lowercase();
    if !rules.domain_allowed(&email) {
        return Err(conflict(PROVISIONING_DOMAIN, "The email's domain is not provisioned"));
    }
    if let Some(claim) = rules.failed_condition(&body.claims) {
        return Err(condition_refused(claim));
    }
    if let Some(user) = existing(tx, body, &email).await? {
        return Ok((Outcome::Existing, user, Vec::new()));
    }
    let profile_name = rules.profile(&body.claims).map(str::to_owned);
    let profile = match &profile_name {
        Some(name) => profile_id(tx, name).await?,
        None => None,
    };
    let profile_name = profile_name.filter(|_| profile.is_some());
    let status = if profile.is_some() {
        rules.status.clone()
    } else {
        "PENDING_ACTIVATION".to_owned()
    };
    let (user, skipped, mut pending) = create_user(pipeline, tx, rules, body, &email, &status, profile).await?;
    store_receipt(tx, body, user, &provider.name).await?;
    let details = Provisioned {
        provider: &provider.name,
        status: &status,
        profile: profile_name.as_deref(),
        skipped,
        org_node: None,
        assignment: None,
    };
    pending.push(audited(pipeline, tx, PROVISIONED_EVENT, user, &details).await?);
    Ok((Outcome::Created, user, pending))
}

/// Step 4's receipt: under a transaction lock on the identity, the user a receipt names (the
/// create answers `existing`), else `409 PROVISIONING_EMAIL_TAKEN` when a user has `email`, else
/// nothing.
async fn existing(tx: &mut TenantTx<'_>, body: &Body, email: &str) -> Result<Option<Uuid>, ApiError> {
    let tenant = tx.tenant();
    let subject = subject_bytes(&body.subject_sha256);
    let lock = format!(
        "federated-user:{}:{}:{}",
        tenant.as_uuid(),
        body.issuer,
        body.subject_sha256
    );
    store::advisory_lock(&mut Tx::Tenant(tx), &lock).await?;
    let receipt: Option<Uuid> = sqlx::query_scalar(
        "SELECT r.user_id FROM federated_user_receipt r JOIN platform_user u \
         ON u.tenant_id = r.tenant_id AND u.id = r.user_id \
         WHERE r.tenant_id = $1 AND r.issuer = $2 AND r.subject_sha256 = $3 AND u.status <> 'ANONYMIZED' \
         AND u.user_type <> 'SERVICE'",
    )
    .bind(tenant.as_uuid())
    .bind(&body.issuer)
    .bind(&subject)
    .fetch_optional(tx.conn())
    .await?;
    if receipt.is_some() {
        return Ok(receipt);
    }
    let taken: bool =
        sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM platform_user WHERE tenant_id = $1 AND lower(email) = $2)")
            .bind(tenant.as_uuid())
            .bind(email)
            .fetch_one(tx.conn())
            .await?;
    if taken {
        return Err(conflict(PROVISIONING_EMAIL_TAKEN, "A user has this email"));
    }
    Ok(None)
}

/// Step 4's user: the mapped attributes, the email, `status`, and `profile` as its root
/// assignment when given; written as [`PlatformWriter::FEDERATION`]. Its id, the skipped
/// attributes and the write's events.
async fn create_user(
    pipeline: &Pipeline,
    tx: &mut TenantTx<'_>,
    rules: &Rules,
    body: &Body,
    email: &str,
    status: &str,
    profile: Option<Uuid>,
) -> Result<(Uuid, Vec<&'static str>, Vec<PendingReceipt>), ApiError> {
    let (attributes, skipped) = rules.attributes(&body.claims);
    let mut record: Record = attributes;
    record.insert("email".to_owned(), json!(email));
    record.insert("userType".to_owned(), json!("INTERNAL"));
    record.insert("status".to_owned(), json!(status));
    if let Some(profile) = profile {
        record.insert("profileId".to_owned(), json!(profile));
    }
    // Kn-dev spec p5/03 C9: verified only when the ID token said so; an `asserted` provider's
    // user starts unverified.
    if body.email_verified == Some(true) {
        record.insert("emailVerifiedAt".to_owned(), json!(jiff::Timestamp::now().to_string()));
    }
    let users = users(pipeline)?;
    let request = Request::platform(PlatformWriter::FEDERATION, None, None);
    let written = pipeline
        .create(&mut Tx::Tenant(tx), &request, users, record)
        .await
        .map_err(refused)?;
    let user = record_id(&written.record)?;
    Ok((user, skipped, written.pending))
}

/// Step 4's receipt row.
async fn store_receipt(tx: &mut TenantTx<'_>, body: &Body, user: Uuid, provider: &str) -> Result<(), ApiError> {
    let tenant = tx.tenant();
    let subject = subject_bytes(&body.subject_sha256);
    sqlx::query(
        "INSERT INTO federated_user_receipt (tenant_id, issuer, subject_sha256, user_id, provider) \
         VALUES ($1, $2, $3, $4, $5) ON CONFLICT (tenant_id, issuer, subject_sha256) \
         DO UPDATE SET user_id = EXCLUDED.user_id, provider = EXCLUDED.provider, created_at = now()",
    )
    .bind(tenant.as_uuid())
    .bind(&body.issuer)
    .bind(&subject)
    .bind(user)
    .bind(provider)
    .execute(tx.conn())
    .await?;
    Ok(())
}

/// The stored user a reapply reads.
type Stored = (String, String, Option<Uuid>, Option<String>, Record);

/// Its row: status, user type, profile id and name, then the four attributes.
type StoredRow = (
    String,
    String,
    Option<Uuid>,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
);

async fn stored(tx: &mut TenantTx<'_>, user: Uuid) -> Result<Option<Stored>, ApiError> {
    let tenant = tx.tenant();
    let row: Option<StoredRow> = sqlx::query_as(
        "SELECT u.status, u.user_type, u.profile_id, p.name, u.first_name, u.last_name, u.locale, u.timezone \
             FROM platform_user u LEFT JOIN profile p ON p.tenant_id = u.tenant_id AND p.id = u.profile_id \
             WHERE u.tenant_id = $1 AND u.id = $2 FOR UPDATE OF u",
    )
    .bind(tenant.as_uuid())
    .bind(user)
    .fetch_optional(tx.conn())
    .await?;
    Ok(row.map(|(status, kind, profile, name, first, last, locale, zone)| {
        let mut values = Record::new();
        for (field, value) in ATTRIBUTES.iter().zip([first, last, locale, zone]) {
            if let Some(value) = value {
                values.insert((*field).to_owned(), Value::String(value));
            }
        }
        (status, kind, profile, name, values)
    }))
}

/// Step 5.
async fn reapply(
    pipeline: &Pipeline,
    db: &Db,
    tx: &mut TenantTx<'_>,
    provider: &Provider,
    rules: &Rules,
    body: &Body,
) -> Result<(Outcome, Uuid, Vec<PendingReceipt>), ApiError> {
    let user = body.user_id.unwrap_or_default();
    let not_user = || {
        conflict(
            PROVISIONING_USER,
            "The user is not an active user federation may update",
        )
    };
    let Some((status, kind, profile, from_profile, current)) = stored(tx, user).await? else {
        return Err(not_user());
    };
    if status != "ACTIVE" || kind == "SERVICE" {
        return Err(not_user());
    }
    // The grant is read after `stored` locked the user row: a grant write takes `FOR SHARE` on the
    // grantee's row, so none commits between this read and the update. The `users` grant-holder
    // stage leaves `FEDERATION` to this check (core-authz `users::GrantHolders`).
    let grant = core_authz::principal::grant_held(db, tx.tenant(), user)
        .await
        .map_err(|e| ApiError::busy(&e))?;
    if grant {
        return Err(not_user());
    }
    if let Some(claim) = rules.failed_condition(&body.claims) {
        return Err(condition_refused(claim));
    }
    let Some(to_profile) = rules.profile(&body.claims).map(str::to_owned) else {
        return Err(conflict(PROVISIONING_UNMAPPED, "The rules give no profile"));
    };
    let Some(to_id) = profile_id(tx, &to_profile).await? else {
        return Err(conflict(PROVISIONING_UNMAPPED, "The rules give no profile"));
    };
    let (attributes, skipped) = rules.attributes(&body.claims);
    let mut changes = Record::new();
    let mut changed: Vec<&'static str> = Vec::new();
    if profile != Some(to_id) {
        changes.insert("profileId".to_owned(), json!(to_id));
        changed.push("profileId");
    }
    for field in ATTRIBUTES {
        if let Some(value) = attributes.get(field)
            && current.get(field) != Some(value)
        {
            changes.insert(field.to_owned(), value.clone());
            changed.push(field);
        }
    }
    if changes.is_empty() {
        return Ok((Outcome::Unchanged, user, Vec::new()));
    }
    let users = users(pipeline)?;
    let request = Request::platform(PlatformWriter::FEDERATION, None, None);
    let written = pipeline
        .update(&mut Tx::Tenant(tx), &request, users, user, changes)
        .await
        .map_err(refused)?;
    auth_methods::guard_in(tx, [core_model::kernel::USERS])
        .await
        .map_err(refused)?;
    let profile_changed = changed.contains(&"profileId");
    let details = Remapped {
        provider: &provider.name,
        changed,
        from_profile: profile_changed.then_some(from_profile.as_deref()),
        to_profile: profile_changed.then_some(to_profile.as_str()),
        skipped,
        org_node: None,
        assignment: None,
    };
    let mut pending = written.pending;
    pending.push(audited(pipeline, tx, REMAPPED_EVENT, user, &details).await?);
    Ok((Outcome::Updated, user, pending))
}

/// Kn-dev spec p10/14 R3: an invited user's activation by a provider's first sign-in. The user is
/// `PENDING_ACTIVATION` and an `INTERNAL` or `PORTAL` user who is no signup user and no grant
/// holder; the provider's `require` conditions hold; the write is `status: ACTIVE` (and
/// `emailVerifiedAt` when null) as `FEDERATION`.
async fn activate(
    pipeline: &Pipeline,
    db: &Db,
    tx: &mut TenantTx<'_>,
    provider: &Provider,
    rules: Option<&Rules>,
    body: &Body,
) -> Result<(Outcome, Uuid, Vec<PendingReceipt>), ApiError> {
    if !provider.activate_pending {
        return Err(conflict(
            PROVISIONING_OFF,
            "The provider does not activate invited users",
        ));
    }
    let user = body.user_id.unwrap_or_default();
    let not_user = || {
        conflict(
            PROVISIONING_USER,
            "The user is not a pending user federation may activate",
        )
    };
    let Some((status, kind, _, _, _)) = stored(tx, user).await? else {
        return Err(not_user());
    };
    let (signup, verified): (bool, bool) = sqlx::query_as(
        "SELECT signup_pending_until IS NOT NULL, email_verified_at IS NOT NULL \
         FROM platform_user WHERE tenant_id = $1 AND id = $2",
    )
    .bind(tx.tenant().as_uuid())
    .bind(user)
    .fetch_one(tx.conn())
    .await?;
    if status != "PENDING_ACTIVATION" || kind == "SERVICE" || signup {
        return Err(not_user());
    }
    let grant = core_authz::principal::grant_held(db, tx.tenant(), user)
        .await
        .map_err(|e| ApiError::busy(&e))?;
    if grant {
        return Err(not_user());
    }
    if let Some(claim) = rules.and_then(|rules| rules.failed_condition(&body.claims)) {
        return Err(condition_refused(claim));
    }
    let mut changes = Record::new();
    changes.insert("status".to_owned(), json!("ACTIVE"));
    if !verified {
        changes.insert("emailVerifiedAt".to_owned(), json!(jiff::Timestamp::now().to_string()));
    }
    let request = Request::platform(PlatformWriter::FEDERATION, None, None);
    let written = pipeline
        .update(&mut Tx::Tenant(tx), &request, users(pipeline)?, user, changes)
        .await
        .map_err(refused)?;
    auth_methods::guard_in(tx, [core_model::kernel::USERS])
        .await
        .map_err(refused)?;
    let mut pending = written.pending;
    pending.push(
        audited(
            pipeline,
            tx,
            ACTIVATED_EVENT,
            user,
            &Activated {
                provider: &provider.name,
            },
        )
        .await?,
    );
    Ok((Outcome::Updated, user, pending))
}

/// `federated-user.activated` details (kn-protocol `event-types.v1.yaml`).
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Activated<'a> {
    provider: &'a str,
}

fn users(pipeline: &Pipeline) -> Result<&core_model::Collection, ApiError> {
    pipeline
        .registry()
        .get(core_model::kernel::USERS)
        .ok_or_else(|| ApiError::internal(&"users is not in the registry"))
}

fn record_id(record: &Record) -> Result<Uuid, ApiError> {
    record
        .get("id")
        .and_then(Value::as_str)
        .and_then(|id| Uuid::parse_str(id).ok())
        .ok_or_else(|| ApiError::internal(&"a stored record has no id"))
}

/// `federated-user.provisioned` details (kn-protocol `event-types.v1.yaml`).
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Provisioned<'a> {
    provider: &'a str,
    status: &'a str,
    profile: Option<&'a str>,
    skipped: Vec<&'static str>,
    /// Kn-dev spec p9/09 R16: a node-bound provider's node of placement.
    #[serde(skip_serializing_if = "Option::is_none")]
    org_node: Option<Uuid>,
    /// Kn-dev spec p9/09 R16: the assignment created there, or null.
    #[serde(skip_serializing_if = "Option::is_none")]
    assignment: Option<Option<Uuid>>,
}

/// `federated-user.remapped` details.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Remapped<'a> {
    provider: &'a str,
    changed: Vec<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    from_profile: Option<Option<&'a str>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    to_profile: Option<&'a str>,
    skipped: Vec<&'static str>,
    /// Kn-dev spec p9/09 R17: the node whose assignment a node-bound reapply judged.
    #[serde(skip_serializing_if = "Option::is_none")]
    org_node: Option<Uuid>,
    /// Kn-dev spec p9/09 R17: the user's assignment there, or null.
    #[serde(skip_serializing_if = "Option::is_none")]
    assignment: Option<Option<Uuid>>,
}

/// The entry, in the write's transaction: actor `system`, the user as the entry's user.
async fn audited<T: Serialize>(
    pipeline: &Pipeline,
    tx: &mut TenantTx<'_>,
    event: &str,
    user: Uuid,
    details: &T,
) -> Result<PendingReceipt, ApiError> {
    let queue = pipeline
        .emitter()
        .audit()
        .ok_or_else(|| ApiError::internal(&"provisioning needs the audit queue"))?;
    let built = audit::builder(event, &FEDERATION, None, None)
        .user(Some(user))
        .details(details)
        .build()
        .map_err(audit::refused)?;
    Ok(audit::record(queue, &mut Tx::Tenant(tx), built).await?)
}

mod node;
use node::{node_create, node_reapply};

#[cfg(test)]
mod tests;
