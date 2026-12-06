//! `GET /{slug}/api/bulk-jobs/{id}/results` (spec p6/09 C12): the job's results, once the job
//! reads as the caller (else that read's `403` or `404`). JSON:API by default: the generic list
//! of `bulk-job-results` with `filter[job]` forced, ordered by `row`, `page[size]` 100 unless
//! asked (the list's page cap applies). CSV when `Accept` names `text/csv` and not the JSON:API
//! type: the same list read page by page, following `links.next` (the list caps the 1000 asked),
//! so the same per-reader view (C22), every cell quoted and a formula's first character
//! neutralized. The CSV is streamed: the first page is read before the answer starts (its
//! refusal is the answer), then each page is sent as it is read, one page in memory at a time; a
//! later page that fails cuts the answer off. `406` when neither is acceptable.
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
    // The first page is read before the answer starts, so its refusal is the answer's status.
    let reader = Pages {
        records: records.clone(),
        request_id: request_id.clone(),
        head: read_head,
        params,
    };
    let first = match reader.page(1).await {
        Ok(rows) => rows,
        Err(PageError::Answer(answer)) => return *answer,
        Err(PageError::TooLarge) => {
            let ctx = core_api::records::context(request_id, &head, records.settings());
            return ctx.error(core_api::ApiError::internal(&"a results page over its limit"));
        }
    };
    let disposition = format!("attachment; filename=\"bulk-job-{id}-results.csv\"");
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "text/csv; charset=utf-8; header=present")
        .header(header::CONTENT_DISPOSITION, disposition)
        .header(header::CACHE_CONTROL, "no-store")
        .header(header::X_CONTENT_TYPE_OPTIONS, "nosniff")
        .body(Body::from_stream(reader.stream(first)))
        .unwrap_or_else(|_| Response::new(Body::empty()))
}

/// A page read that did not answer rows.
enum PageError {
    /// The list's own non-`200` answer.
    Answer(Box<Response>),
    /// A page over [`PAGE_LIMIT`] bytes.
    TooLarge,
}

/// The CSV's page reads (C12): the generic list as the caller, one page in memory at a time.
struct Pages {
    records: core_api::RecordsState<core_authz::RecordGate>,
    request_id: RequestId,
    head: RequestHead,
    params: Vec<(String, String)>,
}

impl Pages {
    /// Page `number`'s result resources, and whether the list links a next page. The list caps
    /// `page[size]` at the collection's own limit, so the next page is the answer's
    /// `links.next`, never inferred from the count.
    async fn page(&self, number: usize) -> Result<(Vec<Value>, bool), PageError> {
        let page = with_param(self.params.clone(), "page[number]", &number.to_string());
        let answer = core_api::records::list_with(
            State(self.records.clone()),
            self.request_id.clone(),
            self.head.clone(),
            BULK_JOB_RESULTS,
            &page,
        )
        .await;
        if answer.status() != StatusCode::OK {
            return Err(PageError::Answer(Box::new(answer)));
        }
        let body = axum::body::to_bytes(answer.into_body(), PAGE_LIMIT)
            .await
            .map_err(|_| PageError::TooLarge)?;
        let document: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
        let next = document.pointer("/links/next").is_some_and(|next| !next.is_null());
        let rows = match document {
            Value::Object(mut document) => match document.remove("data") {
                Some(Value::Array(rows)) => rows,
                _ => Vec::new(),
            },
            _ => Vec::new(),
        };
        Ok((rows, next))
    }

    /// The CSV as a stream of chunks: the header and `first`'s lines, then each later page's
    /// lines as it is read, until a page links no next one. A later page that fails ends the
    /// stream with an error, so the response is cut off rather than ending as a complete file.
    fn stream(
        self,
        (first, more): (Vec<Value>, bool),
    ) -> impl futures::Stream<Item = Result<axum::body::Bytes, std::io::Error>> + Send + 'static {
        let mut chunk = String::from(HEADER);
        chunk.push_str("\r\n");
        let more = more && !first.is_empty();
        push_lines(&mut chunk, &first);
        let state = (self, Some(chunk), more.then_some(2_usize));
        futures::stream::unfold(state, |(pages, ready, next)| async move {
            if let Some(chunk) = ready {
                return Some((Ok(axum::body::Bytes::from(chunk)), (pages, None, next)));
            }
            let number = next?;
            match pages.page(number).await {
                Ok((rows, more)) => {
                    let mut chunk = String::new();
                    push_lines(&mut chunk, &rows);
                    let next = (more && !rows.is_empty()).then_some(number + 1);
                    Some((Ok(axum::body::Bytes::from(chunk)), (pages, None, next)))
                }
                Err(_) => {
                    tracing::warn!(
                        page = number,
                        "bulk results: a later CSV page failed; the answer is cut off"
                    );
                    let error = std::io::Error::other("a results page could not be read");
                    Some((Err(error), (pages, None, None)))
                }
            }
        })
    }
}

/// Appends each resource's CSV line.
fn push_lines(out: &mut String, rows: &[Value]) {
    for resource in rows {
        out.push_str(&line(resource));
        out.push_str("\r\n");
    }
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
