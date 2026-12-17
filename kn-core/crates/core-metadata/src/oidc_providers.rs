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
//! Kn-dev spec p5/07 adds `provisioning` (`oidc-provider-provisioning.v1`): its shape;
//! `emailDomains` when `create` is true (`OIDC_PROVIDER_PROVISIONING_DOMAINS`); every profile a rule
//! or the default names is assignable: not a service, delegation or guest profile
//! (`OIDC_PROVIDER_PROFILE_NOT_ASSIGNABLE`; a profile that does not exist is the reference guard's
//! `reference`, and G2 keeps a named one from being deleted). `emailDomains` is sorted on write.
//!
//! Kn-dev spec p9/09 R12, R14 add the node binding ([`crate::node_bound`]: `orgNodeIsRoot`, the
//! name unique across node-bound and tenant-wide rows) and the provisioning ceiling: a node-bound
//! provider that provisions names `provisioning.ceiling` (`OIDC_PROVIDER_CEILING_REQUIRED`), never
//! `emailDomains` (`notApplicable`: its subtree's `ACTIVE` email domains are the one list), and
//! every profile its rules or default name passes spec p9/07 R6 with the ceiling as the granting
//! profile ([`crate::ceiling::judge`]; `OIDC_PROVIDER_PROFILE_ABOVE_CEILING` at the rule's
//! pointer, `meta.reason` the first failure). A tenant-wide provider names no ceiling
//! (`notApplicable`).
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

/// The `$id` of the `provisioning` schema (kn-dev spec p5/07).
pub const PROVISIONING_SCHEMA_ID: &str =
    "https://schemas.kelta.io/kn-protocol/schemas/identity/oidc-provider-provisioning.v1.schema.json";

/// `400`: `provisioning.create` is true and `emailDomains` is absent (kn-dev spec p5/07).
pub const PROVISIONING_DOMAINS: &str = "OIDC_PROVIDER_PROVISIONING_DOMAINS";
/// `400`: a rule or the default names a service, delegation or guest profile (kn-dev spec p5/07).
pub const PROFILE_NOT_ASSIGNABLE: &str = "OIDC_PROVIDER_PROFILE_NOT_ASSIGNABLE";

/// The credential type a provider's credential must have (kn-identity's package).
pub const CREDENTIAL_TYPE: &str = "oidc-client";

/// Kn-dev spec p9/09 R14: a node-bound provider that provisions names its ceiling.
pub const CEILING_REQUIRED: &str = "OIDC_PROVIDER_CEILING_REQUIRED";
/// Kn-dev spec p9/09 R14: a rule names a profile the ceiling may not grant.
pub const PROFILE_ABOVE_CEILING: &str = "OIDC_PROVIDER_PROFILE_ABOVE_CEILING";
/// A member that applies only to a node-bound (`ceiling`) or tenant-wide (`emailDomains`) provider.
pub const NOT_APPLICABLE: &str = "notApplicable";

/// Kn-dev spec p10/14 R1: `activatePending` needs `linkRule: verified-email`.
pub const ACTIVATE_NEEDS_VERIFIED_EMAIL: &str = "OIDC_PROVIDER_ACTIVATE_NEEDS_VERIFIED_EMAIL";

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
    // Kn-dev spec p10/14 R1: a confirm-by-password link cannot prove an account with no password.
    if record.get("activatePending") == Some(&Value::Bool(true))
        && record.get("linkRule").and_then(Value::as_str) != Some("verified-email")
    {
        errors.push(FieldError::new(
            "activatePending",
            ACTIVATE_NEEDS_VERIFIED_EMAIL,
            "A provider that activates invited users links by verified email".to_owned(),
        ));
    }
    // Kn-dev spec p10/14 R15: 0-5 unique strings of 1-255 characters.
    if let Some(values) = record.get("acrValues").filter(|v| !v.is_null()) {
        let ok = values.as_array().is_some_and(|list| {
            list.len() <= 5
                && list
                    .iter()
                    .all(|v| v.as_str().is_some_and(|s| (1..=255).contains(&s.chars().count())))
                && list.iter().enumerate().all(|(i, v)| !list[..i].contains(v))
        });
        if !ok {
            errors.push(FieldError::new(
                "acrValues",
                "schema",
                "acrValues holds at most 5 unique strings of 1-255 characters".to_owned(),
            ));
        }
    }
    if let Some(provisioning) = record.get("provisioning").filter(|v| !v.is_null()) {
        let shape = crate::theme::shape("provisioning", PROVISIONING_SCHEMA_ID, provisioning);
        let bound = crate::node_bound::node_of(record).is_some();
        if shape.is_empty() {
            errors.extend(node_problems(bound, provisioning));
        }
        if shape.is_empty()
            && !bound
            && provisioning.get("create") == Some(&Value::Bool(true))
            && provisioning.get("emailDomains").is_none()
        {
            errors.push(FieldError::new(
                "provisioning/emailDomains",
                PROVISIONING_DOMAINS,
                "A provider that creates users names the email domains it creates them for".to_owned(),
            ));
        }
        errors.extend(shape);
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

/// Kn-dev spec p9/09 R14: a node-bound provider's provisioning names a ceiling and no
/// `emailDomains`; a tenant-wide one names no ceiling.
pub fn node_problems(bound: bool, provisioning: &Value) -> Vec<FieldError> {
    let has = |member: &str| provisioning.get(member).is_some_and(|v| !v.is_null());
    let mut errors = Vec::new();
    // Kn-dev spec p10/14 R5, R7: `placement` is refused on a node-bound provider; a tenant-wide
    // provider whose placement is not the root names a ceiling.
    let placed = placed(provisioning);
    if bound && has("placement") {
        errors.push(FieldError::new(
            "provisioning/placement",
            NOT_APPLICABLE,
            "A node-bound provider places its users by its node's email domains",
        ));
    }
    if !bound && placed {
        if !has("ceiling") {
            errors.push(FieldError::new(
                "provisioning/ceiling",
                CEILING_REQUIRED,
                "A provider that places users from claims or email domains names the profile ceiling of its users",
            ));
        }
        return errors;
    }
    if bound {
        if has("emailDomains") {
            errors.push(FieldError::new(
                "provisioning/emailDomains",
                NOT_APPLICABLE,
                "A node-bound provider speaks for its node's verified email domains, never a list",
            ));
        }
        if !has("ceiling") {
            errors.push(FieldError::new(
                "provisioning/ceiling",
                CEILING_REQUIRED,
                "A node-bound provider that provisions names the profile ceiling of its users",
            ));
        }
    } else if has("ceiling") {
        errors.push(FieldError::new(
            "provisioning/ceiling",
            NOT_APPLICABLE,
            "Only a node-bound provider names a ceiling",
        ));
    }
    errors
}

/// Kn-dev spec p10/14 R5: whether `provisioning.placement.by` is `emailDomain` or `claim`.
pub fn placed(provisioning: &Value) -> bool {
    matches!(
        provisioning
            .get("placement")
            .and_then(|p| p.get("by"))
            .and_then(Value::as_str),
        Some("emailDomain" | "claim")
    )
}

/// Kn-dev spec p9/09 R14: each named profile (pointer, facts) the ceiling may not grant, as
/// `OIDC_PROVIDER_PROFILE_ABOVE_CEILING` at its pointer with `meta.reason` (spec p9/07 R6: the
/// first of `not-listed`, `exceeds-permissions`, `exceeds-ceiling`). A name that is no profile
/// is left to the reference guard.
pub fn ceiling_problems(
    ceiling: &crate::ceiling::ProfileFacts,
    named: &[(String, Option<crate::ceiling::ProfileFacts>)],
) -> Vec<FieldError> {
    named
        .iter()
        .filter_map(|(at, target)| {
            let refused = crate::ceiling::judge(ceiling, target.as_ref()?)?;
            Some(
                FieldError::new(
                    at,
                    PROFILE_ABOVE_CEILING,
                    "A provisioning rule names a profile above the provider's ceiling",
                )
                .with_meta(refused.meta()),
            )
        })
        .collect()
}

/// R14 in the write's transaction: the ceiling and every profile `provisioning` names, read by
/// name, then [`ceiling_problems`]. Nothing when the ceiling names no profile (the reference
/// guard's `reference`).
async fn above_ceiling(tx: &mut Tx<'_, '_>, provisioning: &Value) -> Result<Vec<FieldError>, WriteError> {
    let Tx::Tenant(t) = tx else {
        return Ok(Vec::new());
    };
    let Some(name) = provisioning.get("ceiling").and_then(Value::as_str) else {
        return Ok(Vec::new());
    };
    let database = |e: sqlx::Error| WriteError::Database(e);
    let Some(ceiling) = crate::ceiling::profile_facts_named(t, name).await.map_err(database)? else {
        return Ok(Vec::new());
    };
    let mut named = Vec::new();
    for (at, profile) in provisioning_profiles(provisioning) {
        let facts = crate::ceiling::profile_facts_named(t, &profile)
            .await
            .map_err(database)?;
        named.push((at, facts));
    }
    Ok(ceiling_problems(&ceiling, &named))
}

/// The profiles `provisioning` names, each with its pointer below the field: every rule's
/// `profile/rules/<i>/profile`, then `profile/default` when it is a name.
pub fn provisioning_profiles(provisioning: &Value) -> Vec<(String, String)> {
    let mut named = Vec::new();
    let profile = provisioning.get("profile");
    let rules = profile.and_then(|p| p.get("rules")).and_then(Value::as_array);
    for (i, rule) in rules.into_iter().flatten().enumerate() {
        if let Some(name) = rule.get("profile").and_then(Value::as_str) {
            named.push((format!("provisioning/profile/rules/{i}/profile"), name.to_owned()));
        }
    }
    if let Some(name) = profile.and_then(|p| p.get("default")).and_then(Value::as_str) {
        named.push(("provisioning/profile/default".to_owned(), name.to_owned()));
    }
    named
}

/// The names among `names` of profiles a provisioned user cannot hold: a service or delegation
/// profile (spec p4/02 C14, p5/01) or the guest profile (spec p2/25).
async fn not_assignable(tx: &mut Tx<'_, '_>, names: Vec<String>) -> Result<Vec<String>, WriteError> {
    let Some(tenant) = tx.tenant() else {
        return Ok(Vec::new());
    };
    if names.is_empty() {
        return Ok(Vec::new());
    }
    let found: Vec<String> = on_conn!(tx, |conn| {
        sqlx::query_scalar(
            "SELECT name FROM profile WHERE tenant_id = $1 AND name = ANY($2) \
             AND (service_principal OR delegation OR (name = 'Guest' AND is_system IS TRUE))",
        )
        .bind(tenant.as_uuid())
        .bind(&names)
        .fetch_all(conn)
        .await?
    });
    Ok(found)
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
            .defaults(
                COLLECTION,
                crate::node_bound::NAME_CONFLICT,
                Arc::new(crate::node_bound::NameConflict(crate::node_bound::Table::Providers)),
            )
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
        // Kn-dev spec p5/07: the email domains are a set, sorted on write.
        if let Some(domains) = body
            .get_mut("provisioning")
            .and_then(|p| p.get_mut("emailDomains"))
            .and_then(Value::as_array_mut)
            && domains.iter().all(Value::is_string)
        {
            domains.sort_by(|a, b| a.as_str().cmp(&b.as_str()));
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
            // Kn-dev spec p9/09 R12: never the root; the name unique across node-bound rows.
            if let Some(root) = crate::node_bound::root_problem(tx, after) {
                return Ok(vec![root]);
            }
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
            let provisioning = after.get("provisioning").filter(|v| !v.is_null());
            let changed = before.is_none_or(|b| b.get("provisioning") != after.get("provisioning"));
            if errors.is_empty()
                && changed
                && let Some(provisioning) = provisioning
            {
                let named = provisioning_profiles(provisioning);
                let refused = not_assignable(tx, named.iter().map(|(_, n)| n.clone()).collect()).await?;
                for (at, name) in named.iter().filter(|(_, n)| refused.contains(n)) {
                    errors.push(FieldError::new(
                        at,
                        PROFILE_NOT_ASSIGNABLE,
                        format!("The profile '{name}' is a service, delegation or guest profile"),
                    ));
                }
                // Kn-dev spec p9/09 R14: a node-bound provider's rules stay under its ceiling.
                // Kn-dev spec p10/14 R7: a placed tenant-wide provider's rules are judged the same.
                if errors.is_empty() && (crate::node_bound::node_of(after).is_some() || placed(provisioning)) {
                    errors.extend(above_ceiling(tx, provisioning).await?);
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
            &[
                "issuer",
                "clientId",
                "credential",
                "scopes",
                "provisioning",
                "orgNodeId",
            ],
        )
    }
}

#[cfg(test)]
mod tests;
