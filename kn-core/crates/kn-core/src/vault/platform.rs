//! Platform credentials (spec p3/05 C11, C12, C15, C19): `/{slug}/api/admin/platform-credentials`
//! and `/{slug}/api/admin/platform-credential-tests`, rows of the platform tables
//! (`platform_credential`, its secret, state and tests) written in a labelled `PlatformTx`. They
//! are no tenant's collection and in no tree.
//!
//! - Only a platform admin is admitted (`403` before anything is read), and only on a session:
//!   the routes are tagged `session-only` in core's edge routes, where kn-edge's
//!   `pat-no-session-only` refuses a PAT or a missing `amr`, and core refuses them again here.
//! - The same rules as a tenant's `credentials`: the item attributes, `credentialType` and `name`
//!   immutable, the type's `scopes` must hold `platform` (`400 credentialTypeNotAllowed`),
//!   `properties` against the type's `propertiesSchema`, the input-only `secret` against its
//!   `secretSchema` and `vault.secret.max-bytes`, every error with a static detail; a binding
//!   change without a secret clears it (`meta.secretCleared`); the computed attributes on every
//!   answer; `Cache-Control: no-store` after a secret write.
//! - G2: deleting a credential a platform value names (`notify.smtp.credential`, any definition
//!   whose `x-kn-ref` is `platform-credentials`) is `409 IN_USE`.
//! - Audits `platform-credential.created`, `.updated`, `.secret-set`, `.secret-cleared`,
//!   `.deleted` and `.tested`, never with a value.
//!
//! The types come from the embedded packages ([`super::embedded_types`]): the platform has no
//! catalog rows of its own.

use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::Response;
use core_authz::Caller;
use core_authz::error::{ApiError, document};
use core_metadata::store::Tx;
use core_metadata::{Actor, FieldError, WriteError};
use core_protection::vault::VaultScope;
use core_settings::api::RequestHead;
use core_vault::types::Scope;
use core_vault::{CredentialType, SecretValue, Slot};
use kn_audit::Target;
use kn_audit::details::{
    PlatformCredentialCreated, PlatformCredentialDeleted, PlatformCredentialSecretCleared, PlatformCredentialSecretSet,
    PlatformCredentialTested, PlatformCredentialUpdated,
};
use kn_db::PlatformTx;
use kn_jsonapi::{LinkBuilder, QueryParams, page_meta};
use kn_outbox::PendingReceipt;
use kn_service::RequestId;
use kn_service::assertion::Amr;
use serde_json::{Map, Value, json};
use uuid::Uuid;

use super::credential_test::{self, Outcome, Prepared};
use super::store::{self, TestRow, instant};
use super::{CREDENTIAL_TYPE_NOT_ALLOWED, MAX_BYTES, SECRET, SECRET_CLEARED, VaultState};

/// The resource type of a platform credential.
pub const PLATFORM_CREDENTIALS: &str = "platform-credentials";
/// The resource type of a platform credential's test.
pub const PLATFORM_CREDENTIAL_TESTS: &str = "platform-credential-tests";

/// The platform transaction's label.
const TX: &str = "vault: platform credentials";

/// The detail of a PAT or a missing `amr` (C11).
pub const SESSION_REQUIRED: &str = "Platform credentials need a signed-in session";

/// The item attributes a write may send, besides the input-only `secret`.
const WRITABLE: [&str; 6] = [
    "name",
    "displayName",
    "credentialType",
    "description",
    "active",
    "properties",
];

/// The columns of a [`StoredRow`].
macro_rules! columns {
    () => {
        "id, name, display_name, credential_type, description, active, properties, \
         (EXTRACT(EPOCH FROM created_at) * 1000000)::bigint, (EXTRACT(EPOCH FROM updated_at) * 1000000)::bigint, \
         created_by, updated_by"
    };
}

type StoredRow = (
    Uuid,
    String,
    Option<String>,
    String,
    Option<String>,
    bool,
    Value,
    i64,
    i64,
    Option<Uuid>,
    Option<Uuid>,
);

/// One `platform_credential` row.
#[derive(Clone, Debug)]
struct Stored {
    id: Uuid,
    name: String,
    display_name: Option<String>,
    credential_type: String,
    description: Option<String>,
    active: bool,
    properties: Value,
    created_at: i64,
    updated_at: i64,
    created_by: Option<Uuid>,
    updated_by: Option<Uuid>,
}

impl From<StoredRow> for Stored {
    fn from(row: StoredRow) -> Self {
        let (
            id,
            name,
            display_name,
            credential_type,
            description,
            active,
            properties,
            created_at,
            updated_at,
            created_by,
            updated_by,
        ) = row;
        Self {
            id,
            name,
            display_name,
            credential_type,
            description,
            active,
            properties,
            created_at,
            updated_at,
            created_by,
            updated_by,
        }
    }
}

impl Stored {
    fn item(&self) -> Map<String, Value> {
        let mut map = Map::new();
        map.insert("name".into(), json!(self.name));
        map.insert("displayName".into(), json!(self.display_name));
        map.insert("credentialType".into(), json!(self.credential_type));
        map.insert("description".into(), json!(self.description));
        map.insert("active".into(), json!(self.active));
        map.insert("properties".into(), self.properties.clone());
        map
    }
}

async fn find(tx: &mut PlatformTx<'_>, id: Uuid, lock: bool) -> Result<Option<Stored>, sqlx::Error> {
    let query = if lock {
        concat!(
            "SELECT ",
            columns!(),
            " FROM platform_credential WHERE id = $1 FOR UPDATE"
        )
    } else {
        concat!("SELECT ", columns!(), " FROM platform_credential WHERE id = $1")
    };
    let row: Option<StoredRow> = sqlx::query_as(query).bind(id).fetch_optional(tx.conn()).await?;
    Ok(row.map(Stored::from))
}

fn not_found(id: &str) -> ApiError {
    ApiError::not_found(format!("Platform credential '{id}' not found"))
}

/// A platform admin on a session (C11): `403` for anyone else, a PAT or a missing `amr`.
async fn admin(state: &VaultState, head: &RequestHead) -> Result<Caller, ApiError> {
    let caller = state.authz.platform_admin(head).await?;
    if caller.amr != Some(Amr::Oidc) {
        return Err(ApiError::forbidden(SESSION_REQUIRED));
    }
    Ok(caller)
}

fn actor(caller: &Caller) -> Actor {
    Actor::PlatformAdmin {
        user_id: caller.principal.user_id,
        home_tenant_id: caller.principal.tenant_id,
    }
}

fn resource(row: &Stored, computed: Option<&Map<String, Value>>, links: &LinkBuilder) -> Value {
    let mut attributes = row.item();
    attributes.insert("createdAt".into(), instant(Some(row.created_at)));
    attributes.insert("updatedAt".into(), instant(Some(row.updated_at)));
    attributes.insert("createdBy".into(), json!(row.created_by.map(|u| u.to_string())));
    attributes.insert("updatedBy".into(), json!(row.updated_by.map(|u| u.to_string())));
    if let Some(computed) = computed {
        attributes.extend(computed.clone());
    }
    let id = row.id.to_string();
    json!({
        "type": PLATFORM_CREDENTIALS,
        "id": id,
        "attributes": attributes,
        "links": { "self": links.path(&["admin", PLATFORM_CREDENTIALS, &id]) },
    })
}

async fn resource_in(tx: &mut PlatformTx<'_>, row: &Stored, links: &LinkBuilder) -> Result<Value, ApiError> {
    let computed = store::computed_platform(tx, &[row.id]).await?;
    Ok(resource(row, computed.get(&row.id), links))
}

fn malformed(pointer: &str) -> ApiError {
    ApiError::at(
        StatusCode::BAD_REQUEST,
        "INVALID_PAYLOAD",
        "Malformed platform-credentials document",
        pointer,
    )
}

/// A write's body: the attributes, and the secret taken out of them at once.
struct Input {
    attributes: Map<String, Value>,
    /// `None` omitted, `Some(None)` `null`, else the secret.
    secret: Option<Option<SecretValue>>,
}

fn input(bytes: &[u8], id: Option<&str>) -> Result<Input, ApiError> {
    let mut document: Value = serde_json::from_slice(bytes).map_err(|_| malformed("/data"))?;
    let data = document
        .get_mut("data")
        .and_then(Value::as_object_mut)
        .ok_or_else(|| malformed("/data"))?;
    if data.get("type").and_then(Value::as_str) != Some(PLATFORM_CREDENTIALS) {
        return Err(ApiError::at(
            StatusCode::CONFLICT,
            "TYPE_MISMATCH",
            "The resource type must be platform-credentials",
            "/data/type",
        ));
    }
    if let (Some(id), Some(sent)) = (id, data.get("id"))
        && sent.as_str() != Some(id)
    {
        return Err(ApiError::at(
            StatusCode::CONFLICT,
            "ID_MISMATCH",
            "The resource id does not match the URL",
            "/data/id",
        ));
    }
    let mut attributes = match data.remove("attributes") {
        None => Map::new(),
        Some(Value::Object(map)) => map,
        Some(_) => return Err(malformed("/data/attributes")),
    };
    // The secret leaves the body before anything else reads it (C3, C4).
    let secret = attributes
        .remove(SECRET)
        .map(|value| (!value.is_null()).then(|| SecretValue::new(value)));
    drop(document);
    for name in attributes.keys() {
        if !WRITABLE.contains(&name.as_str()) {
            let detail = if super::COMPUTED_ATTRIBUTES.contains(&name.as_str())
                || matches!(name.as_str(), "createdAt" | "updatedAt" | "createdBy" | "updatedBy")
            {
                "This attribute is read-only"
            } else {
                "This attribute is not a platform credential's"
            };
            return Err(ApiError::at(
                StatusCode::BAD_REQUEST,
                "VALIDATION_FAILED",
                detail,
                &format!("/data/attributes/{name}"),
            ));
        }
    }
    Ok(Input { attributes, secret })
}

fn max_bytes(state: &VaultState) -> usize {
    usize::try_from(state.settings.platform().u64_or(MAX_BYTES, 16_384)).unwrap_or(16_384)
}

fn backtrack() -> usize {
    core_model::registry::DEFAULT_REGEX_BACKTRACK_LIMIT
}

fn optional_text(item: &Map<String, Value>, name: &str, max: usize, errors: &mut Vec<FieldError>) {
    match item.get(name) {
        None | Some(Value::Null) => {}
        Some(Value::String(text)) if text.chars().count() <= max => {}
        Some(Value::String(_)) => errors.push(FieldError::new(
            name,
            "maxLength",
            format!("{name} must be at most {max} characters"),
        )),
        Some(_) => errors.push(FieldError::new(name, "type", format!("{name} must be a string"))),
    }
}

fn valid_name(name: &str) -> bool {
    let bytes = name.as_bytes();
    !bytes.is_empty()
        && bytes.len() <= 100
        && (bytes[0].is_ascii_lowercase() || bytes[0].is_ascii_digit())
        && bytes
            .iter()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'.' | b'_' | b'-'))
}

/// The field errors of `item` (the merged attributes) and `secret` (C2, C3, C8, B6); `kind` is
/// `None` when `credentialType` names no type.
fn validate(
    item: &Map<String, Value>,
    before: Option<&Stored>,
    kind: Option<&CredentialType>,
    secret: Option<&SecretValue>,
    max: usize,
) -> Vec<FieldError> {
    let mut errors = Vec::new();
    match item.get("name") {
        Some(Value::String(name)) if valid_name(name) => {}
        None => errors.push(FieldError::new("name", "required", "name is required")),
        Some(_) => errors.push(FieldError::new(
            "name",
            "pattern",
            "name must be lower-case letters, digits, '.', '_' or '-', at most 100",
        )),
    }
    if let Some(before) = before {
        if item.get("name").and_then(Value::as_str) != Some(before.name.as_str()) {
            errors.push(FieldError::new("name", "immutable", "name cannot change"));
        }
        if item.get("credentialType").and_then(Value::as_str) != Some(before.credential_type.as_str()) {
            errors.push(FieldError::new(
                "credentialType",
                "immutable",
                "credentialType cannot change",
            ));
        }
    }
    optional_text(item, "displayName", 200, &mut errors);
    optional_text(item, "description", 1000, &mut errors);
    if !item.get("active").is_none_or(Value::is_boolean) {
        errors.push(FieldError::new("active", "type", "active must be a boolean"));
    }
    if !item.get("properties").is_some_and(Value::is_object) {
        errors.push(FieldError::new("properties", "type", "properties must be an object"));
    }
    let key = item.get("credentialType").and_then(Value::as_str);
    match (key, kind) {
        (None, _) => errors.push(FieldError::new(
            "credentialType",
            "required",
            "credentialType is required",
        )),
        (Some(_), None) => errors.push(FieldError::new(
            "credentialType",
            "reference",
            "credentialType names no credential type",
        )),
        (Some(key), Some(kind)) => {
            if !kind.allows(Scope::Platform) {
                errors.push(FieldError::new(
                    "credentialType",
                    CREDENTIAL_TYPE_NOT_ALLOWED,
                    format!("Credential type '{key}' cannot be used by a platform credential"),
                ));
            }
            if let Some(properties) = item.get("properties").filter(|p| p.is_object()) {
                for violation in kind.validate_properties(properties, backtrack()) {
                    errors.push(FieldError::new(
                        &format!("properties{}", violation.path),
                        violation.code,
                        violation.message,
                    ));
                }
            }
            if let Some(secret) = secret {
                for error in kind.validate_secret(secret, max, backtrack()) {
                    errors.push(FieldError::new(
                        &format!("{SECRET}{}", error.pointer),
                        error.code,
                        error.detail,
                    ));
                }
            }
        }
    }
    errors
}

/// The credential's audit target.
fn target(id: Uuid, name: &str) -> Option<Target> {
    Some(Target::new(
        "platform-credential",
        id.to_string(),
        Some(name.to_owned()),
    ))
}

/// Enqueues a platform audit event in `tx`.
async fn audit<T: serde::Serialize>(
    state: &VaultState,
    tx: &mut PlatformTx<'_>,
    caller: &Caller,
    request_id: &RequestId,
    name: &str,
    row: (Uuid, &str),
    details: &T,
) -> Result<PendingReceipt, ApiError> {
    let queue = state
        .emitter
        .audit()
        .ok_or_else(|| ApiError::internal(&"the vault needs the audit queue"))?;
    let event =
        core_metadata::audit::platform_builder(name, &actor(caller), Some(request_id.as_str()), caller.client.as_ref())
            .target(target(row.0, row.1))
            .details(details)
            .build_platform()
            .map_err(|e| ApiError::from(core_metadata::audit::refused(e)))?;
    kn_audit::enqueue_platform(queue, tx, event)
        .await
        .map_err(|e| ApiError::from(core_metadata::audit::refused(e)))
}

/// Seals `secret` for the platform credential `id` of `kind` with `properties`.
async fn seal(
    state: &VaultState,
    id: Uuid,
    kind: &CredentialType,
    properties: &Value,
    secret: &SecretValue,
) -> Result<core_vault::Sealed, ApiError> {
    let binding = kind
        .binding_digest(properties)
        .ok_or_else(|| ApiError::internal(&"a credential's binding properties do not normalize"))?;
    let slot = Slot {
        scope: VaultScope::Platform,
        credential: id,
        credential_type: kind.key(),
        binding,
    };
    // Validated above; a failure names no value.
    core_vault::seal(&state.keys, &slot, secret, max_bytes(state))
        .await
        .map_err(|e| ApiError::internal(&format!("sealing a credential secret failed: {e}")))
}

fn with_no_store(mut response: Response, secret_written: bool) -> Response {
    if secret_written {
        response
            .headers_mut()
            .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    }
    response
}

/// `GET /{slug}/api/admin/platform-credentials`: `filter[name]` and the page.
pub async fn list(
    State(state): State<VaultState>,
    head: RequestHead,
    Path(slug): Path<String>,
    query: QueryParams,
) -> Result<Response, ApiError> {
    let mut name = None;
    for (filter, value) in query.filters() {
        match filter {
            "[name]" | "[name][eq]" => name = Some(value.to_owned()),
            _ => return Err(only_filter("name", filter)),
        }
    }
    admin(&state, &head).await?;
    let platform = state.settings.platform();
    let page = core_authz::api::page(
        &query,
        platform.u64_or(core_authz::api::PAGE_SIZE_DEFAULT, 20),
        platform.u64_or(core_authz::api::PAGE_SIZE_MAX, 200),
    );
    let offset = page.number.saturating_sub(1).saturating_mul(page.size);
    let mut tx = state.db.begin_platform(TX).await?;
    let total: i64 = sqlx::query_scalar("SELECT count(*) FROM platform_credential WHERE $1::text IS NULL OR name = $1")
        .bind(name.as_deref())
        .fetch_one(tx.conn())
        .await?;
    let total = u64::try_from(total).unwrap_or(0);
    let rows: Vec<StoredRow> = sqlx::query_as(concat!(
        "SELECT ",
        columns!(),
        " FROM platform_credential WHERE $1::text IS NULL OR name = $1 ORDER BY name LIMIT $2 OFFSET $3"
    ))
    .bind(name.as_deref())
    .bind(i64::try_from(page.size).unwrap_or(i64::MAX))
    .bind(i64::try_from(offset).unwrap_or(i64::MAX))
    .fetch_all(tx.conn())
    .await?;
    let rows: Vec<Stored> = rows.into_iter().map(Stored::from).collect();
    let ids: Vec<Uuid> = rows.iter().map(|r| r.id).collect();
    let computed = store::computed_platform(&mut tx, &ids).await?;
    tx.commit().await?;
    let links = LinkBuilder::new(&slug);
    let data: Vec<Value> = rows
        .iter()
        .map(|row| resource(row, computed.get(&row.id), &links))
        .collect();
    Ok(paged(&links, PLATFORM_CREDENTIALS, &query, &page, total, data))
}

fn only_filter(name: &str, filter: &str) -> ApiError {
    ApiError::from(
        kn_jsonapi::ErrorObject::new(
            StatusCode::BAD_REQUEST,
            kn_jsonapi::INVALID_QUERY,
            format!("Only filter[{name}] is supported"),
        )
        .with_source(kn_jsonapi::Source::Parameter(format!("filter{filter}"))),
    )
}

fn paged(
    links: &LinkBuilder,
    resource: &str,
    query: &QueryParams,
    page: &core_authz::api::Page,
    total: u64,
    data: Vec<Value>,
) -> Response {
    let pages = total.div_ceil(page.size.max(1));
    let path = links.path(&["admin", resource]);
    let page_links = LinkBuilder::page_links(&path, query.pairs(), page.number, page.size, pages);
    document(
        StatusCode::OK,
        json!({
            "data": data,
            "meta": { "page": page_meta(page.number, page.size, total, pages, page.requested) },
            "links": page_links,
        }),
    )
}

/// `GET /{slug}/api/admin/platform-credentials/{id}`.
pub async fn get(
    State(state): State<VaultState>,
    head: RequestHead,
    Path((slug, id)): Path<(String, String)>,
) -> Result<Response, ApiError> {
    admin(&state, &head).await?;
    let uuid = Uuid::try_parse(&id).map_err(|_| not_found(&id))?;
    let mut tx = state.db.begin_platform(TX).await?;
    let row = find(&mut tx, uuid, false).await?.ok_or_else(|| not_found(&id))?;
    let resource = resource_in(&mut tx, &row, &LinkBuilder::new(&slug)).await?;
    tx.commit().await?;
    Ok(document(StatusCode::OK, json!({ "data": resource })))
}

/// `POST /{slug}/api/admin/platform-credentials`.
pub async fn create(
    State(state): State<VaultState>,
    request_id: RequestId,
    head: RequestHead,
    Path(slug): Path<String>,
    bytes: Bytes,
) -> Result<Response, ApiError> {
    let caller = admin(&state, &head).await?;
    let Input { mut attributes, secret } = input(&bytes, None)?;
    attributes.entry("active").or_insert(json!(true));
    attributes.entry("properties").or_insert_with(|| json!({}));
    let kind = attributes
        .get("credentialType")
        .and_then(Value::as_str)
        .and_then(|key| state.types.get(key))
        .cloned();
    let errors = validate(
        &attributes,
        None,
        kind.as_ref(),
        secret.as_ref().and_then(Option::as_ref),
        max_bytes(&state),
    );
    if !errors.is_empty() {
        return Err(WriteError::Validation(errors).into());
    }
    let Some(kind) = kind else {
        return Err(ApiError::internal(&"a validated credential has no type"));
    };
    let name = attributes
        .get("name")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    let mut tx = state.db.begin_platform(TX).await?;
    let taken: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM platform_credential WHERE name = $1)")
        .bind(&name)
        .fetch_one(tx.conn())
        .await?;
    if taken {
        return Err(unique());
    }
    let id = Uuid::now_v7();
    let by = Some(caller.principal.user_id);
    let properties = attributes.get("properties").cloned().unwrap_or_else(|| json!({}));
    let inserted = sqlx::query(
        "INSERT INTO platform_credential (id, name, display_name, credential_type, description, active, \
             properties, created_by, updated_at, updated_by) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, clock_timestamp(), $8)",
    )
    .bind(id)
    .bind(&name)
    .bind(attributes.get("displayName").and_then(Value::as_str))
    .bind(kind.key())
    .bind(attributes.get("description").and_then(Value::as_str))
    .bind(attributes.get("active").and_then(Value::as_bool).unwrap_or(true))
    .bind(&properties)
    .bind(by)
    .execute(tx.conn())
    .await;
    match inserted {
        Ok(_) => {}
        Err(error) if is_unique(&error) => return Err(unique()),
        Err(error) => return Err(error.into()),
    }
    let mut pending = Vec::new();
    let sealed = if let Some(Some(secret)) = &secret {
        let sealed = seal(&state, id, &kind, &properties, secret).await?;
        store::put_platform(&mut tx, id, &sealed, by).await?;
        true
    } else {
        false
    };
    let details = PlatformCredentialCreated {
        credential_type: kind.key().to_owned(),
        secret_set: sealed,
        properties: properties.clone(),
    };
    let row = (id, name.as_str());
    pending.push(
        audit(
            &state,
            &mut tx,
            &caller,
            &request_id,
            "platform-credential.created",
            row,
            &details,
        )
        .await?,
    );
    if sealed {
        let details = PlatformCredentialSecretSet {};
        pending.push(
            audit(
                &state,
                &mut tx,
                &caller,
                &request_id,
                "platform-credential.secret-set",
                row,
                &details,
            )
            .await?,
        );
    }
    drop(secret);
    let stored = find(&mut tx, id, false)
        .await?
        .ok_or_else(|| ApiError::internal(&"a created platform credential is missing"))?;
    let resource = resource_in(&mut tx, &stored, &LinkBuilder::new(&slug)).await?;
    state
        .emitter
        .outbox()
        .commit_platform(tx, pending)
        .await
        .map_err(|e| ApiError::internal(&e))?;
    Ok(with_no_store(
        core_authz::error::created(json!({ "data": resource })),
        sealed,
    ))
}

fn unique() -> ApiError {
    WriteError::Validation(vec![FieldError::new(
        "name",
        "unique",
        "A platform credential already has this name",
    )])
    .into()
}

fn is_unique(error: &sqlx::Error) -> bool {
    error
        .as_database_error()
        .and_then(|e| e.code())
        .is_some_and(|code| code == "23505")
}

/// `PATCH /{slug}/api/admin/platform-credentials/{id}`.
pub async fn update(
    State(state): State<VaultState>,
    request_id: RequestId,
    head: RequestHead,
    Path((slug, id)): Path<(String, String)>,
    bytes: Bytes,
) -> Result<Response, ApiError> {
    let caller = admin(&state, &head).await?;
    let uuid = Uuid::try_parse(&id).map_err(|_| not_found(&id))?;
    let Input { attributes, secret } = input(&bytes, Some(&id))?;
    let mut tx = state.db.begin_platform(TX).await?;
    let before = find(&mut tx, uuid, true).await?.ok_or_else(|| not_found(&id))?;
    let mut item = before.item();
    for (name, value) in attributes {
        item.insert(name, value);
    }
    let kind = state.types.get(&before.credential_type).cloned();
    let errors = validate(
        &item,
        Some(&before),
        kind.as_ref(),
        secret.as_ref().and_then(Option::as_ref),
        max_bytes(&state),
    );
    if !errors.is_empty() {
        return Err(WriteError::Validation(errors).into());
    }
    let Some(kind) = kind else {
        return Err(ApiError::internal(&"a validated credential has no type"));
    };
    let properties = item.get("properties").cloned().unwrap_or_else(|| json!({}));
    let changed: Vec<String> = ["displayName", "description", "active", "properties"]
        .into_iter()
        .filter(|name| before.item().get(*name) != item.get(*name))
        .map(str::to_owned)
        .collect();
    let by = Some(caller.principal.user_id);
    if !changed.is_empty() {
        sqlx::query(
            "UPDATE platform_credential SET display_name = $2, description = $3, active = $4, properties = $5, \
                 updated_at = clock_timestamp(), updated_by = $6 \
             WHERE id = $1",
        )
        .bind(uuid)
        .bind(item.get("displayName").and_then(Value::as_str))
        .bind(item.get("description").and_then(Value::as_str))
        .bind(item.get("active").and_then(Value::as_bool).unwrap_or(true))
        .bind(&properties)
        .bind(by)
        .execute(tx.conn())
        .await?;
    }
    let row = (uuid, before.name.as_str());
    let mut pending = Vec::new();
    if !changed.is_empty() {
        let details = PlatformCredentialUpdated {
            changed,
            properties: properties.clone(),
        };
        pending.push(
            audit(
                &state,
                &mut tx,
                &caller,
                &request_id,
                "platform-credential.updated",
                row,
                &details,
            )
            .await?,
        );
    }
    let written = matches!(secret, Some(Some(_)));
    let cleared = match &secret {
        Some(Some(secret)) => {
            let sealed = seal(&state, uuid, &kind, &properties, secret).await?;
            store::put_platform(&mut tx, uuid, &sealed, by).await?;
            let details = PlatformCredentialSecretSet {};
            pending.push(
                audit(
                    &state,
                    &mut tx,
                    &caller,
                    &request_id,
                    "platform-credential.secret-set",
                    row,
                    &details,
                )
                .await?,
            );
            None
        }
        Some(None) => store::remove_platform(&mut tx, uuid).await?.then_some("explicit"),
        None if kind.binding_changed(&before.properties, &properties) => store::remove_platform(&mut tx, uuid)
            .await?
            .then_some("binding-changed"),
        None => None,
    };
    drop(secret);
    if let Some(reason) = cleared {
        let details = PlatformCredentialSecretCleared {
            reason: reason.to_owned(),
        };
        pending.push(
            audit(
                &state,
                &mut tx,
                &caller,
                &request_id,
                "platform-credential.secret-cleared",
                row,
                &details,
            )
            .await?,
        );
    }
    let stored = find(&mut tx, uuid, false)
        .await?
        .ok_or_else(|| ApiError::internal(&"an updated platform credential is missing"))?;
    let resource = resource_in(&mut tx, &stored, &LinkBuilder::new(&slug)).await?;
    state
        .emitter
        .outbox()
        .commit_platform(tx, pending)
        .await
        .map_err(|e| ApiError::internal(&e))?;
    let mut body = json!({ "data": resource });
    if cleared.is_some() {
        body["meta"] = json!({ SECRET_CLEARED: true });
    }
    Ok(with_no_store(
        document(StatusCode::OK, body),
        written || cleared.is_some(),
    ))
}

/// The platform keys whose value names `name` and whose definition references a platform
/// credential (G2), read in `tx` so a concurrent setting write is ordered with this delete.
async fn naming(state: &VaultState, tx: &mut PlatformTx<'_>, name: &str) -> Result<Vec<String>, ApiError> {
    let keys: Vec<String> = sqlx::query_scalar(
        "SELECT DISTINCT key FROM setting_platform_value WHERE value = to_jsonb($1::text) ORDER BY key",
    )
    .bind(name)
    .fetch_all(tx.conn())
    .await?;
    let view = state.settings.platform();
    Ok(keys
        .into_iter()
        .filter(|key| {
            view.definition(key)
                .is_some_and(|d| core_settings::service::platform_credential_types(&d.schema).is_some())
        })
        .collect())
}

/// `DELETE /{slug}/api/admin/platform-credentials/{id}`: its secret, state and tests go with it.
pub async fn delete(
    State(state): State<VaultState>,
    request_id: RequestId,
    head: RequestHead,
    Path((_slug, id)): Path<(String, String)>,
) -> Result<Response, ApiError> {
    let caller = admin(&state, &head).await?;
    let uuid = Uuid::try_parse(&id).map_err(|_| not_found(&id))?;
    let mut tx = state.db.begin_platform(TX).await?;
    let before = find(&mut tx, uuid, true).await?.ok_or_else(|| not_found(&id))?;
    let keys = naming(&state, &mut tx, &before.name).await?;
    if !keys.is_empty() {
        let mut meta = Map::new();
        meta.insert("settings".into(), json!(keys));
        return Err(WriteError::Conflict {
            code: core_metadata::guards::references::IN_USE,
            detail: format!(
                "Platform credential '{}' is named by the platform setting {}",
                before.name,
                keys.join(", ")
            ),
            meta,
        }
        .into());
    }
    sqlx::query("DELETE FROM platform_credential WHERE id = $1")
        .bind(uuid)
        .execute(tx.conn())
        .await?;
    let details = PlatformCredentialDeleted {
        credential_type: before.credential_type.clone(),
    };
    let pending = vec![
        audit(
            &state,
            &mut tx,
            &caller,
            &request_id,
            "platform-credential.deleted",
            (uuid, before.name.as_str()),
            &details,
        )
        .await?,
    ];
    state
        .emitter
        .outbox()
        .commit_platform(tx, pending)
        .await
        .map_err(|e| ApiError::internal(&e))?;
    let mut response = axum::response::IntoResponse::into_response(StatusCode::NO_CONTENT);
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    Ok(response)
}

type TestTuple = (Uuid, Uuid, String, String, Option<i32>, i32, i64, Option<Uuid>);

/// The columns of a [`TestTuple`].
macro_rules! test_columns {
    () => {
        "id, credential_id, status, code, http_status, duration_ms, \
         (EXTRACT(EPOCH FROM tested_at) * 1000000)::bigint, tested_by_id"
    };
}

fn test_resource(row: &TestTuple, links: &LinkBuilder) -> Value {
    let (id, credential, status, code, http_status, duration_ms, tested_at, tested_by) = row;
    let id = id.to_string();
    json!({
        "type": PLATFORM_CREDENTIAL_TESTS,
        "id": id,
        "attributes": {
            "status": status,
            "code": code,
            "httpStatus": http_status,
            "durationMs": duration_ms,
            "testedAt": instant(Some(*tested_at)),
            "testedBy": tested_by.map(|u| u.to_string()),
        },
        "relationships": {
            "credential": { "data": { "type": PLATFORM_CREDENTIALS, "id": credential.to_string() } },
        },
        "links": { "self": links.path(&["admin", PLATFORM_CREDENTIAL_TESTS, &id]) },
    })
}

/// `GET /{slug}/api/admin/platform-credential-tests`: newest first, `filter[credential]`.
pub async fn list_tests(
    State(state): State<VaultState>,
    head: RequestHead,
    Path(slug): Path<String>,
    query: QueryParams,
) -> Result<Response, ApiError> {
    let mut credential = None;
    for (filter, value) in query.filters() {
        match filter {
            "[credential]" | "[credential][eq]" => {
                credential = Some(Uuid::try_parse(value).map_err(|_| {
                    ApiError::from(
                        kn_jsonapi::ErrorObject::new(
                            StatusCode::BAD_REQUEST,
                            kn_jsonapi::INVALID_QUERY,
                            "filter[credential] must be a UUID",
                        )
                        .with_source(kn_jsonapi::Source::Parameter(format!("filter{filter}"))),
                    )
                })?);
            }
            _ => return Err(only_filter("credential", filter)),
        }
    }
    admin(&state, &head).await?;
    let platform = state.settings.platform();
    let page = core_authz::api::page(
        &query,
        platform.u64_or(core_authz::api::PAGE_SIZE_DEFAULT, 20),
        platform.u64_or(core_authz::api::PAGE_SIZE_MAX, 200),
    );
    let offset = page.number.saturating_sub(1).saturating_mul(page.size);
    let mut tx = state.db.begin_platform(TX).await?;
    let total: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM platform_credential_test WHERE $1::uuid IS NULL OR credential_id = $1",
    )
    .bind(credential)
    .fetch_one(tx.conn())
    .await?;
    let rows: Vec<TestTuple> = sqlx::query_as(concat!(
        "SELECT ",
        test_columns!(),
        " FROM platform_credential_test WHERE $1::uuid IS NULL OR credential_id = $1 \
         ORDER BY tested_at DESC, id DESC LIMIT $2 OFFSET $3"
    ))
    .bind(credential)
    .bind(i64::try_from(page.size).unwrap_or(i64::MAX))
    .bind(i64::try_from(offset).unwrap_or(i64::MAX))
    .fetch_all(tx.conn())
    .await?;
    tx.commit().await?;
    let links = LinkBuilder::new(&slug);
    let data = rows.iter().map(|row| test_resource(row, &links)).collect();
    Ok(paged(
        &links,
        PLATFORM_CREDENTIAL_TESTS,
        &query,
        &page,
        u64::try_from(total).unwrap_or(0),
        data,
    ))
}

async fn find_test(tx: &mut PlatformTx<'_>, id: Uuid) -> Result<Option<TestTuple>, sqlx::Error> {
    sqlx::query_as(concat!(
        "SELECT ",
        test_columns!(),
        " FROM platform_credential_test WHERE id = $1"
    ))
    .bind(id)
    .fetch_optional(tx.conn())
    .await
}

fn test_not_found(id: &str) -> ApiError {
    ApiError::not_found(format!("Platform credential test '{id}' not found"))
}

/// `GET /{slug}/api/admin/platform-credential-tests/{id}`.
pub async fn get_test(
    State(state): State<VaultState>,
    head: RequestHead,
    Path((slug, id)): Path<(String, String)>,
) -> Result<Response, ApiError> {
    admin(&state, &head).await?;
    let uuid = Uuid::try_parse(&id).map_err(|_| test_not_found(&id))?;
    let mut tx = state.db.begin_platform(TX).await?;
    let row = find_test(&mut tx, uuid).await?.ok_or_else(|| test_not_found(&id))?;
    tx.commit().await?;
    Ok(document(
        StatusCode::OK,
        json!({ "data": test_resource(&row, &LinkBuilder::new(&slug)) }),
    ))
}

/// `POST /{slug}/api/admin/platform-credential-tests`: [`credential_test`]'s three steps on the
/// platform tables, under the platform's budget.
pub async fn create_test(
    State(state): State<VaultState>,
    request_id: RequestId,
    head: RequestHead,
    Path(slug): Path<String>,
    bytes: Bytes,
) -> Result<Response, ApiError> {
    let caller = admin(&state, &head).await?;
    let credential = credential_test::parse(&bytes, PLATFORM_CREDENTIAL_TESTS, PLATFORM_CREDENTIALS, |id| {
        Uuid::try_parse(id).ok()
    })
    .map_err(ApiError::from)?;
    let mut tx = state.db.begin_platform(TX).await?;
    let stored = find(&mut tx, credential, false)
        .await?
        .ok_or_else(|| not_found(&credential.to_string()))?;
    let kind = state
        .types
        .get(&stored.credential_type)
        .cloned()
        .ok_or_else(|| ApiError::internal(&"a platform credential's type is not in the catalog"))?;
    if !kind.testable() {
        return Err(ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            credential_test::NOT_TESTABLE,
            credential_test::not_testable_detail(kind.key()),
        ));
    }
    let platform = state.settings.platform();
    let min_interval = platform.u64_or(credential_test::MIN_INTERVAL, 10);
    let max = platform.u64_or(credential_test::MAX_PER_MINUTE, 30).max(1);
    let keep = platform.u64_or(credential_test::KEEP, 20).max(1);
    let mut owner = Tx::Platform(&mut tx);
    if let Err(seconds) = store::start_test(&mut owner, credential, min_interval).await? {
        return Err(credential_test::too_soon(seconds).into());
    }
    if let Err(seconds) = store::take_budget(&mut owner, max).await? {
        return Err(credential_test::too_soon(seconds).into());
    }
    let envelope = store::envelope(&mut owner, credential).await?;
    let prepared = match kind.binding_digest(&stored.properties) {
        Some(binding) => {
            let slot = Slot {
                scope: VaultScope::Platform,
                credential,
                credential_type: kind.key(),
                binding,
            };
            credential_test::prepare(&state.keys, &slot, envelope).await
        }
        None => Prepared::Done(Outcome::of(if envelope.is_some() {
            "SECRET_UNAVAILABLE"
        } else {
            "SECRET_MISSING"
        })),
    };
    tx.commit().await?;
    let (outcome, duration_ms) = credential_test::call(
        &state.runner,
        &kind,
        super::native::TestScope::Platform,
        &stored.properties,
        prepared,
    )
    .await
    .map_err(|_| ApiError::from(credential_test::unavailable()))?;
    let mut tx = state.db.begin_platform(TX).await?;
    let row = TestRow {
        id: Uuid::now_v7(),
        credential,
        status: outcome.status(),
        code: outcome.code,
        http_status: outcome.http_status,
        duration_ms,
        tested_by: None,
    };
    if !store::record_test(&mut Tx::Platform(&mut tx), &row, keep).await? {
        return Err(not_found(&credential.to_string()));
    }
    let details = PlatformCredentialTested {
        status: row.status.to_owned(),
        code: row.code.to_owned(),
    };
    let pending = vec![
        audit(
            &state,
            &mut tx,
            &caller,
            &request_id,
            "platform-credential.tested",
            (credential, stored.name.as_str()),
            &details,
        )
        .await?,
    ];
    let written = find_test(&mut tx, row.id)
        .await?
        .ok_or_else(|| ApiError::internal(&"a recorded credential test is missing"))?;
    state
        .emitter
        .outbox()
        .commit_platform(tx, pending)
        .await
        .map_err(|e| ApiError::internal(&e))?;
    let response = core_authz::error::created(json!({ "data": test_resource(&written, &LinkBuilder::new(&slug)) }));
    Ok(with_no_store(response, true))
}
