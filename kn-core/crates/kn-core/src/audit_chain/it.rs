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
        Arc::new(core_protection::FieldKeys::new([7; 32], Vec::new()).unwrap()),
        f.queue.outbox().clone(),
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
    let field_keys = core_protection::FieldKeys::new([7; 32], Vec::new()).unwrap();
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
