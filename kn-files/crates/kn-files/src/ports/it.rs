//! The port `kn-files.attachments` against the integration stack (kn-dev spec p6/04 C9).
#![allow(clippy::unwrap_used, clippy::expect_used)]
use super::port_error;
use crate::it::{Access, PDF, Stack, sha256_hex};
use crate::ops::FilesError;
use kn_module::ports::PortError;
use kn_module::testing::Answer;
use serde_json::{Value, json};
use sqlx::postgres::{PgConnectOptions, PgPoolOptions};
use uuid::Uuid;

fn create_input(record: &str) -> Value {
    json!({"collection": "cases", "record": record, "name": "scan.pdf", "size": PDF.len(),
        "declaredType": "application/pdf", "sha256": sha256_hex(PDF)})
}

fn output(answer: &Answer) -> Value {
    let body = answer.json().unwrap();
    assert!(body.get("error").is_none(), "{body}");
    body["output"].clone()
}

fn error(answer: &Answer) -> (String, String) {
    let body = answer.json().unwrap();
    (
        body["error"]["name"]
            .as_str()
            .unwrap_or_default()
            .to_owned(),
        body["error"]["cause"]
            .as_str()
            .unwrap_or_default()
            .to_owned(),
    )
}

/// R13, C9: the module's own principal is the creator; core's check on its assertion decides
/// which records it may attach to, and a record it may not read is `Files.NotFound` for every
/// operation, its rows included.
#[sqlx::test(migrations = false)]
async fn a_module_attaches_to_its_own_record_and_not_to_others(
    pool: PgPoolOptions,
    connect: PgConnectOptions,
) {
    let s = Stack::new(pool, connect).await;
    let principal = Uuid::now_v7();
    let users = s.stored("cases", "theirs", PDF).await;
    s.core.set(
        "cases",
        "theirs",
        Access {
            read: false,
            update: false,
            exists: true,
        },
    );
    s.core.set(
        "cases",
        "seen",
        Access {
            read: true,
            update: false,
            exists: true,
        },
    );

    let created = output(&s.port(principal, "create", create_input("mine")).await);
    let wire_id = created["id"].as_str().unwrap();
    let id = crate::wire::stored(crate::wire::ATTACHMENT, wire_id).unwrap();
    assert_eq!(created["status"], "PENDING");
    assert_eq!(created["upload"]["method"], "PUT");
    assert!(created.get("key").is_none() && created.get("objectKey").is_none());
    let mut admin = s.tdb.admin().await;
    let (kind, by): (String, Uuid) =
        sqlx::query_as("SELECT created_by_type, created_by_id FROM files.attachment WHERE id = $1")
            .bind(id)
            .fetch_one(&mut admin)
            .await
            .unwrap();
    assert_eq!((kind.as_str(), by), ("module", principal));
    s.store.put(&s.key(id), PDF);
    let stored = output(&s.port(principal, "complete", json!({"id": wire_id})).await);
    assert_eq!(stored["status"], "STORED");
    let link = output(
        &s.port(principal, "download-link", json!({"id": wire_id}))
            .await,
    );
    assert!(
        link["url"]
            .as_str()
            .unwrap()
            .starts_with("https://store.test/")
    );

    assert_eq!(
        error(&s.port(principal, "create", create_input("theirs")).await).0,
        "Files.NotFound"
    );
    assert_eq!(
        error(&s.port(principal, "create", create_input("seen")).await).0,
        "Files.Forbidden"
    );
    for op in ["get", "complete", "download-link", "delete"] {
        assert_eq!(
            error(
                &s.port(
                    principal,
                    op,
                    json!({"id": crate::wire::wire(crate::wire::ATTACHMENT, users.id)})
                )
                .await
            )
            .0,
            "Files.NotFound",
            "{op}"
        );
    }
    let list = s
        .port(
            principal,
            "list",
            json!({"collection": "cases", "record": "theirs"}),
        )
        .await;
    assert_eq!(error(&list).0, "Files.NotFound");
    assert_eq!(s.status(users.id).await.as_deref(), Some("STORED"));
    let listed = output(
        &s.port(
            principal,
            "list",
            json!({"collection": "cases", "record": "mine"}),
        )
        .await,
    );
    assert_eq!(listed["attachments"].as_array().unwrap().len(), 1);
    output(&s.port(principal, "delete", json!({"id": wire_id})).await);
    assert_eq!(s.status(id).await.as_deref(), Some("DELETING"));
}

/// C9: every [`FilesError`] has its `Files.*` name (kn-files' own failure is the broker's
/// `503`), and the input is checked at the port's own pointers.
#[sqlx::test(migrations = false)]
async fn the_port_maps_every_error(pool: PgPoolOptions, connect: PgConnectOptions) {
    let cases = [
        (FilesError::NotFound, "Files.NotFound"),
        (FilesError::ParentNotEditable, "Files.Forbidden"),
        (
            FilesError::Invalid {
                code: "pattern",
                pointer: "/data/attributes/sha256",
            },
            "Files.Invalid",
        ),
        (
            FilesError::TypeNotAllowed { sniffed: None },
            "Files.TypeNotAllowed",
        ),
        (FilesError::TooLarge { limit: 1 }, "Files.TooLarge"),
        (FilesError::LimitReached { limit: 1 }, "Files.LimitReached"),
        (FilesError::StorageFull { limit: 1 }, "Files.StorageFull"),
        (FilesError::NotUploaded, "Files.NotUploaded"),
        (FilesError::SizeMismatch, "Files.Invalid"),
        (FilesError::ChecksumMismatch, "Files.Invalid"),
        (FilesError::Changed, "Files.Invalid"),
        (FilesError::NotStored, "Files.Invalid"),
        (FilesError::StoreUnavailable, "Files.Unavailable"),
        (FilesError::AccessUnavailable, "Files.Unavailable"),
    ];
    for (error, name) in cases {
        match port_error(&error) {
            PortError::Business { name: got, .. } => assert_eq!(got, name, "{error:?}"),
            PortError::Unavailable => panic!("{error:?} is a business error"),
        }
    }
    assert!(matches!(
        port_error(&FilesError::Unavailable),
        PortError::Unavailable
    ));
    let PortError::Business { cause, .. } = port_error(&FilesError::Invalid {
        code: "pattern",
        pointer: "/data/attributes/sha256",
    }) else {
        panic!("business");
    };
    assert_eq!(cause.as_deref(), Some("pattern at /sha256"));

    let s = Stack::new(pool, connect).await;
    let principal = Uuid::now_v7();
    let mut bad = create_input("mine");
    bad["sha256"] = json!("nothex");
    assert_eq!(
        error(&s.port(principal, "create", bad).await),
        ("Files.Invalid".into(), "pattern at /sha256".into())
    );
    assert_eq!(
        error(&s.port(principal, "get", json!({})).await),
        ("Files.Invalid".into(), "required at /id".into())
    );
    let created = output(&s.port(principal, "create", create_input("mine")).await);
    let id = created["id"].clone();
    assert_eq!(
        error(&s.port(principal, "complete", json!({"id": id})).await).0,
        "Files.NotUploaded"
    );
    assert_eq!(
        error(&s.port(principal, "download-link", json!({"id": id})).await),
        ("Files.Invalid".into(), "ATTACHMENT_NOT_STORED".into())
    );
}
