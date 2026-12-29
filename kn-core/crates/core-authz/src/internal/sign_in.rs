//! `GET /internal/identity/sign-in/{tenantId}?locales=…` (kn-dev spec p5/02 → Sign-in data, C7,
//! C9, C15, C16; kn-protocol `openapi/internal/identity-sign-in.yaml`, schema
//! `schemas/internal/sign-in-data.v1`, v1.1 since kn-dev spec p5/06, v1.2 since p5/07: the provider's `provisioning`, v1.3 since p5/10: the kind `magic-link`, sent like any method): what kn-identity reads for
//! one tenant page render.
//!
//! Behind `KN_INTERNAL_TOKEN`; read in one `TenantTx` of the tenant; `Cache-Control: no-store`;
//! nothing is cached here or in kn-identity (rule 3). The answer holds the enabled `auth-methods`
//! rows (by `position`, then `name`), the tenant-scope theme with its logo URLs filtered by the
//! effective `edge.image-origins`, and only kn-identity's packaged keys (`module.kn-identity.*`)
//! plus the label rows of the methods sent, each key in the first requested locale that has a row
//! (exact tag, then its language), else `en`; a plural map as its `other`. The answer is capped at
//! [`MAX_ANSWER`] bytes: a key that does not fit is left out (kn-identity fills it from its
//! embedded copy) and logged. A tenant with no `auth-methods` row at all answers `seeded: false`
//! and logs `ERROR` `auth-methods.unseeded`.
//!
//! v1.6 (kn-dev spec p9/09 R12, R15, R20–R23, R34): every method carries its row's `id` and its
//! `orgNodeId` (null tenant-wide); a node-bound provider's method carries the `ACTIVE` email
//! domains at its node or below (`oidc.emailDomains`). The answer carries `discoveryPath` (the
//! `discoveryNode` parameter's path, nearest first, the root last; `[root]` for none or a node
//! that is not the tenant's), `homeRealmForm` and, for the `homeRealmDomain` parameter,
//! `homeRealm`. Which node-bound methods a page offers is kn-identity's (R20): core sends every
//! enabled, ready method.

use std::collections::{BTreeMap, BTreeSet};

use axum::extract::{Path, RawQuery, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use core_metadata::ui_messages::{self, AUTH_METHOD_LABEL_PREFIX, IDENTITY_PREFIX};
use kn_db::TenantTx;
use kn_service::is_internal_caller;
use serde_json::{Map, Value, json};

use super::template_variants::{self, Theme};
use super::{InternalState, named, tenant_id, uuid};
use crate::error::{ApiError, json};

/// The route.
pub const PATH: &str = "/internal/identity/sign-in/{tenantId}";

/// The most locales one read takes.
pub const MAX_LOCALES: usize = 8;

/// The largest answer, in bytes of its JSON.
pub const MAX_ANSWER: usize = 256 * 1024;

/// The most methods one answer lists (the schema's `maxItems`).
pub const MAX_METHODS: i64 = 100;

/// The `404` body of a tenant that is not `ACTIVE` (or does not exist).
pub fn not_active() -> Response {
    let mut response = json(StatusCode::NOT_FOUND, json!({"reason": "tenant-not-active"}));
    no_store(&mut response);
    response
}

fn no_store(response: &mut Response) {
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
}

/// The requested locales: absent or empty is `["en"]`; otherwise 1 to [`MAX_LOCALES`] distinct
/// comma-separated tags, each lower case and of the `ui-messages` locale pattern. `None`: a list
/// core cannot read (`400`).
pub fn locales(query: Option<&str>) -> Option<Vec<String>> {
    Some(query_of(query)?.0)
}

/// The requested locales ([`locales`]) and the optional `orgNode` (kn-dev spec p9/08 R14).
pub fn query_of(query: Option<&str>) -> Option<(Vec<String>, Option<uuid::Uuid>)> {
    let read = sign_in_query(query)?;
    Some((read.locales, read.org_node))
}

/// The longest sign-in data query, in bytes (v1.6 adds two parameters).
pub const MAX_QUERY: usize = 1024;

/// The longest `homeRealmDomain` (a host's length); longer is a miss, never a `400`.
pub const MAX_HOME_REALM_DOMAIN: usize = 253;

/// The sign-in data route's parameters.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SignInQuery {
    /// The requested locales ([`locales`]).
    pub locales: Vec<String>,
    /// The branding node (kn-dev spec p9/08 R14): never chooses methods.
    pub org_node: Option<uuid::Uuid>,
    /// Kn-dev spec p9/09 R20: the page's discovery node, from a trusted input only.
    pub discovery_node: Option<uuid::Uuid>,
    /// Kn-dev spec p9/09 R21, R22: the mail domain to discover, lower-cased; `None` when absent.
    /// A value that is not a host is kept and simply matches nothing.
    pub home_realm_domain: Option<String>,
}

/// The sign-in data query: `locales`, `orgNode`, `discoveryNode` and `homeRealmDomain`, each at
/// most once, at most [`MAX_QUERY`] bytes; a node that is not a UUID, a repeated or an unknown
/// parameter is `None` (`400`).
pub fn sign_in_query(query: Option<&str>) -> Option<SignInQuery> {
    let query = query.unwrap_or_default();
    if query.len() > MAX_QUERY {
        return None;
    }
    let mut locales = None;
    let mut read = SignInQuery::default();
    let mut seen = BTreeSet::new();
    for (name, given) in url::form_urlencoded::parse(query.as_bytes()) {
        if !seen.insert(name.clone().into_owned()) {
            return None;
        }
        match name.as_ref() {
            "locales" => locales = Some(given.into_owned()),
            "orgNode" => read.org_node = Some(given.parse::<uuid::Uuid>().ok()?),
            "discoveryNode" => read.discovery_node = Some(given.parse::<uuid::Uuid>().ok()?),
            "homeRealmDomain" => read.home_realm_domain = Some(given.to_ascii_lowercase()),
            _ => return None,
        }
    }
    read.locales = tags_of(&locales.unwrap_or_default())?;
    Some(read)
}

fn tags_of(raw: &str) -> Option<Vec<String>> {
    if raw.is_empty() {
        return Some(vec![ui_messages::FALLBACK_LOCALE.to_owned()]);
    }
    let mut tags: Vec<String> = Vec::new();
    for tag in raw.split(',') {
        if !is_locale(tag) || tags.iter().any(|t| t == tag) {
            return None;
        }
        tags.push(tag.to_owned());
    }
    (tags.len() <= MAX_LOCALES).then_some(tags)
}

/// A query of one `list` parameter (required when `required`) and an optional `orgNode` UUID
/// (kn-dev spec p9/08 R14, R18), each at most once, at most 512 bytes; any other parameter is
/// `None` (`400`). An `orgNode` that names no node is still read: the route answers the root.
pub fn node_query(query: &str, list: &str, required: bool) -> Option<(String, Option<uuid::Uuid>)> {
    if query.len() > 512 {
        return None;
    }
    let mut value = None;
    let mut node = None;
    for (name, given) in url::form_urlencoded::parse(query.as_bytes()) {
        if name == list && value.is_none() {
            value = Some(given.into_owned());
        } else if name == "orgNode" && node.is_none() {
            node = Some(given.parse::<uuid::Uuid>().ok()?);
        } else {
            return None;
        }
    }
    if required && value.is_none() {
        return None;
    }
    Some((value.unwrap_or_default(), node))
}

/// `^[a-z]{2,3}(-[a-z0-9]{2,8})*$`, at most 20 characters: the `ui-messages` locale pattern after
/// kn-identity's normalization (lower case, `-`).
fn is_locale(tag: &str) -> bool {
    let mut parts = tag.split('-');
    let language = parts.next().unwrap_or_default();
    tag.len() <= 20
        && (2..=3).contains(&language.len())
        && language.bytes().all(|b| b.is_ascii_lowercase())
        && parts.all(|part| {
            (2..=8).contains(&part.len()) && part.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
        })
}

/// A stored locale as the lookup compares it.
fn normalized(locale: &str) -> String {
    locale.to_ascii_lowercase().replace('_', "-")
}

/// The candidates of each requested locale, in order: the tag, then its language.
fn candidates(locales: &[String]) -> Vec<(usize, String)> {
    let mut out: Vec<(usize, String)> = Vec::new();
    for (i, locale) in locales.iter().enumerate() {
        let language = locale.split('-').next().unwrap_or(locale).to_owned();
        for candidate in [locale.clone(), language] {
            if !out.iter().any(|(_, c)| *c == candidate) {
                out.push((i, candidate));
            }
        }
    }
    out
}

/// One stored `ui-messages` row: key, locale, text.
pub type MessageRow = (String, String, Value);

/// The messages of `keys` from `rows`, per key in the first of `locales` that has a row (exact
/// tag, then its language), else `en`; a plural map as its `other`; a malformed text is left out.
/// Returns the locale (the first of `locales` that matched any key, else `en`) and the messages.
pub fn messages(
    rows: &[MessageRow],
    keys: &BTreeSet<String>,
    locales: &[String],
) -> (String, BTreeMap<String, String>) {
    let candidates = candidates(locales);
    let fallback = ui_messages::FALLBACK_LOCALE;
    let mut best: BTreeMap<&str, (usize, &str)> = BTreeMap::new();
    let mut used: Option<usize> = None;
    for (key, locale, text) in rows {
        if !keys.contains(key) {
            continue;
        }
        let Some(text) = ui_messages::label_text(text) else {
            tracing::warn!(key = %key, locale = %locale, "sign-in data: a malformed message row is left out");
            continue;
        };
        let locale = normalized(locale);
        let rank = match candidates.iter().position(|(_, c)| *c == locale) {
            Some(at) => {
                let requested = candidates[at].0;
                used = Some(used.map_or(requested, |u| u.min(requested)));
                at
            }
            None if locale == fallback => candidates.len(),
            None => continue,
        };
        match best.get(key.as_str()) {
            Some((held, _)) if *held <= rank => {}
            _ => {
                best.insert(key, (rank, text));
            }
        }
    }
    let locale = used
        .and_then(|i| locales.get(i).cloned())
        .unwrap_or_else(|| fallback.to_owned());
    (
        locale,
        best.into_iter()
            .map(|(key, (_, text))| (key.to_owned(), text.to_owned()))
            .collect(),
    )
}

/// The keys an answer may hold: kn-identity's packaged keys and the label rows of `methods`.
pub fn keys(packaged: impl IntoIterator<Item = String>, methods: &[Value]) -> BTreeSet<String> {
    let mut keys: BTreeSet<String> = packaged
        .into_iter()
        .filter(|k| k.starts_with(IDENTITY_PREFIX))
        .collect();
    for method in methods {
        if let Some(name) = method.get("name").and_then(Value::as_str) {
            keys.insert(format!("{AUTH_METHOD_LABEL_PREFIX}{name}.label"));
        }
    }
    keys
}

/// The answer, with `messages` added in key order while the document stays within `cap` bytes.
/// Returns the document and the keys left out.
pub fn answer(
    mut document: Map<String, Value>,
    messages: BTreeMap<String, String>,
    cap: usize,
) -> (Value, Vec<String>) {
    document.insert("messages".into(), json!({}));
    let mut size = serde_json::to_vec(&document).map_or(usize::MAX, |bytes| bytes.len());
    let mut kept = Map::new();
    let mut dropped = Vec::new();
    for (key, text) in messages {
        // `"key":"text",` in JSON, escapes included.
        let entry = serde_json::to_vec(&key).map_or(usize::MAX, |b| b.len())
            + serde_json::to_vec(&text).map_or(usize::MAX, |b| b.len())
            + 2;
        if size.saturating_add(entry) > cap {
            dropped.push(key);
            continue;
        }
        size += entry;
        kept.insert(key, Value::String(text));
    }
    document.insert("messages".into(), Value::Object(kept));
    (Value::Object(document), dropped)
}

/// The enabled methods, by `position` then `name`, and whether the tenant has any row at all
/// (schema v1.1, kn-dev spec p5/06). Each carries `profiles`; a method that names a provider is
/// sent only while that provider is ready (`discovered_at` set, C5), with its `oidc` object: the
/// row's settings and its discovered endpoints, never a secret.
async fn methods(tx: &mut TenantTx<'_>) -> Result<(Vec<Value>, bool), sqlx::Error> {
    type Row = (
        uuid::Uuid,
        Option<uuid::Uuid>,
        String,
        String,
        Option<String>,
        i32,
        Value,
        Option<Value>,
        Option<String>,
        Value,
        Option<Value>,
    );
    let tenant = tx.tenant().as_uuid();
    let rows: Vec<Row> = sqlx::query_as(
        "SELECT m.id, m.org_node_id, m.name, m.kind, m.label, m.position, m.user_types, m.profiles, m.provider, m.mfa, \
             CASE WHEN p.id IS NULL THEN NULL ELSE jsonb_build_object( \
                 'displayName', p.display_name, 'issuer', p.issuer, 'clientId', p.client_id, \
                 'scopes', p.scopes, 'linkRule', p.link_rule, 'emailTrust', p.email_trust, \
                 'authorizationEndpoint', p.authorization_endpoint, 'tokenEndpoint', p.token_endpoint, \
                 'jwksUri', p.jwks_uri, 'tokenEndpointAuthMethod', p.token_endpoint_auth_method, \
                 'idTokenSigningAlgs', p.id_token_signing_algs, \
                 'issParameterSupported', p.iss_parameter_supported, \
                 'provisioning', p.provisioning, 'activatePending', p.activate_pending, \
                 'acrValues', p.acr_values, 'backchannelLogout', p.backchannel_logout, \
                 'sessionMaxAgeSeconds', p.session_max_age_seconds) \
                 || CASE WHEN p.org_node_id IS NULL THEN '{}'::jsonb ELSE jsonb_build_object( \
                     'emailDomains', COALESCE((SELECT jsonb_agg(d.domain ORDER BY d.domain) FROM ( \
                         SELECT e.domain FROM org_node_email_domain e \
                         JOIN org_node_closure c ON c.tenant_id = e.tenant_id \
                             AND c.ancestor_id = p.org_node_id AND c.descendant_id = e.org_node_id \
                         WHERE e.tenant_id = m.tenant_id AND e.status = 'ACTIVE' \
                         ORDER BY e.domain LIMIT $3) d), '[]'::jsonb)) END END \
         FROM auth_method m \
         LEFT JOIN oidc_provider p ON p.tenant_id = m.tenant_id AND p.name = m.provider \
             AND p.discovered_at IS NOT NULL \
         WHERE m.tenant_id = $1 AND m.enabled AND (m.provider IS NULL OR p.id IS NOT NULL) \
         ORDER BY m.position, m.name LIMIT $2",
    )
    .bind(tenant)
    .bind(MAX_METHODS)
    .bind(MAX_EMAIL_DOMAINS)
    .fetch_all(tx.conn())
    .await?;
    let seeded: bool = if rows.is_empty() {
        sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM auth_method WHERE tenant_id = $1)")
            .bind(tenant)
            .fetch_one(tx.conn())
            .await?
    } else {
        true
    };
    let methods = rows
        .into_iter()
        .map(
            |(id, org_node, name, kind, label, position, user_types, profiles, provider, mfa, oidc)| {
                let mut method = json!({"id": id, "orgNodeId": org_node, "name": name, "kind": kind,
                "label": label, "position": position, "userTypes": user_types, "profiles": profiles,
                "provider": provider, "mfa": mfa});
                if let (Some(oidc), Some(object)) = (oidc, method.as_object_mut()) {
                    object.insert("oidc".to_owned(), oidc);
                }
                method
            },
        )
        .collect();
    Ok((methods, seeded))
}

/// The most `emailDomains` one method carries (the schema's `maxItems`).
pub const MAX_EMAIL_DOMAINS: i64 = 1000;

/// Kn-dev spec p9/09 R20: the path of `node` in the tenant's tree, nearest first, the root (the
/// tenant's id) last; `[root]` for `None` or a node that is not the tenant's.
async fn discovery_path(tx: &mut TenantTx<'_>, node: Option<uuid::Uuid>) -> Result<Vec<uuid::Uuid>, sqlx::Error> {
    let root = tx.tenant().as_uuid();
    let Some(node) = node else {
        return Ok(vec![root]);
    };
    let mut path: Vec<uuid::Uuid> = sqlx::query_scalar(
        "SELECT ancestor_id FROM org_node_closure WHERE tenant_id = $1 AND descendant_id = $2 \
         ORDER BY depth LIMIT 64",
    )
    .bind(root)
    .bind(node)
    .fetch_all(tx.conn())
    .await?;
    path.retain(|id| *id != root);
    path.push(root);
    Ok(path)
}

/// Kn-dev spec p9/09 R21: whether the tenant has an `ACTIVE` email domain with a `signInMethod`.
async fn home_realm_form(tx: &mut TenantTx<'_>) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM org_node_email_domain WHERE tenant_id = $1 \
         AND status = 'ACTIVE' AND sign_in_method IS NOT NULL)",
    )
    .bind(tx.tenant().as_uuid())
    .fetch_one(tx.conn())
    .await
}

/// Kn-dev spec p9/09 R21–R23: the tenant's `ACTIVE` email domain `domain` at or below `discovery`
/// whose `signInMethod` names an `oidc` method of `methods` (enabled and ready) whose node is the
/// domain's node or an ancestor of it; else `Value::Null`, the same for every miss.
async fn home_realm(
    tx: &mut TenantTx<'_>,
    domain: Option<&str>,
    discovery: uuid::Uuid,
    methods: &[Value],
) -> Result<Value, sqlx::Error> {
    let Some(domain) = domain.filter(|d| !d.is_empty() && d.len() <= MAX_HOME_REALM_DOMAIN) else {
        return Ok(Value::Null);
    };
    let found: Option<(String, uuid::Uuid, String)> = sqlx::query_as(
        "SELECT e.domain, e.org_node_id, e.sign_in_method FROM org_node_email_domain e \
         JOIN org_node_closure below ON below.tenant_id = e.tenant_id \
             AND below.ancestor_id = $3 AND below.descendant_id = e.org_node_id \
         JOIN auth_method m ON m.tenant_id = e.tenant_id AND m.name = e.sign_in_method \
         WHERE e.tenant_id = $1 AND e.domain = $2 AND e.status = 'ACTIVE' AND m.kind = 'oidc' \
         AND (m.org_node_id IS NULL OR EXISTS (SELECT 1 FROM org_node_closure up \
             WHERE up.tenant_id = e.tenant_id AND up.ancestor_id = m.org_node_id \
             AND up.descendant_id = e.org_node_id))",
    )
    .bind(tx.tenant().as_uuid())
    .bind(domain)
    .bind(discovery)
    .fetch_optional(tx.conn())
    .await?;
    Ok(match found {
        Some((domain, node, method)) if sent_oidc(methods, &method) => {
            json!({"domain": domain, "orgNodeId": node, "method": method})
        }
        _ => Value::Null,
    })
}

/// Whether `methods` (the answer's: enabled and ready) holds the `oidc` method `name`.
pub fn sent_oidc(methods: &[Value], name: &str) -> bool {
    methods.iter().any(|m| {
        m.get("name").and_then(Value::as_str) == Some(name) && m.get("kind").and_then(Value::as_str) == Some("oidc")
    })
}

/// The `ui-messages` rows of `keys` in the candidate locales and `en`, of the base catalog and of
/// `set` (kn-dev spec p9/08 R11, R14): a key with a row of the set in those locales takes only the
/// set's rows, so the set's copy wins in any locale, as the shell's catalog does.
async fn message_rows(
    tx: &mut TenantTx<'_>,
    keys: &BTreeSet<String>,
    locales: &[String],
    set: Option<&str>,
) -> Result<Vec<MessageRow>, sqlx::Error> {
    let mut wanted: Vec<String> = candidates(locales).into_iter().map(|(_, c)| c).collect();
    wanted.push(ui_messages::FALLBACK_LOCALE.to_owned());
    sqlx::query_as(
        "SELECT key, locale, text FROM ui_message_live m WHERE tenant_id = $1 AND key = ANY($2) \
         AND replace(lower(locale), '_', '-') = ANY($3) \
         AND (message_set IS NULL OR message_set = $4) \
         AND (message_set IS NOT NULL OR $4::text IS NULL OR NOT EXISTS ( \
             SELECT 1 FROM ui_message_live s WHERE s.tenant_id = m.tenant_id AND s.key = m.key \
             AND s.message_set = $4 AND replace(lower(s.locale), '_', '-') = ANY($3)))",
    )
    .bind(tx.tenant().as_uuid())
    .bind(keys.iter().cloned().collect::<Vec<_>>())
    .bind(wanted)
    .bind(set)
    .fetch_all(tx.conn())
    .await
}

/// The theme as the answer sends it: `tokens`, `defaultMode` and the allowed logo.
pub fn theme_json(theme: &Theme, origins: &[String]) -> Value {
    json!({
        "name": theme.name,
        "tokens": theme.tokens,
        "defaultMode": theme.default_mode,
        "logo": template_variants::allowed_logo(&theme.logo, origins),
    })
}

/// Kn-dev spec p9/09 R20, R21: the answer's discovery members.
struct Discovery {
    path: Vec<uuid::Uuid>,
    form: bool,
    realm: Value,
}

/// The route.
pub(crate) async fn get(
    State(state): State<InternalState>,
    headers: HeaderMap,
    Path(tenant): Path<String>,
    RawQuery(query): RawQuery,
) -> Result<Response, ApiError> {
    if !is_internal_caller(&headers, &state.token) {
        return Ok(StatusCode::UNAUTHORIZED.into_response());
    }
    let Ok(tenant) = uuid(&tenant, "tenantId").and_then(tenant_id) else {
        return Ok(StatusCode::BAD_REQUEST.into_response());
    };
    let Some(SignInQuery {
        locales,
        org_node,
        discovery_node,
        home_realm_domain,
    }) = sign_in_query(query.as_deref())
    else {
        tracing::error!(tenant = %tenant.as_uuid(), "sign-in data: a locale list core cannot read");
        return Ok(StatusCode::BAD_REQUEST.into_response());
    };
    let Some(found) = named(&state, tenant).await? else {
        return Ok(not_active());
    };
    let (Some(registry), Some(settings)) = (state.template_registry.as_ref(), state.settings.as_ref()) else {
        return Err(ApiError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "SERVICE_UNAVAILABLE",
            "Sign-in data is unavailable",
        ));
    };
    let mut tx = state
        .db
        .begin_tenant(&found.scope(), kn_db::NodeBinding::root("core-authz:internal/sign_in"))
        .await?;
    // Kn-dev spec p9/08 R14: the theme, copy and brand name at the node's path; the methods are
    // the tenant's at any node.
    let branding = match template_variants::at(settings, &mut tx, org_node).await {
        Ok(read) => read,
        Err(error) => {
            tx.rollback().await?;
            return Err(error);
        }
    };
    let read = async {
        let (methods, seeded) = methods(&mut tx).await?;
        let keys = keys(ui_messages::packaged(registry).into_keys(), &methods);
        let rows = message_rows(&mut tx, &keys, &locales, branding.message_set.as_deref()).await?;
        let path = discovery_path(&mut tx, discovery_node).await?;
        let form = home_realm_form(&mut tx).await?;
        let discovery = path.first().copied().unwrap_or(tenant.as_uuid());
        let realm = home_realm(&mut tx, home_realm_domain.as_deref(), discovery, &methods).await?;
        Ok::<_, sqlx::Error>((methods, seeded, keys, rows, Discovery { path, form, realm }))
    }
    .await;
    let (methods, seeded, keys, rows, discovery) = match read {
        Ok(read) => read,
        Err(error) => {
            tx.rollback().await?;
            return Err(core_metadata::WriteError::Database(error).into());
        }
    };
    tx.commit().await?;
    let (theme, origins) = (branding.theme, branding.origins);
    if !seeded {
        tracing::error!(
            tenant = %tenant.as_uuid(),
            event = "auth-methods.unseeded",
            "auth-methods.unseeded: the tenant has no sign-in method row"
        );
    }
    let (locale, messages) = messages(&rows, &keys, &locales);
    let mut document = Map::new();
    document.insert("tenantId".into(), json!(tenant.as_uuid()));
    document.insert("seeded".into(), json!(seeded));
    document.insert("methods".into(), Value::Array(methods));
    document.insert(
        "theme".into(),
        theme.as_ref().map_or(Value::Null, |t| theme_json(t, &origins)),
    );
    document.insert("locale".into(), json!(locale));
    document.insert("orgNodeId".into(), json!(branding.org_node));
    document.insert("brandName".into(), json!(branding.brand_name));
    document.insert("discoveryPath".into(), json!(discovery.path));
    document.insert("homeRealmForm".into(), json!(discovery.form));
    document.insert("homeRealm".into(), discovery.realm);
    let (document, dropped) = answer(document, messages, MAX_ANSWER);
    if !dropped.is_empty() {
        tracing::error!(
            tenant = %tenant.as_uuid(),
            left_out = dropped.len(),
            "sign-in data: the answer reached its cap; keys are left out"
        );
    }
    let mut response = json(StatusCode::OK, document);
    no_store(&mut response);
    Ok(response)
}

#[cfg(test)]
mod tests;
