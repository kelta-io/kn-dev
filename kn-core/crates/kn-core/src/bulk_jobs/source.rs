//! A selection job's rows (kn-dev spec p8/26 R12–R18): the `source` a create names, frozen to a
//! list of record ids and, for each, the version (the record's ETag) the caller saw, so the batch
//! sends `If-Match` and a row changed since answers `409 STALE_WRITE` (R16).
//!
//! - `ids`: the chosen rows, at most `list.selection.max`, each read once for its version. An id
//!   that is not readable stays in the job and fails alone, as its row (R18).
//! - `query`: a list's own query string (filter, sort, search), walked page by page as the
//!   caller through the record routes' list. With no `sort` the walk is by cursor (`page[after]`,
//!   the keyset of the default order), so rows created or deleted while it runs neither repeat
//!   nor skip a row; with a `sort` it pages by offset, `id` appended as the tie-break.
//!   `page[*]`, `include` and `fields[*]` of a client's query are dropped.

use std::collections::BTreeSet;

use axum::extract::State;
use axum::http::StatusCode;
use core_api::RecordsState;
use core_api::error::ApiError;
use core_authz::RecordGate;
use core_settings::api::RequestHead;
use kn_service::RequestId;
use serde_json::{Map, Value, json};

use super::BULK_TOO_MANY_ROWS;

/// Rows asked per page of the walk: the HTTP list's own most.
const PAGE: usize = 200;
/// Ids per `filter[id][in]` read.
const ID_CHUNK: usize = 100;

/// The `source` of a create.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Source {
    /// The chosen records' wire ids.
    Ids(Vec<String>),
    /// A list's query string, without its `?`.
    Query(String),
}

impl Source {
    /// `ids` or `query`: the job's `sourceKind`.
    pub(crate) fn kind(&self) -> &'static str {
        match self {
            Self::Ids(_) => "ids",
            Self::Query(_) => "query",
        }
    }

    /// The source of a body's `source` member: exactly one of `ids` (1 or more strings) or
    /// `query` (text).
    pub(crate) fn parse(source: &Value) -> Result<Self, (&'static str, &'static str, &'static str)> {
        let Some(object) = source.as_object() else {
            return Err(("source", "type", "source is {ids} or {query}"));
        };
        match (object.get("ids"), object.get("query"), object.len()) {
            (Some(Value::Array(ids)), None, 1) => {
                let ids: Option<Vec<String>> = ids
                    .iter()
                    .map(|id| {
                        id.as_str()
                            .filter(|id| !id.is_empty() && id.len() <= 64)
                            .map(str::to_owned)
                    })
                    .collect();
                match ids {
                    Some(ids) if !ids.is_empty() => Ok(Self::Ids(ids)),
                    Some(_) => Err(("source/ids", "bulkSourceEmpty", "the selection holds no record")),
                    None => Err(("source/ids", "type", "ids are the records' ids as text")),
                }
            }
            (None, Some(Value::String(query)), 1) => Ok(Self::Query(query.trim_start_matches('?').to_owned())),
            _ => Err(("source", "bulkSourceOrFile", "source holds exactly one of ids or query")),
        }
    }
}

/// One frozen row: the record's id and the ETag it had (`None` when the caller could not read it
/// or its `updatedAt`).
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Frozen {
    pub(crate) id: String,
    pub(crate) version: Option<String>,
}

impl Frozen {
    /// The row's cells as stored: `{id, version?}`.
    pub(crate) fn cells(&self) -> Value {
        let mut cells = Map::new();
        cells.insert("id".to_owned(), json!(self.id));
        if let Some(version) = &self.version {
            cells.insert("version".to_owned(), json!(version));
        }
        Value::Object(cells)
    }
}

/// One page of a walk.
pub(crate) struct Page {
    pub(crate) rows: Vec<Frozen>,
    /// The cursor of the next page, or `None` at the end.
    pub(crate) next: Option<String>,
}

fn too_many(limit: u64, count: u64) -> ApiError {
    ApiError::new(
        StatusCode::UNPROCESSABLE_ENTITY,
        BULK_TOO_MANY_ROWS,
        format!("the selection holds more than {limit} records"),
    )
    .with_source(kn_jsonapi::Source::Pointer("/data/attributes/source".to_owned()))
    .with_meta(Map::from_iter([
        ("limit".to_owned(), json!(limit)),
        ("count".to_owned(), json!(count)),
    ]))
}

/// Walks `fetch` from the first page to the end, at most `limit` rows, never twice the same id
/// (`BULK_TOO_MANY_ROWS` past the limit).
pub(crate) async fn walk<F, Fut>(limit: u64, mut fetch: F) -> Result<Vec<Frozen>, ApiError>
where
    F: FnMut(Option<String>) -> Fut,
    Fut: std::future::Future<Output = Result<Page, ApiError>>,
{
    let mut seen = BTreeSet::new();
    let mut rows = Vec::new();
    let mut cursor = None;
    loop {
        let page = fetch(cursor.take()).await?;
        for row in page.rows {
            if seen.insert(row.id.clone()) {
                rows.push(row);
                if rows.len() as u64 > limit {
                    return Err(too_many(limit, rows.len() as u64));
                }
            }
        }
        match page.next {
            Some(next) => cursor = Some(next),
            None => return Ok(rows),
        }
    }
}

/// A list answer's rows and the cursor to the next page: `links.next`'s `page[after]`, or, for an
/// offset walk, the next page number.
fn page_of(document: &Value, offset: Option<usize>) -> Page {
    let rows = document
        .get("data")
        .and_then(Value::as_array)
        .map(|data| {
            data.iter()
                .filter_map(|resource| {
                    let id = resource.get("id")?.as_str()?.to_owned();
                    let attributes = resource.get("attributes").and_then(Value::as_object).cloned();
                    let version = attributes.and_then(|a| core_query::etag(&a));
                    Some(Frozen { id, version })
                })
                .collect()
        })
        .unwrap_or_default();
    let next_link = document
        .pointer("/links/next")
        .and_then(Value::as_str)
        .filter(|link| !link.is_empty());
    let next = match (next_link, offset) {
        (None, _) => None,
        (Some(_), Some(page)) => Some((page + 1).to_string()),
        (Some(link), None) => url::Url::parse("http://localhost")
            .ok()
            .and_then(|base| base.join(link).ok())
            .and_then(|url| {
                url.query_pairs()
                    .find(|(key, _)| key == "page[after]")
                    .map(|(_, value)| value.into_owned())
            }),
    };
    Page { rows, next }
}

/// The client's list parameters, with what this walk owns removed.
fn client_params(query: &str) -> Vec<(String, String)> {
    url::form_urlencoded::parse(query.as_bytes())
        .into_owned()
        .filter(|(key, _)| !key.starts_with("page[") && !key.starts_with("fields[") && key != "include")
        .collect()
}

/// Reads one list page as the caller: its JSON document, or the refusal.
async fn read(
    records: &RecordsState<RecordGate>,
    request_id: &RequestId,
    head: &RequestHead,
    collection: &str,
    params: &[(String, String)],
    at: &str,
) -> Result<Value, ApiError> {
    let answer = core_api::records::list_with(
        State(records.clone()),
        request_id.clone(),
        head.clone(),
        collection,
        params,
    )
    .await;
    let status = answer.status();
    let body = axum::body::to_bytes(answer.into_body(), 32 << 20)
        .await
        .map_err(|e| ApiError::internal(&e))?;
    let document: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
    if status.is_success() {
        return Ok(document);
    }
    if status.is_server_error() {
        return Err(ApiError::new(
            status,
            "UNAVAILABLE",
            "the selection could not be read; try again",
        ));
    }
    let code = document
        .pointer("/errors/0/code")
        .and_then(Value::as_str)
        .unwrap_or("INVALID_QUERY")
        .to_owned();
    let mut error = ApiError::new(StatusCode::BAD_REQUEST, &code, "the selection cannot be read as a list")
        .with_source(kn_jsonapi::Source::Pointer(format!("/data/attributes/{at}")));
    if status == StatusCode::FORBIDDEN || status == StatusCode::NOT_FOUND {
        error = ApiError::new(status, &code, "the selection cannot be read by you");
    }
    Err(error)
}

/// Freezes `source` of `collection` as the caller: its rows with their versions, at most
/// `limit` (`list.selection.max`). `422 BULK_TOO_MANY_ROWS` past it, `400 bulkSourceEmpty` for
/// none.
pub(crate) async fn freeze(
    records: &RecordsState<RecordGate>,
    request_id: &RequestId,
    head: &RequestHead,
    collection: &str,
    source: &Source,
    limit: u64,
) -> Result<Vec<Frozen>, ApiError> {
    let rows = match source {
        Source::Ids(ids) => {
            let mut unique = Vec::new();
            let mut seen = BTreeSet::new();
            for id in ids {
                if seen.insert(id.clone()) {
                    unique.push(id.clone());
                }
            }
            if unique.len() as u64 > limit {
                return Err(too_many(limit, unique.len() as u64));
            }
            let mut versions = std::collections::BTreeMap::new();
            for chunk in unique.chunks(ID_CHUNK) {
                let params = vec![
                    ("filter[id][in]".to_owned(), chunk.join(",")),
                    ("page[size]".to_owned(), PAGE.to_string()),
                    ("sort".to_owned(), "id".to_owned()),
                ];
                let document = read(records, request_id, head, collection, &params, "source/ids").await?;
                for row in page_of(&document, Some(1)).rows {
                    versions.insert(row.id, row.version);
                }
            }
            // The chosen order, each id once; one the caller cannot read has no version.
            unique
                .into_iter()
                .map(|id| Frozen {
                    version: versions.get(&id).cloned().flatten(),
                    id,
                })
                .collect()
        }
        Source::Query(query) => {
            let mut params = client_params(query);
            let sorted = params.iter().any(|(key, _)| key == "sort");
            if let Some((_, sort)) = params.iter_mut().find(|(key, _)| key == "sort")
                && !sort.split(',').any(|part| part.trim_start_matches('-') == "id")
            {
                sort.push_str(",id");
            }
            params.push(("page[size]".to_owned(), PAGE.to_string()));
            walk(limit, |cursor| {
                let mut page = params.clone();
                let offset = if sorted {
                    let number = cursor.as_deref().and_then(|c| c.parse::<usize>().ok()).unwrap_or(1);
                    page.push(("page[number]".to_owned(), number.to_string()));
                    Some(number)
                } else {
                    if let Some(cursor) = &cursor {
                        page.push(("page[after]".to_owned(), cursor.clone()));
                    }
                    None
                };
                async move {
                    let document = read(records, request_id, head, collection, &page, "source/query").await?;
                    Ok(page_of(&document, offset))
                }
            })
            .await?
        }
    };
    if rows.is_empty() {
        return Err(ApiError::from(core_metadata::WriteError::Validation(vec![
            core_metadata::FieldError::new("source", "bulkSourceEmpty", "the selection holds no record"),
        ])));
    }
    Ok(rows)
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use super::*;

    fn frozen(id: u32) -> Frozen {
        Frozen {
            id: format!("{id:04}"),
            version: None,
        }
    }

    #[test]
    fn a_source_is_ids_or_a_query() {
        assert_eq!(
            Source::parse(&json!({"ids": ["a", "b"]})),
            Ok(Source::Ids(vec!["a".into(), "b".into()]))
        );
        assert_eq!(
            Source::parse(&json!({"query": "?filter[status]=open"})),
            Ok(Source::Query("filter[status]=open".into()))
        );
        assert_eq!(Source::parse(&json!({"ids": []})).unwrap_err().1, "bulkSourceEmpty");
        assert_eq!(
            Source::parse(&json!({"ids": ["a"], "query": "x"})).unwrap_err().1,
            "bulkSourceOrFile"
        );
        assert_eq!(Source::parse(&json!({})).unwrap_err().1, "bulkSourceOrFile");
        assert_eq!(Source::parse(&json!({"ids": [1]})).unwrap_err().1, "type");
    }

    #[test]
    fn a_client_query_loses_the_walks_own_parameters() {
        assert_eq!(
            client_params("filter[a]=1&page[size]=5&include=x&fields[t]=a&sort=-name"),
            vec![("filter[a]".into(), "1".into()), ("sort".into(), "-name".into())]
        );
    }

    #[test]
    fn the_cursor_is_read_from_the_next_link() {
        let document = json!({"data": [{"id": "a", "attributes": {"updatedAt": "2026-01-01T00:00:00Z"}}],
            "links": {"next": "/t/api/things?filter%5Bx%5D=1&page%5Bafter%5D=abc"}});
        let page = page_of(&document, None);
        assert_eq!(page.next.as_deref(), Some("abc"));
        assert!(page.rows[0].version.is_some());
        assert!(
            page_of(&json!({"data": [], "links": {"next": null}}), None)
                .next
                .is_none()
        );
        let offset = page_of(&json!({"data": [], "links": {"next": "/x?page[number]=3"}}), Some(2));
        assert_eq!(offset.next.as_deref(), Some("3"));
    }

    /// R15: the walk by cursor reads the keyset of the order, so rows created before the cursor
    /// and rows deleted behind it change nothing about the rest; no id repeats and none is lost.
    #[tokio::test]
    async fn keyset_resolution_is_stable_while_rows_change() {
        // Ids 1..=10 in key order; the walk asks 3 rows a page.
        let table = RefCell::new((1..=10).collect::<Vec<u32>>());
        let calls = RefCell::new(0);
        let rows = walk(100, |after| {
            let after = after.map(|a| a.parse::<u32>().unwrap());
            *calls.borrow_mut() += 1;
            let mut table = table.borrow_mut();
            // Between pages: a row behind the cursor is deleted, one before it is inserted.
            if *calls.borrow() == 2 {
                table.retain(|id| *id != 2);
                table.insert(0, 0);
            }
            let page: Vec<u32> = table
                .iter()
                .copied()
                .filter(|id| after.is_none_or(|a| *id > a))
                .take(3)
                .collect();
            let next = (page.len() == 3).then(|| page.last().unwrap().to_string());
            async move {
                Ok(Page {
                    rows: page.into_iter().map(frozen).collect(),
                    next,
                })
            }
        })
        .await
        .unwrap();
        let ids: Vec<&str> = rows.iter().map(|r| r.id.as_str()).collect();
        assert_eq!(
            ids,
            [
                "0001", "0002", "0003", "0004", "0005", "0006", "0007", "0008", "0009", "0010"
            ]
        );
    }

    #[tokio::test]
    async fn the_walk_stops_at_the_limit() {
        let error = walk(2, |_| async {
            Ok(Page {
                rows: vec![frozen(1), frozen(2), frozen(3)],
                next: None,
            })
        })
        .await
        .unwrap_err();
        assert_eq!(error.errors()[0]["code"], BULK_TOO_MANY_ROWS);
        assert_eq!(error.errors()[0]["meta"]["limit"], 2);
    }
}
