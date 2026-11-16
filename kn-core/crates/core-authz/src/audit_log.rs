//! The platform log (spec p2/11 → Read API): `GET /{slug}/api/admin/audit-events[/{id}]`, for a
//! platform admin only. `platform_audit_event` is a platform table, so these are labelled platform
//! reads; the tenant's own log is the generic `audit-events` collection.

use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::Response;
use core_settings::api::RequestHead;
use jiff::Timestamp;
use kn_jsonapi::{ErrorObject, INVALID_QUERY, LinkBuilder, Policy, QueryParams, Source, page_meta};
use serde_json::{Value, json};
use uuid::Uuid;

use crate::api::{AuthzState, PAGE_SIZE_DEFAULT, PAGE_SIZE_MAX, page};
use crate::error::{ApiError, document};

const TYPE: &str = "platform-audit-events";

/// The label of the read.
const READ_TX: &str = "platform-audit-read";

macro_rules! attributes {
    () => {
        "jsonb_build_object(\
         'eventType', event_type, 'category', category, 'severity', severity, \
         'occurredAt', to_char(occurred_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"'), \
         'actorType', actor_type, 'actorLogin', NULL::text, 'actorUserId', actor_user_id, \
         'actorTenantId', actor_tenant_id, 'targetTenantId', target_tenant_id, 'targetType', target_type, \
         'targetId', target_id, 'targetName', target_name, 'clientIp', client_ip, 'userAgent', user_agent, \
         'correlationId', correlation_id, 'details', details)"
    };
}

macro_rules! admitted {
    () => {
        "($1::text IS NULL OR event_type = $1) AND ($2::text IS NULL OR target_id = $2) \
         AND ($3::uuid IS NULL OR target_tenant_id = $3) \
         AND ($4::text IS NULL OR occurred_at >= $4::text::timestamptz) \
         AND ($5::text IS NULL OR occurred_at < $5::text::timestamptz)"
    };
}

const COUNT: &str = concat!("SELECT count(*) FROM platform_audit_event WHERE ", admitted!());
const PAGE_DESC: &str = concat!(
    "SELECT id, ",
    attributes!(),
    " FROM platform_audit_event WHERE ",
    admitted!(),
    " ORDER BY occurred_at DESC, id DESC LIMIT $6 OFFSET $7"
);
const PAGE_ASC: &str = concat!(
    "SELECT id, ",
    attributes!(),
    " FROM platform_audit_event WHERE ",
    admitted!(),
    " ORDER BY occurred_at, id LIMIT $6 OFFSET $7"
);
const ONE: &str = concat!("SELECT id, ", attributes!(), " FROM platform_audit_event WHERE id = $1");

fn invalid(parameter: &str, detail: &str) -> ApiError {
    ApiError::from(
        ErrorObject::new(StatusCode::BAD_REQUEST, INVALID_QUERY, detail)
            .with_source(Source::Parameter(parameter.to_owned())),
    )
}

/// The query families of the list route; [`filters`] then admits the names within them.
pub(crate) const LIST: Policy = Policy::new().filter().sort().page();

/// The admitted filters.
#[derive(Debug, Default, PartialEq, Eq)]
struct Filters {
    event_type: Option<String>,
    target_id: Option<String>,
    target_tenant: Option<Uuid>,
    from: Option<Timestamp>,
    until: Option<Timestamp>,
    ascending: bool,
}

/// Reads the query: anything outside the admitted parameters is `400 INVALID_QUERY`.
fn filters(query: &QueryParams) -> Result<Filters, ApiError> {
    let mut found = Filters::default();
    for (name, value) in query.pairs() {
        match name.as_str() {
            "filter[eventType][eq]" => found.event_type = Some(value.clone()),
            "filter[targetId][eq]" => found.target_id = Some(value.clone()),
            "filter[targetTenantId][eq]" => {
                found.target_tenant = Some(Uuid::parse_str(value).map_err(|_| invalid(name, "Not a UUID"))?);
            }
            "filter[occurredAt][gte]" => {
                found.from = Some(value.parse().map_err(|_| invalid(name, "Not a date-time"))?);
            }
            "filter[occurredAt][lt]" => {
                found.until = Some(value.parse().map_err(|_| invalid(name, "Not a date-time"))?);
            }
            "sort" => match value.as_str() {
                "occurredAt" => found.ascending = true,
                "-occurredAt" => found.ascending = false,
                _ => return Err(invalid(name, "Only occurredAt and -occurredAt are supported")),
            },
            "page[number]" | "page[size]" => {}
            _ => return Err(invalid(name, "This parameter is not supported here")),
        }
    }
    Ok(found)
}

fn resource(id: Uuid, attributes: Value, links: &LinkBuilder) -> Value {
    let id = id.to_string();
    json!({
        "type": TYPE,
        "id": id,
        "attributes": attributes,
        "links": { "self": links.path(&["admin", "audit-events", &id]) },
    })
}

fn at(value: Option<Timestamp>) -> Option<String> {
    value.map(|at| at.to_string())
}

/// `GET /{slug}/api/admin/audit-events`.
pub(crate) async fn list(
    State(state): State<AuthzState>,
    head: RequestHead,
    Path(slug): Path<String>,
    query: QueryParams,
) -> Result<Response, ApiError> {
    state.platform_admin(&head).await?;
    let found = filters(&query)?;
    let platform = state.settings.platform();
    let page = page(
        &query,
        platform.u64_or(PAGE_SIZE_DEFAULT, 20),
        platform.u64_or(PAGE_SIZE_MAX, 200),
    );
    let offset = page.number.saturating_sub(1).saturating_mul(page.size);
    let (from, until) = (at(found.from), at(found.until));
    let mut tx = state.db.begin_platform(READ_TX).await?;
    let total: i64 = sqlx::query_scalar(COUNT)
        .bind(found.event_type.as_deref())
        .bind(found.target_id.as_deref())
        .bind(found.target_tenant)
        .bind(from.as_deref())
        .bind(until.as_deref())
        .fetch_one(tx.conn())
        .await?;
    let total = u64::try_from(total).unwrap_or(0);
    let rows: Vec<(Uuid, Value)> = if offset >= total {
        Vec::new()
    } else {
        sqlx::query_as(if found.ascending { PAGE_ASC } else { PAGE_DESC })
            .bind(found.event_type.as_deref())
            .bind(found.target_id.as_deref())
            .bind(found.target_tenant)
            .bind(from.as_deref())
            .bind(until.as_deref())
            .bind(i64::try_from(page.size).unwrap_or(i64::MAX))
            .bind(i64::try_from(offset).unwrap_or(i64::MAX))
            .fetch_all(tx.conn())
            .await?
    };
    tx.commit().await?;
    let pages = total.div_ceil(page.size);
    let builder = LinkBuilder::new(&slug);
    let path = builder.path(&["admin", "audit-events"]);
    let links = LinkBuilder::page_links(&path, query.pairs(), page.number, page.size, pages);
    let data: Vec<Value> = rows.into_iter().map(|(id, row)| resource(id, row, &builder)).collect();
    Ok(document(
        StatusCode::OK,
        json!({
            "data": data,
            "meta": { "page": page_meta(page.number, page.size, total, pages, page.requested) },
            "links": links,
        }),
    ))
}

/// `GET /{slug}/api/admin/audit-events/{id}`.
pub(crate) async fn get(
    State(state): State<AuthzState>,
    head: RequestHead,
    Path((slug, id)): Path<(String, String)>,
) -> Result<Response, ApiError> {
    state.platform_admin(&head).await?;
    let missing = || ApiError::not_found(format!("Audit event '{id}' not found"));
    let uuid = Uuid::parse_str(&id).map_err(|_| missing())?;
    let mut tx = state.db.begin_platform(READ_TX).await?;
    let row: Option<(Uuid, Value)> = sqlx::query_as(ONE).bind(uuid).fetch_optional(tx.conn()).await?;
    tx.commit().await?;
    let (id, attributes) = row.ok_or_else(missing)?;
    Ok(document(
        StatusCode::OK,
        json!({ "data": resource(id, attributes, &LinkBuilder::new(&slug)) }),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn admitted(query: &str) -> Result<Filters, ApiError> {
        filters(&kn_jsonapi::admit(Some(query), &LIST).expect("the route admits the family"))
    }

    #[test]
    fn the_list_route_admits_every_documented_parameter() {
        let tenant = "019a3f6e-0000-7000-8000-000000000001";
        let found = admitted(&format!(
            "filter[eventType][eq]=tenant.created&filter[targetId][eq]=t&filter[targetTenantId][eq]={tenant}\
             &filter[occurredAt][gte]=2026-11-01T00:00:00Z&filter[occurredAt][lt]=2026-11-02T00:00:00Z\
             &sort=occurredAt&page[number]=2&page[size]=5"
        ))
        .expect("every parameter is admitted");
        assert_eq!(found.event_type.as_deref(), Some("tenant.created"));
        assert_eq!(found.target_id.as_deref(), Some("t"));
        assert_eq!(found.target_tenant, Some(tenant.parse().unwrap()));
        assert!(found.from.is_some() && found.until.is_some() && found.ascending);
    }

    #[test]
    fn any_other_filter_or_sort_is_refused() {
        assert!(admitted("filter[actorType][eq]=user").is_err());
        assert!(admitted("sort=eventType").is_err());
        assert!(kn_jsonapi::admit(Some("include=actor"), &LIST).is_err());
    }
}
