//! The routes against the integration stack (kn-dev spec p6/04 → Create, Complete; C3, C6, C7,
//! S2): the completion's checks, the `424` answers and the races.
#![allow(clippy::unwrap_used, clippy::expect_used)]
use crate::it::{Access, PDF, Slot, Stack};
use crate::ops::FilesError;
use crate::settings::CHECK_TIMEOUT;
use crate::store::selftest::Unsafe;
use crate::store::slot::State;
use crate::wire::{ATTACHMENT, wire};
use http::{Method, StatusCode};
use kn_module::testing::Answer;
use serde_json::Value;
use sqlx::postgres::{PgConnectOptions, PgPoolOptions};
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};
use uuid::Uuid;

fn code(answer: &Answer) -> (StatusCode, String) {
    let body = answer.json().unwrap_or(Value::Null);
    (
        answer.status,
        body["errors"][0]["code"]
            .as_str()
            .unwrap_or_default()
            .to_owned(),
    )
}

async fn complete(s: &Stack, id: Uuid) -> Answer {
    let id = wire(ATTACHMENT, id);
    s.route(
        "completions",
        Method::POST,
        &format!("/attachments/{id}/completions"),
        None,
    )
    .await
}

async fn create(s: &Stack, record: &str) -> Answer {
    s.route(
        "attachments",
        Method::POST,
        "/attachments",
        Some(Stack::create_body("cases", record, PDF)),
    )
    .await
}

/// Complete step 2–3: a stored checksum that is not the signed one is `409
/// ATTACHMENT_CHECKSUM_MISMATCH` and the row goes; an object that changes between the `HEAD` and
/// the ranged `GET` is `409 ATTACHMENT_CHANGED` and the row stays `PENDING`.
#[sqlx::test(migrations = false)]
async fn complete_checks_the_stored_checksum_and_the_etag(
    pool: PgPoolOptions,
    connect: PgConnectOptions,
) {
    let s = Stack::new(pool, connect).await;
    let other = s.create("cases", "r1", PDF).await;
    let mut swapped = PDF.to_vec();
    swapped[PDF.len() - 2] = b'X';
    s.store.put(&s.key(other.id), &swapped);
    assert_eq!(
        code(&complete(&s, other.id).await),
        (StatusCode::CONFLICT, "ATTACHMENT_CHECKSUM_MISMATCH".into())
    );
    assert_eq!(s.status(other.id).await.as_deref(), Some("DELETING"));

    let short = s.create("cases", "r1", PDF).await;
    s.store.put(&s.key(short.id), &PDF[..PDF.len() - 1]);
    assert_eq!(
        code(&complete(&s, short.id).await),
        (StatusCode::CONFLICT, "ATTACHMENT_SIZE_MISMATCH".into())
    );
    assert_eq!(s.status(short.id).await.as_deref(), Some("DELETING"));

    let row = s.create("cases", "r1", PDF).await;
    s.store.put(&s.key(row.id), PDF);
    let (reached, release) = s.store.hold_next_get();
    let files = s.files.clone();
    let caller = s.caller();
    let racing = tokio::spawn(async move { files.complete(&caller, row.id).await });
    reached.notified().await;
    // The same bytes again: a new object, a new ETag.
    s.store.put(&s.key(row.id), PDF);
    release.notify_one();
    assert_eq!(racing.await.unwrap().unwrap_err(), FilesError::Changed);
    assert_eq!(s.status(row.id).await.as_deref(), Some("PENDING"));
    let answer = complete(&s, row.id).await;
    assert_eq!(answer.status, StatusCode::OK, "{:?}", answer.json());
    assert_eq!(
        answer.json().unwrap()["data"]["attributes"]["contentType"],
        "application/pdf"
    );
}

/// Create step 3, C3: until the store is configured, on another site and through its self-test,
/// every route that needs it is `424 FILES_STORE_UNAVAILABLE`, and nothing is written.
#[sqlx::test(migrations = false)]
async fn an_unconfigured_or_unsafe_store_is_424(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = Stack::with_slot(pool, connect, &[], Slot::State(State::Unconfigured)).await;
    for state in [
        State::Unconfigured,
        State::SameSite,
        State::Unavailable,
        State::Unsafe(Unsafe::IgnoresChecksum),
        State::Unsafe(Unsafe::IgnoresCondition),
        State::Unsafe(Unsafe::NoStoredChecksum),
        State::Unsafe(Unsafe::MissingIsNot404),
    ] {
        s.files.store_slot().replace(state);
        assert_eq!(
            code(&create(&s, "r1").await),
            (
                StatusCode::FAILED_DEPENDENCY,
                "FILES_STORE_UNAVAILABLE".into()
            )
        );
        let mut admin = s.tdb.admin().await;
        let rows: i64 = sqlx::query_scalar("SELECT count(*) FROM files.attachment")
            .fetch_one(&mut admin)
            .await
            .unwrap();
        assert_eq!(rows, 0);
    }
}

/// S2: a store that fails, and a record-access check that fails or stalls past
/// `files.core.check-timeout-ms`, are `424` (a `5xx` body would be dropped), never allowed, and
/// change nothing.
#[sqlx::test(migrations = false)]
async fn store_and_check_failures_are_424(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = Stack::with(pool, connect, &[(CHECK_TIMEOUT, Value::from(200))]).await;
    let row = s.create("cases", "r1", PDF).await;
    s.store.put(&s.key(row.id), PDF);
    s.store.down.store(true, Ordering::Relaxed);
    assert_eq!(
        code(&complete(&s, row.id).await),
        (
            StatusCode::FAILED_DEPENDENCY,
            "FILES_STORE_UNAVAILABLE".into()
        )
    );
    assert_eq!(s.status(row.id).await.as_deref(), Some("PENDING"));
    s.store.down.store(false, Ordering::Relaxed);

    let calls = s.store.calls();
    for status in [500, 502, 503] {
        s.core.fail.store(status, Ordering::Relaxed);
        assert_eq!(
            code(&create(&s, "r2").await),
            (
                StatusCode::FAILED_DEPENDENCY,
                "FILES_ACCESS_UNAVAILABLE".into()
            )
        );
        assert_eq!(
            code(&complete(&s, row.id).await),
            (
                StatusCode::FAILED_DEPENDENCY,
                "FILES_ACCESS_UNAVAILABLE".into()
            )
        );
    }
    s.core.fail.store(0, Ordering::Relaxed);
    s.core.hang.store(true, Ordering::Relaxed);
    let started = Instant::now();
    assert_eq!(
        code(&create(&s, "r2").await),
        (
            StatusCode::FAILED_DEPENDENCY,
            "FILES_ACCESS_UNAVAILABLE".into()
        )
    );
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "{:?}",
        started.elapsed()
    );
    s.core.hang.store(false, Ordering::Relaxed);
    // No check answered: the store was never asked.
    assert_eq!(s.store.calls(), calls);
    assert_eq!(s.status(row.id).await.as_deref(), Some("PENDING"));
    let mut admin = s.tdb.admin().await;
    let rows: i64 = sqlx::query_scalar("SELECT count(*) FROM files.attachment")
        .fetch_one(&mut admin)
        .await
        .unwrap();
    assert_eq!(rows, 1);
}

/// C7: completing is an update of the parent: a member who may read but not edit the record is
/// `403 ATTACHMENT_PARENT_NOT_EDITABLE`, and one who may not read it is `404`.
#[sqlx::test(migrations = false)]
async fn complete_on_a_read_only_parent_is_403(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = Stack::new(pool, connect).await;
    let row = s.create("cases", "r1", PDF).await;
    s.store.put(&s.key(row.id), PDF);
    s.core.set(
        "cases",
        "r1",
        Access {
            read: true,
            update: false,
            exists: true,
        },
    );
    assert_eq!(
        code(&complete(&s, row.id).await),
        (
            StatusCode::FORBIDDEN,
            "ATTACHMENT_PARENT_NOT_EDITABLE".into()
        )
    );
    assert_eq!(s.status(row.id).await.as_deref(), Some("PENDING"));
    s.core.set(
        "cases",
        "r1",
        Access {
            read: false,
            update: false,
            exists: true,
        },
    );
    assert_eq!(
        code(&complete(&s, row.id).await),
        (StatusCode::NOT_FOUND, "NOT_FOUND".into())
    );
    s.core.set("cases", "r1", Access::default());
    assert_eq!(complete(&s, row.id).await.status, StatusCode::OK);
}

/// Complete step 4: a delete that lands while the completion is checking the object wins; the
/// completion is `404` and the row stays `DELETING`.
#[sqlx::test(migrations = false)]
async fn a_concurrent_delete_wins_over_complete(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = Stack::new(pool, connect).await;
    let row = s.create("cases", "r1", PDF).await;
    s.store.put(&s.key(row.id), PDF);
    let (reached, release) = s.store.hold_next_get();
    let files = s.files.clone();
    let caller = s.caller();
    let racing = tokio::spawn(async move { files.complete(&caller, row.id).await });
    reached.notified().await;
    s.files.delete(&s.caller(), row.id).await.unwrap();
    release.notify_one();
    assert_eq!(racing.await.unwrap().unwrap_err(), FilesError::NotFound);
    assert_eq!(s.status(row.id).await.as_deref(), Some("DELETING"));
    let answer = s
        .route(
            "attachment",
            Method::GET,
            &format!("/attachments/{}", wire(ATTACHMENT, row.id)),
            None,
        )
        .await;
    assert_eq!(code(&answer), (StatusCode::NOT_FOUND, "NOT_FOUND".into()));
}

/// Kn-dev spec p4/16 C9: the list answers `meta.editable`, the parent's `update` decision, so the
/// attachments view hides attach and delete for a member who may read but not edit the record.
#[sqlx::test(migrations = false)]
async fn the_list_answers_whether_the_parent_is_editable(
    pool: PgPoolOptions,
    connect: PgConnectOptions,
) {
    let s = Stack::new(pool, connect).await;
    let list = "/attachments?filter%5Bcollection%5D=cases&filter%5Brecord%5D=r1";
    let editable = |answer: &Answer| answer.json().unwrap()["meta"]["editable"].clone();
    let answer = s.route("attachments", Method::GET, list, None).await;
    assert_eq!(answer.status, StatusCode::OK);
    assert_eq!(editable(&answer), Value::Bool(true));
    s.core.set(
        "cases",
        "r1",
        Access {
            read: true,
            update: false,
            exists: true,
        },
    );
    let answer = s.route("attachments", Method::GET, list, None).await;
    assert_eq!(answer.status, StatusCode::OK);
    assert_eq!(editable(&answer), Value::Bool(false));
}

/// Kn-dev spec p4/16 C9: the `content` route streams a stored attachment's bytes as a download,
/// with its size and the cleaned name; a member who may not read the record is `404` and gets
/// no byte, and an upload not completed yet is not downloadable.
#[sqlx::test(migrations = false)]
async fn content_streams_the_stored_bytes_to_a_reader(
    pool: PgPoolOptions,
    connect: PgConnectOptions,
) {
    let s = Stack::new(pool, connect).await;
    let row = s.stored("cases", "r1", PDF).await;
    let path = format!("/attachments/{}/content", wire(ATTACHMENT, row.id));
    let answer = s.route("content", Method::GET, &path, None).await;
    assert_eq!(answer.status, StatusCode::OK);
    assert_eq!(answer.body.as_ref(), PDF);
    let header = |name: &str| {
        answer
            .headers
            .get(name)
            .and_then(|v| v.to_str().ok())
            .unwrap_or_default()
            .to_owned()
    };
    assert_eq!(header("content-type"), "application/octet-stream");
    assert_eq!(header("content-length"), PDF.len().to_string());
    assert!(
        header("content-disposition").starts_with("attachment;"),
        "{}",
        header("content-disposition")
    );

    s.core.set(
        "cases",
        "r1",
        Access {
            read: false,
            update: false,
            exists: true,
        },
    );
    let refused = s.route("content", Method::GET, &path, None).await;
    assert_eq!(code(&refused), (StatusCode::NOT_FOUND, "NOT_FOUND".into()));
    assert!(!refused.body.windows(PDF.len()).any(|w| w == PDF));

    s.core.set("cases", "r1", Access::default());
    let pending = s.create("cases", "r1", PDF).await;
    let answer = s
        .route(
            "content",
            Method::GET,
            &format!("/attachments/{}/content", wire(ATTACHMENT, pending.id)),
            None,
        )
        .await;
    assert_ne!(answer.status, StatusCode::OK);
}

/// Kn-dev spec p8/05 C9: a delegated call (core signed `caller.via`) reads a stored file, and its
/// audit event names the user and the install it acted through; a delegated `POST` or `DELETE`
/// is `403` and writes nothing.
#[sqlx::test(migrations = false)]
async fn delegated_call_audits_via(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = Stack::new(pool, connect).await;
    let row = s.stored("cases", "r1", PDF).await;
    let via = Uuid::now_v7();
    let before = s.audit_payloads().await.len();
    let path = format!("/attachments/{}/content", wire(ATTACHMENT, row.id));
    let answer = s.route_via(via, "content", Method::GET, &path).await;
    assert_eq!(answer.status, StatusCode::OK);
    assert_eq!(answer.body.as_ref(), PDF);
    let events = s.audit_payloads().await;
    let issued: Vec<&Value> = events[before..]
        .iter()
        .filter(|e| {
            e.to_string()
                .contains("files.attachment.download-link-issued")
        })
        .collect();
    assert_eq!(issued.len(), 1, "{events:?}");
    let text = issued[0].to_string();
    assert!(text.contains(&s.user.to_string()), "{text}");
    assert!(
        text.contains(&format!(r#""via":{{"type":"module","userId":"{via}"}}"#)),
        "{text}"
    );
    let one = format!("/attachments/{}", wire(ATTACHMENT, row.id));
    let deleted = s.route_via(via, "attachment", Method::DELETE, &one).await;
    assert_eq!(deleted.status, StatusCode::FORBIDDEN);
    let created = s
        .route_via(via, "attachments", Method::POST, "/attachments")
        .await;
    assert_eq!(created.status, StatusCode::FORBIDDEN);
    assert_eq!(
        s.audit_payloads().await.len(),
        events.len(),
        "a refused write audits nothing"
    );
}

/// Kn-dev spec p9/06 R56, R61: a file read's audit event names the reader's org node and
/// assignment, the binding core signed into the call's `caller`.
#[sqlx::test(migrations = false)]
async fn file_read_audit_has_the_node(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = Stack::new(pool, connect).await;
    let row = s.stored("cases", "r1", PDF).await;
    let before = s.audit_payloads().await.len();
    let path = format!("/attachments/{}/content", wire(ATTACHMENT, row.id));
    let answer = s.route("content", Method::GET, &path, None).await;
    assert_eq!(answer.status, StatusCode::OK);
    let events = s.audit_payloads().await;
    let issued: Vec<&Value> = events[before..]
        .iter()
        .filter(|e| {
            e.to_string()
                .contains("files.attachment.download-link-issued")
        })
        .collect();
    assert_eq!(issued.len(), 1, "{events:?}");
    let binding = kn_service::assertion::testing::default_binding(s.tenant.as_uuid(), s.user);
    let text = issued[0].to_string();
    assert!(
        text.contains(&format!(r#""orgNode":"{}""#, binding.node)),
        "{text}"
    );
    assert!(
        text.contains(&format!(r#""orgAssignment":"{}""#, binding.assignment)),
        "{text}"
    );
}
