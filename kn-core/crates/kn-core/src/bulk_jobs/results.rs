//! `GET /{slug}/api/bulk-jobs/{id}/results` (spec p6/09 C12): the job's results, once the job
//! reads as the caller (else that read's `403` or `404`). JSON:API by default: the generic list
//! of `bulk-job-results` with `filter[job]` forced, ordered by `row`, `page[size]` 100 unless
//! asked (the collection's limit, 1000, caps it). CSV when `Accept` names `text/csv` and not the
//! JSON:API type: the same list read in pages of 1000, so the same per-reader view (C22), every
//! cell quoted and a formula's first character neutralized. `406` when neither is acceptable.

use axum::body::Body;
use axum::extract::{Path, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::Response;
use core_settings::api::RequestHead;
use kn_service::RequestId;
use serde_json::Value;

use super::{BULK_JOB_RESULTS, BULK_JOBS, BulkJobs};

const JSON_API: &str = "application/vnd.api+json";
/// The most bytes of one page's answer the CSV reads.
const PAGE_LIMIT: usize = 16 << 20;
/// The CSV's page.
const CSV_PAGE: usize = 1_000;

/// The representation an `Accept` asks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Representation {
    JsonApi,
    Csv,
}

/// C12's negotiation: none, `*/*`, `application/*` or the JSON:API type give JSON:API; one
/// that names `text/csv` (or `text/*`) and not the JSON:API type gives CSV; else `None` (`406`).
pub(crate) fn negotiate(accept: Option<&str>) -> Option<Representation> {
    let Some(accept) = accept.filter(|a| !a.trim().is_empty()) else {
        return Some(Representation::JsonApi);
    };
    let ranges: Vec<String> = accept
        .split(',')
        .filter(|range| {
            !range.split(';').skip(1).any(|p| {
                matches!(
                    p.trim().replace(' ', "").as_str(),
                    "q=0" | "q=0.0" | "q=0.00" | "q=0.000"
                )
            })
        })
        .map(|range| range.split(';').next().unwrap_or_default().trim().to_ascii_lowercase())
        .collect();
    let has = |name: &str| ranges.iter().any(|r| r == name);
    if has(JSON_API) {
        Some(Representation::JsonApi)
    } else if has("text/csv") || has("text/*") {
        Some(Representation::Csv)
    } else if has("*/*") || has("application/*") {
        Some(Representation::JsonApi)
    } else {
        None
    }
}

/// One CSV cell (RFC 4180, OWASP CSV injection): quoted, a leading `=`, `+`, `-`, `@`, tab or
/// carriage return prefixed with `'`.
pub(crate) fn cell(text: &str) -> String {
    let neutral = if text.starts_with(['=', '+', '-', '@', '\t', '\r']) {
        format!("'{text}")
    } else {
        text.to_owned()
    };
    format!("\"{}\"", neutral.replace('"', "\"\""))
}

/// The header line.
pub(crate) const HEADER: &str = "row,outcome,action,recordId,errorCodes,errorColumns";

/// One result resource as a CSV line.
pub(crate) fn line(resource: &Value) -> String {
    let attribute = |name: &str| resource.pointer(&format!("/attributes/{name}"));
    let text = |value: Option<&Value>| match value {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(s)) => s.clone(),
        Some(other) => other.to_string(),
    };
    let errors = attribute("errors")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let joined = |key: &str| {
        errors
            .iter()
            .filter_map(|e| e.get(key).and_then(Value::as_str))
            .map(|p| p.trim_start_matches('/').to_owned())
            .collect::<Vec<_>>()
            .join(";")
    };
    [
        text(attribute("row")),
        text(attribute("outcome")),
        text(attribute("action")),
        text(attribute("recordId")),
        joined("code"),
        joined("pointer"),
    ]
    .iter()
    .map(|v| cell(v))
    .collect::<Vec<_>>()
    .join(",")
}

fn with_param(mut params: Vec<(String, String)>, key: &str, value: &str) -> Vec<(String, String)> {
    params.retain(|(k, _)| k != key && !k.starts_with(&format!("{key}[")));
    params.push((key.to_owned(), value.to_owned()));
    params
}

fn json_head(head: &RequestHead) -> RequestHead {
    let mut head = head.clone();
    head.headers.insert(header::ACCEPT, HeaderValue::from_static(JSON_API));
    for precondition in [header::IF_NONE_MATCH, header::IF_MODIFIED_SINCE] {
        head.headers.remove(precondition);
    }
    head
}

/// `GET /{slug}/api/bulk-jobs/{id}/results`.
pub(crate) async fn results(
    State(state): State<BulkJobs>,
    request_id: RequestId,
    head: RequestHead,
    Path((_, id)): Path<(String, String)>,
) -> Response {
    let records = state.records;
    let accept = head
        .headers
        .get(header::ACCEPT)
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned);
    let Some(representation) = negotiate(accept.as_deref()) else {
        let ctx = core_api::records::context(request_id, &head, records.settings());
        return ctx.error(core_api::ApiError::new(
            StatusCode::NOT_ACCEPTABLE,
            "NOT_ACCEPTABLE",
            "the results are application/vnd.api+json or text/csv",
        ));
    };
    let read_head = json_head(&head);
    let job = core_api::records::get_with(
        State(records.clone()),
        request_id.clone(),
        read_head.clone(),
        BULK_JOBS,
        id.clone(),
        &[],
    )
    .await;
    if job.status() != StatusCode::OK {
        return job;
    }
    let mut params = core_api::records::query_params(&head);
    params = with_param(params, "filter[job]", &id);
    params = with_param(params, "sort", "row");
    if representation == Representation::JsonApi {
        if !params.iter().any(|(k, _)| k == "page[size]") {
            params.push(("page[size]".to_owned(), "100".to_owned()));
        }
        return core_api::records::list_with(State(records), request_id, head, BULK_JOB_RESULTS, &params).await;
    }
    params = with_param(params, "page[size]", &CSV_PAGE.to_string());
    let mut out = String::from(HEADER);
    out.push_str("\r\n");
    for number in 1.. {
        let page = with_param(params.clone(), "page[number]", &number.to_string());
        let answer = core_api::records::list_with(
            State(records.clone()),
            request_id.clone(),
            read_head.clone(),
            BULK_JOB_RESULTS,
            &page,
        )
        .await;
        if answer.status() != StatusCode::OK {
            return answer;
        }
        let Ok(body) = axum::body::to_bytes(answer.into_body(), PAGE_LIMIT).await else {
            let ctx = core_api::records::context(request_id, &head, records.settings());
            return ctx.error(core_api::ApiError::internal(&"a results page over its limit"));
        };
        let document: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
        let rows = document
            .get("data")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        for resource in &rows {
            out.push_str(&line(resource));
            out.push_str("\r\n");
        }
        if rows.len() < CSV_PAGE {
            break;
        }
    }
    let disposition = format!("attachment; filename=\"bulk-job-{id}-results.csv\"");
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "text/csv; charset=utf-8; header=present")
        .header(header::CONTENT_DISPOSITION, disposition)
        .header(header::CACHE_CONTROL, "no-store")
        .header(header::X_CONTENT_TYPE_OPTIONS, "nosniff")
        .body(Body::from(out))
        .unwrap_or_else(|_| Response::new(Body::empty()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn csv_cells_are_quoted_and_neutralized() {
        assert_eq!(cell("plain"), "\"plain\"");
        assert_eq!(cell("a\"b"), "\"a\"\"b\"");
        for formula in ["=1+1", "+1", "-1", "@SUM(A1)", "\tx", "\rx"] {
            assert!(cell(formula).starts_with("\"'"), "{formula:?}");
        }
        assert_eq!(cell(""), "\"\"");
        let resource = json!({"attributes": {"row": 3, "outcome": "FAILED", "action": null, "recordId": null,
            "errors": [{"code": "required", "pointer": "/name"}, {"code": "type", "pointer": "/age"}]}});
        assert_eq!(
            line(&resource),
            "\"3\",\"FAILED\",\"\",\"\",\"required;type\",\"name;age\""
        );
    }

    #[test]
    fn accept_negotiation() {
        use Representation::{Csv, JsonApi};
        assert_eq!(negotiate(None), Some(JsonApi));
        assert_eq!(negotiate(Some("*/*")), Some(JsonApi));
        assert_eq!(negotiate(Some("application/*")), Some(JsonApi));
        assert_eq!(negotiate(Some(JSON_API)), Some(JsonApi));
        assert_eq!(negotiate(Some("text/csv")), Some(Csv));
        assert_eq!(negotiate(Some("text/csv, */*;q=0.1")), Some(Csv));
        assert_eq!(negotiate(Some("text/csv, application/vnd.api+json")), Some(JsonApi));
        assert_eq!(negotiate(Some("image/png")), None);
        assert_eq!(negotiate(Some("text/csv;q=0")), None);
    }
}
