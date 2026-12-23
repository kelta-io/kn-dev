//! The engine of kn-dev spec p10/02 over a fake [`Runner`]: parsing, `lid` resolution, order,
//! skipping, the error cap, the row cap, and where an error points.

#![allow(clippy::unwrap_used)]

use std::collections::BTreeMap;

use axum::http::StatusCode;
use serde_json::{Value, json};

use super::*;

const LIMITS: Limits = Limits {
    operations: 100,
    written: 1000,
    errors: 50,
};

fn parsed(document: &Value) -> Vec<Operation> {
    parse(document.to_string().as_bytes(), 100).unwrap()
}

fn faults(document: &Value) -> Vec<(String, String)> {
    let error = parse(document.to_string().as_bytes(), 100).unwrap_err();
    error
        .error_objects()
        .iter()
        .map(|e| {
            let pointer = match e.source() {
                Some(Source::Pointer(p)) => p.clone(),
                _ => String::new(),
            };
            (e.code().to_owned(), pointer)
        })
        .collect()
}

/// A runner that answers by a script and notes what it ran, in order.
#[derive(Default)]
struct Fake {
    ran: Vec<String>,
    /// Collections that fail, with the status.
    fail: BTreeMap<String, StatusCode>,
    rows: u64,
    next: u32,
    /// Collections whose writes report a warning.
    warn: Vec<String>,
}

impl Runner for Fake {
    fn run<'a>(&'a mut self, step: Step<'a>) -> BoxFuture<'a, Result<Stepped, ApiError>> {
        Box::pin(async move {
            let what = match &step.operation {
                ToolOperation::Create(body) => {
                    format!("add {} {}", step.collection, String::from_utf8_lossy(body))
                }
                ToolOperation::Update(id, _) => format!("update {} {id}", step.collection),
                ToolOperation::Delete(id) => format!("remove {} {id}", step.collection),
                _ => unreachable!(),
            };
            self.ran.push(what);
            if let Some(status) = self.fail.get(step.collection) {
                return Err(ApiError::new(*status, "VALIDATION_FAILED", "no"));
            }
            self.next += 1;
            let id = match &step.operation {
                ToolOperation::Create(_) => format!("id-{}", self.next),
                ToolOperation::Update(id, _) | ToolOperation::Delete(id) => id.clone(),
                _ => unreachable!(),
            };
            Ok(Stepped {
                id: Some(id.clone()),
                resource: Some(json!({"type": step.collection, "id": id})),
                written: self.rows.max(1),
                warnings: self
                    .warn
                    .iter()
                    .filter(|collection| collection.as_str() == step.collection)
                    .map(|_| RuleWarning {
                        rule: "soft".into(),
                        message: "Unusually high".into(),
                        field: Some("amount".into()),
                    })
                    .collect(),
            })
        })
    }
}

fn add(kind: &str, lid: &str) -> Value {
    json!({"op": "add", "data": {"type": kind, "lid": lid, "attributes": {"name": lid}}})
}

fn add_with(kind: &str, lid: &str, link: &str, to: &str) -> Value {
    json!({"op": "add", "data": {"type": kind, "lid": lid, "relationships": {"parent": {"data": {"type": to, "lid": link}}}}})
}

/// R5: the operations run in the request's order, each once, and a later one sees the id an
/// earlier add gave its lid.
#[tokio::test]
async fn runs_in_order_and_never_reorders() {
    let operations = parsed(&json!({"atomic:operations": [
        add("orders", "o1"),
        add_with("lines", "l1", "o1", "orders"),
        {"op": "update", "ref": {"type": "orders", "lid": "o1"}, "data": {"type": "orders", "attributes": {"note": "x"}}},
        {"op": "remove", "ref": {"type": "lines", "lid": "l1"}},
    ]}));
    let mut fake = Fake::default();
    let finished = run(&operations, LIMITS, &mut fake).await.unwrap();
    assert!(finished.failed.is_empty() && finished.skipped.is_empty());
    assert_eq!(fake.ran.len(), 4);
    assert!(fake.ran[0].starts_with("add orders"));
    assert!(fake.ran[1].starts_with("add lines"));
    assert!(fake.ran[1].contains(r#""id":"id-1""#), "{}", fake.ran[1]);
    assert_eq!(fake.ran[2], "update orders id-1");
    assert_eq!(fake.ran[3], "remove lines id-2");
    assert_eq!(finished.touched.len(), 4);
    assert_eq!(finished.touched[0].change, Change::Add);
    assert_eq!(finished.touched[3].change, Change::Remove);
}

/// R12: a failed add's dependants are skipped and named; the others are still checked.
#[tokio::test]
async fn skips_dependants_of_a_failed_add() {
    let operations = parsed(&json!({"atomic:operations": [
        add("orders", "o1"),
        add_with("lines", "l1", "o1", "orders"),
        add("notes", "n1"),
        {"op": "update", "ref": {"type": "lines", "lid": "l1"}, "data": {"type": "lines"}},
    ]}));
    let mut fake = Fake::default();
    fake.fail.insert("orders".into(), StatusCode::BAD_REQUEST);
    let finished = run(&operations, LIMITS, &mut fake).await.unwrap();
    assert_eq!(finished.failed.len(), 1);
    assert_eq!(finished.skipped, vec![1, 3]);
    assert_eq!(fake.ran.len(), 2, "the independent add still ran: {:?}", fake.ran);
}

/// R12: past `atomic.max-errors` the pass stops and says so.
#[tokio::test]
async fn error_cap_truncates() {
    let items: Vec<Value> = (0..10).map(|i| add("orders", &format!("o{i}"))).collect();
    let operations = parsed(&json!({ "atomic:operations": items }));
    let mut fake = Fake::default();
    fake.fail.insert("orders".into(), StatusCode::BAD_REQUEST);
    let finished = run(&operations, Limits { errors: 3, ..LIMITS }, &mut fake)
        .await
        .unwrap();
    assert_eq!(finished.failed.len(), 3);
    assert!(finished.truncated);
    assert_eq!(fake.ran.len(), 3);
}

/// R21: a server fault ends the request as that fault.
#[tokio::test]
async fn a_server_fault_aborts() {
    let operations = parsed(&json!({"atomic:operations": [add("orders", "o1"), add("notes", "n1")]}));
    let mut fake = Fake::default();
    fake.fail.insert("orders".into(), StatusCode::SERVICE_UNAVAILABLE);
    let aborted = run(&operations, LIMITS, &mut fake).await.unwrap_err();
    assert!(matches!(aborted, Aborted::Fault { index: 0, .. }));
    assert_eq!(fake.ran.len(), 1);
}

/// R20: more written rows than the cap is `ATOMIC_TOO_LARGE`, with the limit.
#[tokio::test]
async fn the_row_cap_refuses() {
    let operations =
        parsed(&json!({"atomic:operations": [add("orders", "o1"), add("orders", "o2"), add("orders", "o3")]}));
    let mut fake = Fake {
        rows: 400,
        ..Fake::default()
    };
    let aborted = run(&operations, LIMITS, &mut fake).await.unwrap_err();
    assert!(matches!(aborted, Aborted::TooLarge { limit: 1000 }));
    let error = too_large(1000);
    assert_eq!(error.status(), StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(error.error_objects()[0].code(), ATOMIC_TOO_LARGE);
}

/// R2: the bounds, with the pointer and the limit.
#[test]
fn the_document_is_bounded() {
    assert_eq!(
        faults(&json!({"atomic:operations": []})),
        vec![("minItems".into(), "/atomic:operations".into())]
    );
    assert_eq!(
        faults(&json!({})),
        vec![("required".into(), "/atomic:operations".into())]
    );
    let many: Vec<Value> = (0..101).map(|i| add("orders", &format!("o{i}"))).collect();
    assert_eq!(
        faults(&json!({ "atomic:operations": many })),
        vec![("maxItems".into(), "/atomic:operations".into())]
    );
}

/// R3: every structural fault at once, each at its own operation's pointer.
#[test]
fn structural_faults_are_all_reported() {
    let found = faults(&json!({"atomic:operations": [
        {"data": {"type": "orders"}},
        {"op": "merge", "data": {"type": "orders"}},
        {"op": "add", "href": "/orders", "data": {"type": "orders"}},
        {"op": "update", "ref": {"type": "orders", "id": "1", "relationship": "lines"}, "data": {"type": "orders"}},
        {"op": "add", "data": {"type": "orders", "id": "7"}},
    ]}));
    assert!(
        found.contains(&("required".into(), "/atomic:operations/0/op".into())),
        "{found:?}"
    );
    assert!(
        found.contains(&("enum".into(), "/atomic:operations/1/op".into())),
        "{found:?}"
    );
    assert!(
        found.contains(&(UNSUPPORTED_OPERATION.into(), "/atomic:operations/2/href".into())),
        "{found:?}"
    );
    assert!(
        found.contains(&(
            UNSUPPORTED_OPERATION.into(),
            "/atomic:operations/3/ref/relationship".into()
        )),
        "{found:?}"
    );
    assert!(
        found.contains(&("CLIENT_ID_UNSUPPORTED".into(), "/atomic:operations/4/data/id".into())),
        "{found:?}"
    );
}

/// R4: a lid is declared once, before use, and keeps its type.
#[test]
fn lids_are_checked_statically() {
    let found = faults(&json!({"atomic:operations": [
        add("orders", "o1"),
        add("orders", "o1"),
        add_with("lines", "l1", "later", "orders"),
        {"op": "update", "ref": {"type": "notes", "lid": "o1"}, "data": {"type": "notes"}},
        add("orders", "bad lid!"),
    ]}));
    assert!(
        found.contains(&(LID_DUPLICATE.into(), "/atomic:operations/1/data/lid".into())),
        "{found:?}"
    );
    assert!(
        found.contains(&(
            LID_UNRESOLVED.into(),
            "/atomic:operations/2/data/relationships/parent/data".into()
        )),
        "{found:?}"
    );
    assert!(found.iter().any(|(code, _)| code == "TYPE_CONFLICT"), "{found:?}");
    assert!(
        found.contains(&("pattern".into(), "/atomic:operations/4/data/lid".into())),
        "{found:?}"
    );
}

/// R13: a write's own pointer is prefixed by its operation's place; an error with none points at
/// the operation; `meta.operation` and `meta.lid` are added; and a flow's tool shape is mapped.
#[test]
fn errors_are_located() {
    let operations = parsed(&json!({"atomic:operations": [add("orders", "o1")]}));
    let own = ApiError::of(
        ErrorObject::new(StatusCode::BAD_REQUEST, "required", "x")
            .with_source(Source::Pointer("/data/attributes/name".into())),
    );
    let located = locate(&operations[0], own, Style::Document);
    let object = &located.error_objects()[0];
    assert!(matches!(object.source(), Some(Source::Pointer(p)) if p == "/atomic:operations/0/data/attributes/name"));
    let rendered = object.to_value(&kn_jsonapi::ErrorMeta::default());
    assert_eq!(rendered["meta"]["operation"], 0);
    assert_eq!(rendered["meta"]["lid"], "o1");
    let own = ApiError::of(
        ErrorObject::new(StatusCode::BAD_REQUEST, "required", "x")
            .with_source(Source::Pointer("/data/attributes/name".into())),
    );
    let located = locate(&operations[0], own, Style::Tool);
    assert!(
        matches!(located.error_objects()[0].source(), Some(Source::Pointer(p)) if p == "/operations/0/attributes/name")
    );
    let approval = ApiError::of(ErrorObject::new(StatusCode::FORBIDDEN, NEEDS_APPROVAL, "x"));
    let located = locate(&operations[0], approval, Style::Document);
    assert_eq!(
        located.error_objects()[0].to_value(&kn_jsonapi::ErrorMeta::default())["meta"]["operation"],
        "atomic-operations"
    );
}

/// R24: a definition change next to data writes is refused; alone it is not.
#[test]
fn definitions_do_not_mix_with_data() {
    let mixed = parsed(&json!({"atomic:operations": [add("orders", "o1"), add("fields", "f1")]}));
    let error = ddl_mixed(&mixed).unwrap();
    assert_eq!(error.error_objects()[0].code(), ATOMIC_DDL_MIXED);
    let alone = parsed(&json!({"atomic:operations": [add("fields", "f1")]}));
    assert!(ddl_mixed(&alone).is_none());
}

/// R18: the digest is of the canonical body, so key order and spacing do not matter.
#[test]
fn the_digest_is_canonical() {
    let a = json!({"atomic:operations": [{"op": "add", "data": {"type": "orders", "attributes": {"a": 1, "b": 2}}}]});
    let b: Value = serde_json::from_str(
        r#"{ "atomic:operations": [ {"data": {"attributes": {"b": 2, "a": 1}, "type": "orders"}, "op": "add"} ] }"#,
    )
    .unwrap();
    assert_eq!(digest(&a), digest(&b));
    assert_ne!(digest(&a), digest(&json!({"atomic:operations": []})));
    assert_eq!(digest(&a).len(), 64);
}

/// R16: the key header is 1 to 128 safe characters, sent once.
#[test]
fn the_key_is_checked() {
    let with = |value: &str| {
        let mut headers = HeaderMap::new();
        headers.insert(IDEMPOTENCY_HEADER, HeaderValue::from_str(value).unwrap());
        idempotency_key(&headers)
    };
    assert_eq!(with("abc-1.2_3:4").unwrap().as_deref(), Some("abc-1.2_3:4"));
    assert!(with("has space").is_err());
    assert!(with(&"k".repeat(129)).is_err());
    assert!(idempotency_key(&HeaderMap::new()).unwrap().is_none());
}

/// R1: the extension is required on this route.
#[test]
fn the_extension_is_required() {
    let mut headers = HeaderMap::new();
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/vnd.api+json"),
    );
    assert!(!carries_ext(&headers));
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/vnd.api+json; ext=\"https://jsonapi.org/ext/atomic\""),
    );
    assert!(carries_ext(&headers));
}

/// R25: the flow tool's input is the same operations, with pointers into its own shape.
#[test]
fn the_tool_input_parses_as_the_document() {
    let operations = parse_tool(
        &json!({"operations": [
            {"op": "add", "collection": "orders", "lid": "o1", "attributes": {"name": "a"}},
            {"op": "add", "collection": "lines", "lid": "l1", "references": {"parent": {"type": "orders", "lid": "o1"}}},
            {"op": "update", "collection": "orders", "lid": "o1", "attributes": {"name": "b"}},
        ]}),
        100,
    )
    .unwrap();
    assert_eq!(operations.len(), 3);
    assert_eq!(operations[2].target, Some(Target::Lid("o1".into())));
    let error = parse_tool(&json!({"operations": [{"op": "merge", "collection": "orders"}]}), 100).unwrap_err();
    assert!(matches!(error.error_objects()[0].source(), Some(Source::Pointer(p)) if p == "/operations/0/op"));
}

/// Kn-dev spec p8/32 R13a: each result carries its write's warnings; a compact replay drops them.
#[tokio::test]
async fn results_carry_warnings() {
    let operations = parsed(&json!({"atomic:operations": [add("orders", "o1"), add("notes", "n1")]}));
    let mut fake = Fake {
        warn: vec!["notes".into()],
        ..Fake::default()
    };
    let finished = run(&operations, LIMITS, &mut fake).await.unwrap();
    let document = results(2, &finished.resources, &finished.warnings, Map::new());
    assert_eq!(document["atomic:results"][0].get("meta"), None);
    assert_eq!(
        document["atomic:results"][1]["meta"],
        json!({"validationWarnings": [{"rule": "soft", "message": "Unusually high", "field": "amount"}]})
    );
    let compacted = compact(&document);
    assert_eq!(compacted["atomic:results"][1].get("meta"), None);
    assert_eq!(compacted["atomic:results"][1]["data"]["type"], "notes");
}
