//! `GET /{slug}/api/ui/messages` (spec p2/41 → Copy; a security path, rule 10): the caller's
//! message catalog, a JSON:API singleton `ui-message-catalogs` whose `id` is the chosen locale and
//! whose attributes are `locale` and `messages` (`{key: string | {other, …plural forms}}`).
//!
//! The catalog holds rows of area `app`, plus rows of area `setup` only for a caller with setup
//! access (admission's setup bit, [`crate::views::caller_facts`]), so a member never receives
//! admin copy. The locale is the caller's `users.locale`, then its language, then `en`, merged per
//! key. Everything is read per request in one `TenantTx` and nothing is cached (R9, R10), so a SQL
//! edit shows at the next read. A malformed row is dropped and logged by key and locale, never by
//! content (R12). The manifest's `messagesVersion` hashes the same catalog ([`read`]).

use axum::extract::{Path, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::Response;
use core_metadata::ui_messages::{self, Catalog, Row};
use core_model::SystemCollectionRegistry;
use core_settings::api::RequestHead;
use kn_db::TenantTx;
use kn_jsonapi::{Document, LinkBuilder, Policy, Resource};
use serde_json::{Value, json};

use crate::api::{API_ACCESS, AuthzState};
use crate::caller::Caller;
use crate::error::{ApiError, document};

/// The catalog's resource type.
pub const UI_MESSAGE_CATALOGS: &str = "ui-message-catalogs";

/// The catalog's path under `/{slug}/api`.
pub const PATH: [&str; 2] = ["ui", "messages"];

/// The route takes no query parameter: any is `400` before authentication.
pub const NONE: Policy = Policy::NONE;

/// The rows of the caller's locale chain, in the tenant's transaction.
const ROWS: &str = "SELECT key, locale, area, text FROM ui_message \
     WHERE tenant_id = $1 AND replace(lower(locale), '_', '-') = ANY($2)";

/// The caller's catalog, read in `tx` (the caller's `TenantTx`): its locale chain, its setup bit
/// and the rows of the chain. Malformed rows are logged here, by name.
pub(crate) async fn read(
    tx: &mut TenantTx<'_>,
    caller: &Caller,
    registry: &SystemCollectionRegistry,
) -> Result<Catalog, sqlx::Error> {
    let tenant = caller.tenant.id.as_uuid();
    let (locale, setup) = crate::views::caller_facts(
        tx,
        tenant,
        caller.principal.user_id,
        caller.principal.platform_admin,
        registry.setup_grade(),
        Some(caller.binding.assignment),
    )
    .await?;
    let chain = ui_messages::locale_chain(locale.as_deref());
    let rows: Vec<(String, String, String, Value)> = sqlx::query_as(ROWS)
        .bind(tenant)
        .bind(&chain)
        .fetch_all(tx.conn())
        .await?;
    let rows = rows
        .into_iter()
        .map(|(key, locale, area, text)| Row {
            key,
            locale,
            area,
            text,
        })
        .collect();
    let catalog = ui_messages::catalog(rows, &chain, setup);
    for (key, locale) in &catalog.dropped {
        tracing::warn!(key = %key, locale = %locale, "ui-messages: a malformed row is left out of the catalog");
    }
    Ok(catalog)
}

/// `GET /{slug}/api/ui/messages`: `401` without a session, `403` without `API_ACCESS`,
/// `Cache-Control: no-store`.
pub(crate) async fn catalog(
    State(state): State<AuthzState>,
    head: RequestHead,
    Path(slug): Path<String>,
) -> Result<Response, ApiError> {
    let caller = state.auth.signed_in_at_node(&head).await?;
    if !caller.principal.has(API_ACCESS) {
        return Err(ApiError::forbidden("API access required"));
    }
    let mut tx = state
        .db
        .begin_tenant(
            &caller.tenant.scope(),
            kn_db::NodeBinding::root("core-authz:ui_messages"),
        )
        .await?;
    let catalog = match read(&mut tx, &caller, state.pipeline.registry()).await {
        Ok(catalog) => catalog,
        Err(error) => {
            tx.rollback().await?;
            return Err(core_metadata::WriteError::Database(error).into());
        }
    };
    tx.commit().await?;
    let links = LinkBuilder::new(&slug);
    let resource = Resource::new(UI_MESSAGE_CATALOGS, catalog.locale.as_str())
        .attribute("locale", json!(catalog.locale))
        .attribute("messages", Value::Object(catalog.messages))
        .self_link(links.path(&PATH))
        .build()
        .map_err(|e| ApiError::internal(&e))?;
    let mut response = document(StatusCode::OK, Document::resource(resource).to_value());
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    Ok(response)
}
