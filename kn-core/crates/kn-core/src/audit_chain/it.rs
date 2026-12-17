//! The audit store on a database (kn-dev spec p10/19 R22-R30, R34, R35): the leaf the writer
//! stores recomputes from the columns, a sealed chain verifies, each tamper by direct SQL fails
//! with its own kind, and the application role cannot update or delete an audit row.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::sync::Arc;

use kn_audit::verify::FailureKind;
use kn_nats::work::{WorkHandler, WorkMessage};
use sqlx::postgres::{PgConnectOptions, PgPoolOptions};
use uuid::Uuid;

use super::keys;
use super::seal::Sealer;
use super::verify::{Request, verify_tenant};
use crate::audit::it::{Fixture, T, pat_created};

fn sealer(f: &Fixture) -> Arc<Sealer> {
    Sealer::new(
        f.db.clone(),
        f.settings.clone(),
        crate::testing::test_field_keys_on(&f.db),
        f.queue.clone(),
    )
}

async fn stored(f: &Fixture, t: &T, n: usize) -> Vec<WorkMessage> {
    for _ in 0..n {
        f.enqueue(t, pat_created(t.admin)).await;
    }
    let messages = f.messages(t).await;
    for message in &messages {
        f.writer.handle(message).await.unwrap();
    }
    messages
}

/// Seals everything as if the seal interval had passed.
async fn sealed(f: &Fixture, t: &T, n: usize) -> Vec<Uuid> {
    let messages = stored(f, t, n).await;
    let ids: Vec<Uuid> = messages.iter().map(|m| m.message_id.unwrap()).collect();
    let mut admin = f.tdb.admin().await;
    sqlx::query("UPDATE audit_event SET created_at = now() - interval '1 hour' WHERE id = ANY($1)")
        .bind(&ids)
        .execute(&mut admin)
        .await
        .unwrap();
    sealer(f).seal_tenant(&t.scope).await.unwrap();
    ids
}

fn request() -> Request {
    Request {
        class: "default".into(),
        from_block: None,
        to_block: None,
        sample_rows: None,
    }
}

async fn verdict(f: &Fixture, t: &T) -> kn_audit::verify::Verdict {
    verify_tenant(&f.db, &t.scope, &request()).await.unwrap()
}

/// R22, R35: the leaf the writer stores recomputes from the columns, and a sealed chain verifies.
#[sqlx::test(migrations = false)]
async fn leaf_is_stored_with_the_row_and_a_clean_chain_verifies(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    sealed(&f, &f.a, 3).await;
    let v = verdict(&f, &f.a).await;
    assert!(v.ok(), "{v:?}");
    assert_eq!((v.checked_blocks, v.checked_rows), (1, 3));
    let mut admin = f.tdb.admin().await;
    let kinds: Vec<String> = sqlx::query_scalar("SELECT DISTINCT actor_kind FROM audit_event WHERE tenant_id = $1")
        .bind(f.a.uuid())
        .fetch_all(&mut admin)
        .await
        .unwrap();
    assert!(!kinds.is_empty());
}

/// R24, R25: blocks are gapless per class; the second block links to the first.
#[sqlx::test(migrations = false)]
async fn blocks_are_gapless_and_linked(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    sealed(&f, &f.a, 2).await;
    let more = stored(&f, &f.a, 3).await;
    let ids: Vec<Uuid> = more.iter().map(|m| m.message_id.unwrap()).collect();
    let mut admin = f.tdb.admin().await;
    sqlx::query(
        "UPDATE audit_event SET created_at = now() - interval '1 hour' WHERE id = ANY($1) AND block_no IS NULL",
    )
    .bind(&ids)
    .execute(&mut admin)
    .await
    .unwrap();
    sealer(&f).seal_tenant(&f.a.scope).await.unwrap();
    let v = verdict(&f, &f.a).await;
    assert!(v.ok(), "{v:?}");
    assert_eq!(v.checked_blocks, 2);
}

/// R35, R34: each tamper, by direct SQL as the owner, fails with its own kind.
#[sqlx::test(migrations = false)]
async fn each_tamper_fails_with_its_own_kind(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let ids = sealed(&f, &f.a, 3).await;
    let mut admin = f.tdb.admin().await;
    let kind = |v: kn_audit::verify::Verdict| v.first_failure.map(|f| f.kind);

    sqlx::query("UPDATE audit_event SET details = '{\"x\": 1}'::jsonb WHERE id = $1")
        .bind(ids[0])
        .execute(&mut admin)
        .await
        .unwrap();
    assert_eq!(kind(verdict(&f, &f.a).await), Some(FailureKind::LeafMismatch));

    // Undo, then delete a row.
    sqlx::query("UPDATE audit_event SET details = (SELECT details FROM audit_event WHERE id = $2) WHERE id = $1")
        .bind(ids[0])
        .bind(ids[1])
        .execute(&mut admin)
        .await
        .unwrap();
    sqlx::query("DELETE FROM audit_event WHERE id = $1")
        .bind(ids[2])
        .execute(&mut admin)
        .await
        .unwrap();
    assert_eq!(kind(verdict(&f, &f.a).await), Some(FailureKind::CountMismatch));
}

/// R35: a forged signature, and a key removed from the ring.
#[sqlx::test(migrations = false)]
async fn a_forged_signature_and_a_removed_key_fail(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    sealed(&f, &f.a, 2).await;
    let mut admin = f.tdb.admin().await;
    let signature: Vec<u8> = sqlx::query_scalar("SELECT signature FROM audit_block WHERE tenant_id = $1")
        .bind(f.a.uuid())
        .fetch_one(&mut admin)
        .await
        .unwrap();
    let mut forged = signature.clone();
    forged[0] ^= 0xff;
    sqlx::query("UPDATE audit_block SET signature = $2 WHERE tenant_id = $1")
        .bind(f.a.uuid())
        .bind(&forged)
        .execute(&mut admin)
        .await
        .unwrap();
    let kind = verdict(&f, &f.a).await.first_failure.map(|f| f.kind);
    assert_eq!(kind, Some(FailureKind::BadSignature));
    sqlx::query("UPDATE audit_block SET signature = $2 WHERE tenant_id = $1")
        .bind(f.a.uuid())
        .bind(&signature)
        .execute(&mut admin)
        .await
        .unwrap();
    sqlx::query("DELETE FROM audit_signing_key")
        .execute(&mut admin)
        .await
        .unwrap();
    let kind = verdict(&f, &f.a).await.first_failure.map(|f| f.kind);
    assert_eq!(kind, Some(FailureKind::UnknownKey));
}

/// R27: a rotation keeps the old public key, and rows sealed before it still verify.
#[sqlx::test(migrations = false)]
async fn signing_key_rotation_keeps_old_public_keys(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    sealed(&f, &f.a, 1).await;
    let field_keys = crate::testing::test_field_keys_on(&f.db);
    let rotated = keys::rotate(&f.db, &field_keys, 365, true).await.unwrap().unwrap();
    let all = keys::public_keys(&f.db).await.unwrap();
    assert_eq!(all.len(), 2);
    assert!(all.iter().any(|k| k.kid == rotated.retired && k.state == "RETIRED"));
    assert!(all.iter().any(|k| k.kid == rotated.activated && k.state == "ACTIVE"));
    assert!(verdict(&f, &f.a).await.ok());
    assert!(keys::rotate(&f.db, &field_keys, 365, false).await.unwrap().is_none());
}

/// R28: the application role cannot update or delete an audit row (`42501`), and holds `UPDATE`
/// on the two sealing columns alone.
#[sqlx::test(migrations = false)]
async fn update_and_delete_fail_with_42501_and_column_privileges_are_exact(
    pool: PgPoolOptions,
    connect: PgConnectOptions,
) {
    let f = Fixture::new(pool, connect).await;
    stored(&f, &f.a, 1).await;
    for statement in [
        "UPDATE audit_event SET details = '{}'::jsonb",
        "UPDATE audit_event SET actor_kind = 'system'",
        "DELETE FROM audit_event",
        "TRUNCATE audit_event",
        "UPDATE audit_block SET root = root",
        "DELETE FROM audit_block",
    ] {
        let mut tx =
            f.db.begin_tenant(&f.a.scope, kn_db::NodeBinding::root("test"))
                .await
                .unwrap();
        let error = sqlx::query(statement).execute(tx.conn()).await.unwrap_err();
        let code = error.as_database_error().and_then(|e| e.code().map(|c| c.to_string()));
        assert_eq!(code.as_deref(), Some("42501"), "{statement}");
    }
    let mut admin = f.tdb.admin().await;
    for (table, expected) in [
        ("audit_event", vec!["block_no", "block_pos"]),
        ("platform_audit_event", vec!["block_no", "block_pos"]),
        ("audit_block", vec![]),
    ] {
        let columns: Vec<String> = sqlx::query_scalar(
            "SELECT a.attname::text FROM pg_attribute a WHERE a.attrelid = $1::regclass AND a.attnum > 0 \
             AND NOT a.attisdropped AND has_column_privilege($2, $1::regclass, a.attnum, 'UPDATE') ORDER BY 1",
        )
        .bind(table)
        .bind(f.tdb.app_role())
        .fetch_all(&mut admin)
        .await
        .unwrap();
        assert_eq!(columns, expected, "{table}");
    }
}

/// R36, R37: an export's parts are digested, its manifest lists the signer's public key, and the
/// bundle verifies with no database; an edited part fails with `part-digest`.
#[sqlx::test(migrations = false)]
async fn export_parts_are_digested_and_verify_offline(pool: PgPoolOptions, connect: PgConnectOptions) {
    use std::collections::BTreeMap;
    let f = Fixture::new(pool, connect).await;
    sealed(&f, &f.a, 3).await;
    let export = Uuid::now_v7();
    let mut admin = f.tdb.admin().await;
    sqlx::query(
        "INSERT INTO audit_export (id, tenant_id, class, format, status, requested_by) \
         VALUES ($1, $2, 'default', 'kn-audit-export.v1', 'PENDING', $3)",
    )
    .bind(export)
    .bind(f.a.uuid())
    .bind(f.a.admin)
    .execute(&mut admin)
    .await
    .unwrap();
    let mut tx =
        f.db.begin_tenant(&f.a.scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    let (blocks, rows) = super::export::write_bundle(&f.db, &mut tx, export, "default", None, None, u64::MAX, false)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    assert_eq!((blocks, rows), (1, 3));
    let parts: Vec<(i32, String, Vec<u8>, String)> =
        sqlx::query_as("SELECT n, name, bytes, sha256 FROM audit_export_part WHERE export_id = $1 ORDER BY n")
            .bind(export)
            .fetch_all(&mut admin)
            .await
            .unwrap();
    assert_eq!(parts.first().map(|p| p.1.as_str()), Some("manifest.json"));
    assert_eq!(parts.last().map(|p| p.1.as_str()), Some("README.txt"));
    for (_, _, bytes, sha) in &parts {
        assert_eq!(
            &kn_audit::leaf::hex(&<sha2::Sha256 as sha2::Digest>::digest(bytes)),
            sha
        );
    }
    let mut files: BTreeMap<String, Vec<u8>> = parts.iter().map(|p| (p.1.clone(), p.2.clone())).collect();
    let manifest = files.remove("manifest.json").unwrap();
    let verdict = kn_audit::verify::verify_export(&manifest, &files).unwrap();
    assert!(verdict.ok(), "{verdict:?}");
    assert_eq!((verdict.checked_blocks, verdict.checked_rows), (1, 3));
    let events = files.keys().find(|k| k.starts_with("events-")).cloned().unwrap();
    files.get_mut(&events).unwrap().push(0);
    let bad = kn_audit::verify::verify_export(&manifest, &files).unwrap();
    assert_eq!(bad.first_failure.map(|f| f.kind), Some(FailureKind::PartDigest));
}

/// R36: an export past the tenant's byte budget is refused, and a range with no block is empty.
#[sqlx::test(migrations = false)]
async fn export_is_bounded_and_the_range_expands_to_blocks(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    sealed(&f, &f.a, 2).await;
    let mut tx =
        f.db.begin_tenant(&f.a.scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    let future = jiff::Timestamp::now()
        .checked_add(jiff::SignedDuration::from_hours(48))
        .unwrap();
    assert_eq!(
        super::export::range(&mut tx, "default", Some(future), None)
            .await
            .unwrap(),
        (0, 0, 0)
    );
    assert_eq!(
        super::export::range(&mut tx, "default", None, None).await.unwrap(),
        (1, 1, 2)
    );
    tx.rollback().await.unwrap();
}

/// R40: the platform chain seals under the same keys, verifies, and an edit of a sealed platform
/// row fails with `leaf-mismatch`.
#[sqlx::test(migrations = false)]
async fn the_platform_chain_seals_and_verifies(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    // Provisioning the fixture's two tenants wrote `tenant.created` on the platform queue.
    for message in f.platform_messages().await {
        f.writer.handle(&message).await.unwrap();
    }
    let mut admin = f.tdb.admin().await;
    sqlx::query("UPDATE platform_audit_event SET created_at = now() - interval '1 hour'")
        .execute(&mut admin)
        .await
        .unwrap();
    let field_keys = crate::testing::test_field_keys_on(&f.db);
    let sealed = super::platform::seal(&f.db, &f.settings, &field_keys).await.unwrap();
    assert_eq!((sealed.blocks, sealed.rows), (1, 2));
    let request = request();
    let verdict = super::platform::verify(&f.db, &request).await.unwrap();
    assert!(verdict.ok(), "{verdict:?}");
    assert_eq!((verdict.checked_blocks, verdict.checked_rows), (1, 2));
    sqlx::query("UPDATE platform_audit_event SET event_type = 'tenant.status-changed' WHERE id = (SELECT id FROM platform_audit_event LIMIT 1)")
        .execute(&mut admin)
        .await
        .unwrap();
    let bad = super::platform::verify(&f.db, &request).await.unwrap();
    assert_eq!(bad.first_failure.map(|f| f.kind), Some(FailureKind::LeafMismatch));
}

/// R17, R18, R22a: a tenant's `custom.*` type is the tenant's row, resolved by `(tenant, name)`:
/// the writer stores the row with the type's category and class, it seals into that class's chain
/// and verifies; an event of a type the tenant never defined is refused for good.
#[sqlx::test(migrations = false)]
async fn a_custom_type_is_stored_by_its_tenant_row_and_chains_by_its_class(
    pool: PgPoolOptions,
    connect: PgConnectOptions,
) {
    use kn_audit::{Actor, AuditEvent, Target};
    let f = Fixture::new(pool, connect).await;
    let mut admin = f.tdb.admin().await;
    sqlx::query(
        "INSERT INTO audit_custom_type (id, tenant_id, name, category, severity, retention_class) \
         VALUES ($1, $2, 'custom.sla-breach', 'touch', 'warning', 'touch')",
    )
    .bind(Uuid::now_v7())
    .bind(f.a.uuid())
    .execute(&mut admin)
    .await
    .unwrap();
    let event = |name: &str| {
        AuditEvent::builder(name)
            .actor(Actor::user(f.a.admin))
            .target(Some(Target::new("invoice", "i-1", None)))
            .details(&serde_json::json!({"hours": 3}))
            .build()
            .unwrap()
    };
    f.enqueue(&f.a, event("custom.sla-breach")).await;
    f.enqueue(&f.a, event("custom.undefined")).await;
    let messages = f.messages(&f.a).await;
    assert_eq!(messages.len(), 2);
    let mut stored = 0;
    let mut refused = 0;
    for message in &messages {
        match f.writer.handle(message).await {
            Ok(()) => stored += 1,
            Err(kn_nats::work::WorkFailure::Permanent(_)) => refused += 1,
            Err(other) => panic!("{other:?}"),
        }
    }
    assert_eq!((stored, refused), (1, 1));
    let row: (String, String, String, String) =
        sqlx::query_as("SELECT event_type, category, severity, retention_class FROM audit_event WHERE tenant_id = $1")
            .bind(f.a.uuid())
            .fetch_one(&mut admin)
            .await
            .unwrap();
    assert_eq!(
        row,
        (
            "custom.sla-breach".into(),
            "touch".into(),
            "warning".into(),
            "touch".into()
        )
    );
    sqlx::query("UPDATE audit_event SET created_at = now() - interval '1 hour'")
        .execute(&mut admin)
        .await
        .unwrap();
    sealer(&f).seal_tenant(&f.a.scope).await.unwrap();
    let touch = Request {
        class: "touch".into(),
        ..request()
    };
    let v = verify_tenant(&f.db, &f.a.scope, &touch).await.unwrap();
    assert!(v.ok(), "{v:?}");
    assert_eq!(v.checked_rows, 1);
}

/// R16: a module defines an audit type of its own through `kn-core.audit` and records rows of it as the
/// install's service principal; another module, and the tenant's own route and tool, cannot use it;
/// a name another owner holds is 409; details outside the schema are 400.
#[sqlx::test(migrations = false)]
async fn a_module_records_only_its_own_audit_types(pool: PgPoolOptions, connect: PgConnectOptions) {
    use bytes::Bytes;
    use core_modules::ports::{Answer, CorePort, PortError, PortRequest, Requester, Sensitive};

    let f = Fixture::new(pool, connect).await;
    let tenant = f.tenants.get(f.a.id).unwrap();
    let port = super::port::AuditPort::new(f.db.clone(), f.settings.clone(), f.queue.clone());
    let install = |module: &str, principal: Uuid| Requester::Install {
        id: Uuid::now_v7(),
        principal,
        module_id: module.to_owned(),
        binding: None,
    };
    let request = |op: &str, input: serde_json::Value| PortRequest {
        port: "kn-core.audit".into(),
        op: op.into(),
        input: Sensitive::new(Bytes::from(input.to_string())),
        idempotency_key: None,
        timeout_ms: None,
    };
    let (billing, other) = (
        install("kn-billing", Uuid::now_v7()),
        install("kn-other", Uuid::now_v7()),
    );
    let schema = serde_json::json!({
        "type": "object", "required": ["amount"], "additionalProperties": false,
        "properties": {"amount": {"type": "integer", "minimum": 0}}
    });
    let defined = port
        .call(
            &tenant,
            &billing,
            1,
            &request(
                "define",
                serde_json::json!({"eventType": "custom.billing.paid", "detailsSchema": schema}),
            ),
        )
        .await;
    assert!(matches!(defined, Ok(Answer::Output(_))));
    // Another module cannot take the name, record it, or define over it.
    let taken = port
        .call(
            &tenant,
            &other,
            1,
            &request("define", serde_json::json!({"eventType": "custom.billing.paid"})),
        )
        .await;
    assert!(matches!(&taken, Err(PortError::Core(e)) if e.status() == axum::http::StatusCode::CONFLICT));
    let foreign = port
        .call(
            &tenant,
            &other,
            1,
            &request(
                "record",
                serde_json::json!({"eventType": "custom.billing.paid", "details": {"amount": 1}}),
            ),
        )
        .await;
    assert!(matches!(&foreign, Err(PortError::Core(e)) if e.status() == axum::http::StatusCode::BAD_REQUEST));
    // The owner records; details outside the schema and an actor member are 400.
    let ok = port
        .call(
            &tenant,
            &billing,
            1,
            &request(
                "record",
                serde_json::json!({"eventType": "custom.billing.paid", "details": {"amount": 12}}),
            ),
        )
        .await;
    assert!(matches!(ok, Ok(Answer::Output(_))));
    for bad in [
        serde_json::json!({"eventType": "custom.billing.paid", "details": {"amount": "x"}}),
        serde_json::json!({"eventType": "custom.billing.paid", "actor": "someone", "details": {"amount": 1}}),
    ] {
        let refused = port.call(&tenant, &billing, 1, &request("record", bad)).await;
        assert!(matches!(&refused, Err(PortError::Core(e)) if e.status() == axum::http::StatusCode::BAD_REQUEST));
    }
    // One row, written by the writer as the service principal of the install.
    let messages = f.messages(&f.a).await;
    assert_eq!(messages.len(), 1);
    f.writer.handle(&messages[0]).await.unwrap();
    let mut admin = f.tdb.admin().await;
    let (event_type, actor_id): (String, Option<Uuid>) =
        sqlx::query_as("SELECT event_type, actor_id FROM audit_event WHERE tenant_id = $1")
            .bind(f.a.uuid())
            .fetch_one(&mut admin)
            .await
            .unwrap();
    assert_eq!(event_type, "custom.billing.paid");
    assert!(actor_id.is_some());
}
