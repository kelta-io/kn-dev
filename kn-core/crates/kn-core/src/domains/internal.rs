//! The registry kn-edge and kn-identity read (R18, interfaces §1; kn-protocol
//! `openapi/internal/custom-hosts.yaml`): `GET /internal/custom-hosts` and
//! `GET /internal/custom-hosts/{host}`, behind `KN_INTERNAL_TOKEN`, plain JSON, `no-store`. They
//! read only the platform table `custom_host`, in a labelled `PlatformTx` (`custom-host
//! registry`), never a tenant row. The certificate and challenge routes are the ACME slice's.

use axum::extract::{Path, RawQuery, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use core_authz::error::{ApiError, json};
use core_tenancy::domains::claim::{self, Holding};
use kn_service::is_internal_caller;
use serde_json::{Value, json};
use uuid::Uuid;

use super::api::DomainsState;

/// The list.
pub const LIST_PATH: &str = "/internal/custom-hosts";
/// One host.
pub const ONE_PATH: &str = "/internal/custom-hosts/{host}";
/// The largest page.
pub const MAX_PAGE: i64 = 500;

/// A holding as the registry serves it (`custom-host.v1`).
pub fn custom_host(holding: &Holding) -> Value {
    json!({
        "host": holding.host,
        "tenantId": holding.tenant_id,
        "domainId": holding.domain_id,
        "orgNodeId": holding.org_node_id,
        "generation": holding.generation,
    })
}

fn no_store(mut response: Response) -> Response {
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

/// The list's query.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct ListQuery {
    /// `page[after]`: a host.
    pub after: Option<String>,
    /// `page[size]`.
    pub size: i64,
    /// `filter[domain]`.
    pub domain: Option<Uuid>,
}

/// Parses the list's query; `None` for one core cannot read (`400`).
pub fn list_query(raw: Option<&str>) -> Option<ListQuery> {
    let mut query = ListQuery {
        size: MAX_PAGE,
        ..ListQuery::default()
    };
    let mut seen = std::collections::BTreeSet::new();
    for (name, value) in url::form_urlencoded::parse(raw.unwrap_or_default().as_bytes()) {
        if !seen.insert(name.clone().into_owned()) {
            return None;
        }
        match name.as_ref() {
            "page[after]" => query.after = Some(value.into_owned()).filter(|v| !v.is_empty()),
            "page[size]" => {
                let size: i64 = value.parse().ok()?;
                if !(1..=MAX_PAGE).contains(&size) {
                    return None;
                }
                query.size = size;
            }
            "filter[domain]" => query.domain = Some(Uuid::parse_str(&value).ok()?),
            _ => return None,
        }
    }
    Some(query)
}

/// `GET /internal/custom-hosts`.
pub(crate) async fn list(
    State(state): State<DomainsState>,
    headers: HeaderMap,
    RawQuery(raw): RawQuery,
) -> Result<Response, ApiError> {
    if !is_internal_caller(&headers, &state.token) {
        return Ok(StatusCode::UNAUTHORIZED.into_response());
    }
    let query = list_query(raw.as_deref()).ok_or_else(|| ApiError::invalid("The query is not valid"))?;
    let db = state
        .domains
        .db()
        .ok_or_else(|| ApiError::internal(&"the registry needs the database"))?;
    let mut tx = db.begin_platform(claim::REGISTRY).await?;
    // One more than the page tells whether another follows.
    let mut rows = claim::page(&mut tx, query.after.as_deref(), query.size + 1, query.domain).await?;
    tx.commit().await?;
    let more = i64::try_from(rows.len()).unwrap_or(i64::MAX) > query.size;
    rows.truncate(usize::try_from(query.size).unwrap_or(0));
    let next = rows.last().filter(|_| more).map(|h| Value::String(h.host.clone()));
    let data: Vec<Value> = rows.iter().map(custom_host).collect();
    Ok(no_store(json(StatusCode::OK, json!({ "data": data, "next": next }))))
}

/// `GET /internal/custom-hosts/{host}`.
pub(crate) async fn one(
    State(state): State<DomainsState>,
    headers: HeaderMap,
    Path(host): Path<String>,
) -> Result<Response, ApiError> {
    if !is_internal_caller(&headers, &state.token) {
        return Ok(StatusCode::UNAUTHORIZED.into_response());
    }
    let db = state
        .domains
        .db()
        .ok_or_else(|| ApiError::internal(&"the registry needs the database"))?;
    let mut tx = db.begin_platform(claim::REGISTRY).await?;
    let holding = claim::holder(&mut tx, &host.to_ascii_lowercase()).await?;
    tx.commit().await?;
    Ok(no_store(match holding {
        Some(holding) => json(StatusCode::OK, custom_host(&holding)),
        None => StatusCode::NOT_FOUND.into_response(),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_list_query_is_strict() {
        assert_eq!(list_query(None).unwrap().size, MAX_PAGE);
        let q = list_query(Some(
            "page[after]=a.example&page[size]=2&filter[domain]=0193a0d0-0000-7000-8000-000000000001",
        ))
        .unwrap();
        assert_eq!(q.after.as_deref(), Some("a.example"));
        assert_eq!(q.size, 2);
        assert!(q.domain.is_some());
        assert!(list_query(Some("page[size]=0")).is_none());
        assert!(list_query(Some("page[size]=501")).is_none());
        assert!(list_query(Some("filter[domain]=nope")).is_none());
        assert!(list_query(Some("page[size]=1&page[size]=2")).is_none());
        assert!(list_query(Some("other=1")).is_none());
    }
}
