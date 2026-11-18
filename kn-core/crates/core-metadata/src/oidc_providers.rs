//! The rules of `oidc-providers` (kn-dev spec p5/06 → The config type `oidc-providers`): a
//! tenant's external OpenID Providers. A security path (`.github/security-paths.yaml`).
//!
//! The hook `oidc-provider-rules`:
//!
//! - **normalizes**: `scopes` is a set, sorted on write; an `issuer` change (as written, byte for
//!   byte) clears the discovered endpoints, `discoveredAt` and `idTokenSigningAlgs` and sets
//!   `discoveryStatus` `pending`, so the provider is not ready until a discovery of the new issuer
//!   succeeds (C4). kn-core's federation effect enqueues that discovery in the same transaction.
//! - **validates**: `issuer` is a WHATWG URL with scheme `https`, a host and no userinfo, query or
//!   fragment (`OIDC_PROVIDER_ISSUER_INVALID`); `clientId` holds no control character
//!   (`OIDC_PROVIDER_CLIENT_ID_INVALID`); `scopes` against `oidc-provider-scopes.v1`, holding
//!   `openid` (`OIDC_PROVIDER_SCOPE_OPENID`); the credential the row names is of type
//!   `oidc-client` (`OIDC_PROVIDER_CREDENTIAL_TYPE`; a credential that does not exist is the
//!   reference guard's `reference`); and no other provider of the tenant has the same `issuer`
//!   (`409 OIDC_PROVIDER_DUPLICATE_ISSUER`, `meta.existing`).
//!
//! The discovered fields are system-maintained: only the platform writer `OIDC_DISCOVERY` writes them
//! (the pipeline's maintained-field check refuses them from any other writer).

use std::sync::Arc;

use core_model::Collection;
use futures::FutureExt as _;
use futures::future::BoxFuture;
use serde_json::{Map, Value, json};
use uuid::Uuid;

use crate::error::{FieldError, WriteError};
use crate::hooks::{HookContext, HooksBuilder, NormalizeHook, StoredRead, Trigger, ValidatorHook};
use crate::store::{Record, Tx, on_conn};

/// The collection.
pub const COLLECTION: &str = "oidc-providers";

/// The hook name in the binding snapshot.
pub const NAME: &str = "oidc-provider-rules";

/// The `$id` of the `scopes` schema.
pub const SCOPES_SCHEMA_ID: &str =
    "https://schemas.kelta.io/kn-protocol/schemas/identity/oidc-provider-scopes.v1.schema.json";

/// The credential type a provider's credential must have (kn-identity's package).
pub const CREDENTIAL_TYPE: &str = "oidc-client";

/// `400`: the issuer is not an https URL with a host and no userinfo, query or fragment.
pub const ISSUER_INVALID: &str = "OIDC_PROVIDER_ISSUER_INVALID";
/// `400`: the client id holds a control character.
pub const CLIENT_ID_INVALID: &str = "OIDC_PROVIDER_CLIENT_ID_INVALID";
/// `400`: the scopes do not hold `openid`.
pub const SCOPE_OPENID: &str = "OIDC_PROVIDER_SCOPE_OPENID";
/// `400`: the named credential is not of type `oidc-client`.
pub const CREDENTIAL_TYPE_CODE: &str = "OIDC_PROVIDER_CREDENTIAL_TYPE";
/// `409`: another provider of the tenant has this issuer.
pub const DUPLICATE_ISSUER: &str = "OIDC_PROVIDER_DUPLICATE_ISSUER";

/// The discovered fields an issuer change clears (C4), besides `discoveryStatus`.
pub const DISCOVERED: &[&str] = &[
    "discoveredAt",
    "authorizationEndpoint",
    "tokenEndpoint",
    "jwksUri",
    "tokenEndpointAuthMethod",
    "idTokenSigningAlgs",
];

/// Whether `issuer` is a provider issuer: a WHATWG URL with scheme `https`, a host, no userinfo,
/// no query and no fragment (an empty `?` or `#` included), written with `https://` and its host
/// (no backslash). Stored as written, never normalized.
pub fn issuer_ok(issuer: &str) -> bool {
    if issuer.contains(['?', '#', '\\']) || issuer.chars().any(char::is_control) {
        return false;
    }
    // The authority as written: WHATWG would read `https:///host` or `https:host` as `host`, so
    // the text would not be the URL the provider's `iss` is compared with.
    let Some(rest) = issuer.strip_prefix("https://") else {
        return false;
    };
    if rest.starts_with('/') {
        return false;
    }
    let Ok(url) = url::Url::parse(issuer) else {
        return false;
    };
    url.scheme() == "https"
        && url.host_str().is_some_and(|h| !h.is_empty())
        && url.username().is_empty()
        && url.password().is_none()
        && url.query().is_none()
        && url.fragment().is_none()
}

/// The field problems of `record` (the merged row) that read nothing stored.
pub fn problems(record: &Record) -> Vec<FieldError> {
    let mut errors = Vec::new();
    if let Some(issuer) = record.get("issuer").and_then(Value::as_str)
        && !issuer_ok(issuer)
    {
        errors.push(FieldError::new(
            "issuer",
            ISSUER_INVALID,
            "The issuer is an https URL with a host and no userinfo, query or fragment".to_owned(),
        ));
    }
    if let Some(client_id) = record.get("clientId").and_then(Value::as_str)
        && client_id.chars().any(char::is_control)
    {
        errors.push(FieldError::new(
            "clientId",
            CLIENT_ID_INVALID,
            "The client id holds no control character".to_owned(),
        ));
    }
    if let Some(scopes) = record.get("scopes").filter(|v| !v.is_null()) {
        let shape = crate::theme::shape("scopes", SCOPES_SCHEMA_ID, scopes);
        if shape.is_empty() {
            let openid = scopes
                .as_array()
                .is_some_and(|list| list.iter().any(|s| s.as_str() == Some("openid")));
            if !openid {
                errors.push(FieldError::new(
                    "scopes",
                    SCOPE_OPENID,
                    "The scopes hold openid".to_owned(),
                ));
            }
        }
        errors.extend(shape);
    }
    errors
}

/// Whether a write changes the issuer: an update whose body names an issuer other than the
/// stored one, byte for byte. A create is not a change (its discovery is enqueued anyway).
pub fn issuer_changed(before: Option<&Record>, body: &Record) -> bool {
    match (before, body.get("issuer")) {
        (Some(before), Some(issuer)) => before.get("issuer") != Some(issuer),
        _ => false,
    }
}

/// The type of the tenant credential named `name`, if it exists.
async fn credential_type(tx: &mut Tx<'_, '_>, name: &str) -> Result<Option<String>, WriteError> {
    let Some(tenant) = tx.tenant() else {
        return Ok(None);
    };
    let name = name.to_owned();
    let found: Option<String> = on_conn!(tx, |conn| {
        sqlx::query_scalar("SELECT credential_type FROM credential WHERE tenant_id = $1 AND name = $2")
            .bind(tenant.as_uuid())
            .bind(&name)
            .fetch_optional(conn)
            .await?
    });
    Ok(found)
}

/// The name of another provider of the tenant whose issuer is `issuer`, if any.
async fn same_issuer(tx: &mut Tx<'_, '_>, issuer: &str, own: Option<Uuid>) -> Result<Option<String>, WriteError> {
    let Some(tenant) = tx.tenant() else {
        return Ok(None);
    };
    let issuer = issuer.to_owned();
    let found: Option<String> = on_conn!(tx, |conn| {
        sqlx::query_scalar(
            "SELECT name FROM oidc_provider WHERE tenant_id = $1 AND issuer = $2 \
             AND ($3::uuid IS NULL OR id <> $3) ORDER BY name LIMIT 1",
        )
        .bind(tenant.as_uuid())
        .bind(&issuer)
        .bind(own)
        .fetch_optional(conn)
        .await?
    });
    Ok(found)
}

/// The `oidc-providers` validator and normalizer.
#[derive(Debug, Default)]
pub struct Rules;

impl Rules {
    /// Binds the rules on `oidc-providers`.
    pub fn bind(builder: HooksBuilder) -> HooksBuilder {
        builder
            .normalize(COLLECTION, NAME, Arc::new(Self))
            .validator(COLLECTION, NAME, Arc::new(Self))
    }
}

impl NormalizeHook for Rules {
    fn normalize<'a>(
        &'a self,
        _context: HookContext<'a>,
        before: Option<&'a Record>,
        body: &'a mut Record,
    ) -> Result<(), WriteError> {
        if let Some(scopes) = body.get_mut("scopes").and_then(Value::as_array_mut)
            && scopes.iter().all(Value::is_string)
        {
            scopes.sort_by(|a, b| a.as_str().cmp(&b.as_str()));
        }
        // C4: a new issuer is not ready until its own discovery succeeds, so no sign-in can reach
        // it with the old endpoints (and the credential's binding no longer matches, C3).
        if issuer_changed(before, body) {
            for field in DISCOVERED {
                body.insert((*field).to_owned(), Value::Null);
            }
            body.insert("discoveryStatus".to_owned(), json!("pending"));
            body.insert("discoveryError".to_owned(), Value::Null);
        }
        Ok(())
    }

    fn reads(&self, _collection: &Collection) -> Vec<StoredRead> {
        // An update compares the issuer sent with the stored one.
        StoredRead::each(&Trigger::AnyUpdate, COLLECTION, &["issuer"])
    }
}

impl ValidatorHook for Rules {
    fn validate<'a>(
        &'a self,
        _context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        before: Option<&'a Record>,
        after: &'a Record,
    ) -> BoxFuture<'a, Result<Vec<FieldError>, WriteError>> {
        async move {
            let mut errors = problems(after);
            if let Some(name) = after.get("credential").and_then(Value::as_str) {
                let changed = before.is_none_or(|b| b.get("credential") != after.get("credential"));
                if changed
                    && let Some(kind) = credential_type(tx, name).await?
                    && kind != CREDENTIAL_TYPE
                {
                    errors.push(FieldError::new(
                        "credential",
                        CREDENTIAL_TYPE_CODE,
                        format!("The credential '{name}' is of type {kind}, not {CREDENTIAL_TYPE}"),
                    ));
                }
            }
            if !errors.is_empty() {
                return Ok(errors);
            }
            let keyed = before.is_none_or(|b| b.get("issuer") != after.get("issuer"));
            if keyed && let Some(issuer) = after.get("issuer").and_then(Value::as_str) {
                let own = after
                    .get("id")
                    .and_then(Value::as_str)
                    .and_then(|id| Uuid::parse_str(id).ok());
                if let Some(name) = same_issuer(tx, issuer, own).await? {
                    return Err(WriteError::Conflict {
                        code: DUPLICATE_ISSUER,
                        detail: format!("The OIDC provider '{name}' already has this issuer"),
                        meta: Map::from_iter([("existing".to_owned(), json!(name))]),
                    });
                }
            }
            Ok(errors)
        }
        .boxed()
    }

    fn reads(&self, _collection: &Collection) -> Vec<StoredRead> {
        // An update checks the merged row: the issuer, the client id, the credential and scopes.
        StoredRead::each(
            &Trigger::AnyUpdate,
            COLLECTION,
            &["issuer", "clientId", "credential", "scopes"],
        )
    }
}

#[cfg(test)]
mod tests;
