#![allow(clippy::unwrap_used, clippy::expect_used)]
//! DB tests of the channel pipeline's storage (kn-dev spec p10/13 §6): usage windows, collapse,
//! idempotency, receipts, the worker's claim, terminal clears and the retention jobs.

use super::*;
use crate::channels::{Status, store as channel_store};
use crate::settings::ChannelLimits;
use crate::store::tests::{Stack, setup};
use kn_db::TenantScope;
use rust_decimal::Decimal;
use serde_json::json;
use sqlx::postgres::{PgConnectOptions, PgPoolOptions};

async fn user(stack: &Stack, scope: &TenantScope) -> Uuid {
    let id = Uuid::now_v7();
    let mut admin = stack.tdb.admin().await;
    sqlx::query("INSERT INTO public.platform_user(id,tenant_id,email,user_type,status,updated_at) VALUES($1,$2,$3,'INTERNAL','ACTIVE',now())")
        .bind(id).bind(scope.id().as_uuid()).bind(format!("{id}@example.com"))
        .execute(&mut admin).await.unwrap();
    id
}

async fn tx<'a>(stack: &'a Stack, scope: &TenantScope) -> kn_db::TenantTx<'a> {
    stack
        .db
        .begin_tenant(scope, kn_db::NodeBinding::root("test"))
        .await
        .unwrap()
}

fn limits(per_hour: Option<u64>, cost: Option<&str>) -> ChannelLimits {
    ChannelLimits {
        per_hour,
        per_day: None,
        cost_per_day: cost.map(|c| c.parse().unwrap()),
        per_user_per_day: 0,
    }
}

fn row<'a>(
    id: Uuid,
    recipient: Uuid,
    status: Status,
    payload: Option<&'a Value>,
) -> store::Row<'a> {
    store::Row {
        id,
        notification: Uuid::now_v7(),
        channel: "sms",
        recipient: Some(recipient),
        target: None,
        category: "account",
        template_key: "a.b",
        locale: "en",
        version: 1,
        status,
        skip_reason: None,
        last_error: None,
        provider: None,
        units: 1,
        mask: Some("+1***67"),
        payload,
        not_before: None,
        sent_by: None,
        record: None,
        org_node: None,
        unlisted: false,
    }
}

/// R49 `two_pods_share_one_window`: two sessions counting at once never pass the cap, and the
/// count is exactly the cap; a window's cost cap refuses the next one.
#[sqlx::test(migrations = false)]
async fn two_pods_share_one_window(pool: PgPoolOptions, connect: PgConnectOptions) {
    let stack = setup(pool, connect).await;
    let caps = limits(Some(3), None);
    let mut handles = Vec::new();
    for _ in 0..2 {
        let (db, scope, caps) = (stack.db.clone(), stack.a.clone(), caps);
        handles.push(tokio::spawn(async move {
            let mut counted = 0;
            for _ in 0..3 {
                let mut tx = db
                    .begin_tenant(&scope, kn_db::NodeBinding::root("test"))
                    .await
                    .unwrap();
                if store::take(&mut tx, "sms", &caps, Decimal::ONE)
                    .await
                    .unwrap()
                    .is_none()
                {
                    counted += 1;
                }
                tx.commit().await.unwrap();
            }
            counted
        }));
    }
    let mut total = 0;
    for handle in handles {
        total += handle.await.unwrap();
    }
    assert_eq!(
        total, 3,
        "exactly the hourly cap is counted across two sessions"
    );
    let mut t = tx(&stack, &stack.a).await;
    assert_eq!(
        store::usage(&mut t, "sms", store::Span::Hour)
            .await
            .unwrap()
            .0,
        3
    );
    assert_eq!(
        store::usage(&mut t, "sms", store::Span::Day)
            .await
            .unwrap()
            .0,
        3
    );
    // Another tenant's window is its own.
    t.commit().await.unwrap();
    let mut other = tx(&stack, &stack.b).await;
    assert!(
        store::take(&mut other, "sms", &caps, Decimal::ONE)
            .await
            .unwrap()
            .is_none()
    );
    other.commit().await.unwrap();
    // The cost cap (R50): 2 + 2 > 3.
    let mut t = tx(&stack, &stack.b).await;
    let money = limits(None, Some("3"));
    assert!(
        store::take(&mut t, "chat", &money, Decimal::from(2))
            .await
            .unwrap()
            .is_none()
    );
    assert!(matches!(
        store::take(&mut t, "chat", &money, Decimal::from(2))
            .await
            .unwrap(),
        Some(store::Over::Cost)
    ));
    t.commit().await.unwrap();
    stack.db.close().await;
}

/// R36 `collapse`: a collapse key replaces the unread row in one conditional write; a read row is
/// never replaced.
#[sqlx::test(migrations = false)]
async fn collapse_replaces_the_unread_row_only(pool: PgPoolOptions, connect: PgConnectOptions) {
    let stack = setup(pool, connect).await;
    let who = user(&stack, &stack.a).await;
    let params = json!({});
    let write = |id: Uuid, title: &'static str| {
        let params = params.clone();
        let (db, scope) = (stack.db.clone(), stack.a.clone());
        async move {
            let mut t = db
                .begin_tenant(&scope, kn_db::NodeBinding::root("test"))
                .await
                .unwrap();
            let got = store::inbox_write(
                &mut t,
                &store::Inbox {
                    id,
                    recipient: who,
                    title,
                    body: "b",
                    route: None,
                    params: &params,
                    category: "account",
                    template_key: "a.b",
                    collapse_key: Some("k"),
                    delivery: Uuid::now_v7(),
                    sent_by: None,
                },
            )
            .await
            .unwrap();
            t.commit().await.unwrap();
            got
        }
    };
    let first = write(Uuid::now_v7(), "one").await;
    let second = write(Uuid::now_v7(), "two").await;
    assert_eq!(first, second, "the unread row is replaced, not added");
    let mut admin = stack.tdb.admin().await;
    let (count, title): (i64, String) = sqlx::query_as(
        "SELECT count(*), max(title) FROM public.notification WHERE recipient_id=$1",
    )
    .bind(who)
    .fetch_one(&mut admin)
    .await
    .unwrap();
    assert_eq!((count, title.as_str()), (1, "two"));
    sqlx::query("UPDATE public.notification SET read_at=now() WHERE id=$1")
        .bind(first)
        .execute(&mut admin)
        .await
        .unwrap();
    let third = write(Uuid::now_v7(), "three").await;
    assert_ne!(third, first, "a read row is never replaced");
    stack.db.close().await;
}

/// Kn-dev spec p8/27 R13: an insert, a collapse and each row `inbox-reads` changes emit one
/// `record.changed` event each, in the writing transaction, naming the recipient.
#[sqlx::test(migrations = false)]
async fn each_inbox_write_emits_one_record_event(pool: PgPoolOptions, connect: PgConnectOptions) {
    let stack = setup(pool, connect).await;
    let who = user(&stack, &stack.a).await;
    let context = kn_nats::EventContext::default();
    let params = json!({});
    let write = |id: Uuid, title: &'static str| {
        let params = params.clone();
        let (db, scope, outbox) = (stack.db.clone(), stack.a.clone(), stack.outbox.clone());
        let context = context.clone();
        async move {
            let mut t = db
                .begin_tenant(&scope, kn_db::NodeBinding::root("test"))
                .await
                .unwrap();
            let got = store::inbox_write(
                &mut t,
                &store::Inbox {
                    id,
                    recipient: who,
                    title,
                    body: "b",
                    route: None,
                    params: &params,
                    category: "account",
                    template_key: "a.b",
                    collapse_key: Some("k"),
                    delivery: Uuid::now_v7(),
                    sent_by: None,
                },
            )
            .await
            .unwrap();
            let change = if got == id {
                events::Change::Created
            } else {
                events::Change::Collapsed
            };
            let receipt = events::emit(&mut t, &outbox, &context, got, change)
                .await
                .unwrap();
            outbox.commit(t, vec![receipt]).await.unwrap();
            got
        }
    };
    let first = write(Uuid::now_v7(), "one").await;
    let second = write(Uuid::now_v7(), "two").await;
    assert_eq!(first, second);
    let mut t = tx(&stack, &stack.a).await;
    let receipt = {
        sqlx::query("UPDATE public.notification SET read_at=now() WHERE id=$1")
            .bind(first)
            .execute(t.conn())
            .await
            .unwrap();
        events::emit(&mut t, &stack.outbox, &context, first, events::Change::Read)
            .await
            .unwrap()
    };
    stack.outbox.commit(t, vec![receipt]).await.unwrap();
    let mut admin = stack.tdb.admin().await;
    let events: Vec<(Vec<u8>,)> = sqlx::query_as("SELECT payload FROM notify.outbox ORDER BY seq")
        .fetch_all(&mut admin)
        .await
        .unwrap();
    assert_eq!(events.len(), 3, "an insert, a collapse and a read");
    let kinds: Vec<(String, String, String)> = events
        .iter()
        .map(|(body,)| {
            let event: Value = serde_json::from_slice(body).unwrap();
            (
                event["eventType"].as_str().unwrap().to_owned(),
                event["payload"]["collectionName"]
                    .as_str()
                    .unwrap()
                    .to_owned(),
                event["payload"]["data"]["recipient"]
                    .as_str()
                    .unwrap()
                    .to_owned(),
            )
        })
        .collect();
    let who = who.to_string();
    assert_eq!(
        kinds[0],
        ("record.created".into(), "notifications".into(), who.clone())
    );
    assert_eq!(kinds[1].0, "record.updated");
    assert_eq!(
        kinds[2],
        ("record.updated".into(), "notifications".into(), who)
    );
    stack.db.close().await;
}

/// R28 `idempotency`: a key answers its first answer within the window; an expired one is gone.
#[sqlx::test(migrations = false)]
async fn a_key_replays_its_first_answer(pool: PgPoolOptions, connect: PgConnectOptions) {
    let stack = setup(pool, connect).await;
    let mut t = tx(&stack, &stack.a).await;
    crate::store::lock(&mut t).await.unwrap();
    assert!(
        store::replay(&mut t, "flow", "k1", 24)
            .await
            .unwrap()
            .is_none()
    );
    let id = Uuid::now_v7();
    let sent = store::Sent {
        id,
        source: "flow",
        module: None,
        key: Some("k1"),
        purpose: None,
    };
    store::record(&mut t, &sent).await.unwrap();
    store::finish(&mut t, id, &json!({"id": id})).await.unwrap();
    assert_eq!(
        store::replay(&mut t, "flow", "k1", 24).await.unwrap(),
        Some(json!({"id": id}))
    );
    assert!(
        store::replay(&mut t, "other", "k1", 24)
            .await
            .unwrap()
            .is_none()
    );
    // R51: the rolling hour's count of the source.
    assert!(
        store::rate_delay(&mut t, store::Counted::Source("flow"), 1)
            .await
            .unwrap()
            .is_some()
    );
    assert!(
        store::rate_delay(&mut t, store::Counted::Source("flow"), 5)
            .await
            .unwrap()
            .is_none()
    );
    // A zero-hour window drops the key.
    assert!(
        store::replay(&mut t, "flow", "k1", 0)
            .await
            .unwrap()
            .is_none()
    );
    t.commit().await.unwrap();
    stack.db.close().await;
}

/// R46 `receipts monotonic` and R45 `terminal clears`: the worker's claim ends with no content;
/// a receipt moves `SENT` to `DELIVERED` once and never back.
#[sqlx::test(migrations = false)]
async fn a_delivery_is_claimed_cleared_and_receipted(
    pool: PgPoolOptions,
    connect: PgConnectOptions,
) {
    let stack = setup(pool, connect).await;
    let who = user(&stack, &stack.a).await;
    let (queued, bounced) = (Uuid::now_v7(), Uuid::now_v7());
    let payload = json!({"parts": {"text": "SECRET-BODY"}, "to": "+15551234567"});
    let mut t = tx(&stack, &stack.a).await;
    store::insert(&mut t, &row(queued, who, Status::Queued, Some(&payload)))
        .await
        .unwrap();
    store::insert(&mut t, &row(bounced, who, Status::Queued, Some(&payload)))
        .await
        .unwrap();
    let lease = std::time::Duration::from_secs(60);
    let claim = channel_store::claim(&mut t, queued, lease, 5)
        .await
        .unwrap();
    let channel_store::Claim::Send(attempt) = claim else {
        panic!("claimed")
    };
    assert_eq!(
        (attempt.fence, attempt.payload.clone()),
        (1, payload.clone())
    );
    // A second claim sees the live lease.
    assert!(matches!(
        channel_store::claim(&mut t, queued, lease, 5)
            .await
            .unwrap(),
        channel_store::Claim::Defer(_)
    ));
    assert!(
        channel_store::sent(&mut t, queued, 1, "texting")
            .await
            .unwrap()
    );
    // A lost fence changes nothing.
    assert!(
        !channel_store::sent(&mut t, queued, 1, "texting")
            .await
            .unwrap()
    );
    let kept: Option<Value> =
        sqlx::query_scalar("SELECT payload FROM notify.channel_message WHERE id=$1")
            .bind(queued)
            .fetch_one(t.conn())
            .await
            .unwrap();
    assert!(kept.is_none(), "a terminal row keeps no content (R45)");
    assert!(matches!(
        channel_store::claim(&mut t, queued, lease, 5)
            .await
            .unwrap(),
        channel_store::Claim::Ack
    ));
    // Receipts: SENT -> DELIVERED once; repeated; a different final state is ignored.
    use receipts::{Outcome, Reported};
    assert_eq!(
        receipts::apply(&mut t, queued, Reported::Delivered, None)
            .await
            .unwrap(),
        Outcome::Applied
    );
    assert_eq!(
        receipts::apply(&mut t, queued, Reported::Delivered, None)
            .await
            .unwrap(),
        Outcome::Repeated
    );
    assert_eq!(
        receipts::apply(&mut t, queued, Reported::Bounced, Some("X"))
            .await
            .unwrap(),
        Outcome::Ignored
    );
    assert_eq!(
        receipts::apply(&mut t, Uuid::now_v7(), Reported::Delivered, None)
            .await
            .unwrap(),
        Outcome::Unknown
    );
    // A queued row has no receipt yet.
    assert_eq!(
        receipts::apply(&mut t, bounced, Reported::Delivered, None)
            .await
            .unwrap(),
        Outcome::Ignored
    );
    // A failure with attempts left retries; a recipient's refusal ends it.
    let after = channel_store::failed(
        &mut t,
        bounced,
        0,
        None,
        5,
        std::time::Duration::from_secs(1),
    )
    .await
    .unwrap();
    assert!(after.is_none(), "an unclaimed fence is lost");
    let channel_store::Claim::Send(second) = channel_store::claim(&mut t, bounced, lease, 5)
        .await
        .unwrap()
    else {
        panic!("claimed")
    };
    let after = channel_store::failed(
        &mut t,
        bounced,
        second.fence,
        None,
        5,
        std::time::Duration::from_secs(1),
    )
    .await
    .unwrap();
    assert!(matches!(after, Some(channel_store::After::Retry(_))));
    t.commit().await.unwrap();
    stack.db.close().await;
}

/// R34, R48 `retention`: a dry run counts and deletes nothing until armed; armed it deletes old
/// terminal deliveries and inbox rows beyond the per-user cap.
#[sqlx::test(migrations = false)]
async fn retention_is_dry_until_armed(pool: PgPoolOptions, connect: PgConnectOptions) {
    let stack = setup(pool, connect).await;
    let who = user(&stack, &stack.a).await;
    let (old, fresh) = (Uuid::now_v7(), Uuid::now_v7());
    let mut t = tx(&stack, &stack.a).await;
    store::insert(&mut t, &row(old, who, Status::Sent, None))
        .await
        .unwrap();
    store::insert(&mut t, &row(fresh, who, Status::Sent, None))
        .await
        .unwrap();
    let params = json!({});
    for n in 0..3 {
        store::inbox_write(
            &mut t,
            &store::Inbox {
                id: Uuid::now_v7(),
                recipient: who,
                title: "t",
                body: &format!("b{n}"),
                route: None,
                params: &params,
                category: "account",
                template_key: "a.b",
                collapse_key: None,
                delivery: Uuid::now_v7(),
                sent_by: None,
            },
        )
        .await
        .unwrap();
    }
    t.commit().await.unwrap();
    let mut admin = stack.tdb.admin().await;
    sqlx::query(
        "UPDATE notify.channel_message SET created_at = now() - interval '200 days' WHERE id=$1",
    )
    .bind(old)
    .execute(&mut admin)
    .await
    .unwrap();
    let bounds = |dry_run| crate::retention::Bounds {
        max_age_days: 90,
        dry_run,
        batch_size: 100,
        max_batches: 5,
    };
    let due = jiff::Timestamp::now();
    let dry = retention::sweep(
        &stack.db,
        &stack.a,
        retention::Kind::Deliveries,
        bounds(true),
        0,
        due,
    )
    .await
    .unwrap();
    assert_eq!((dry.matched, dry.deleted), (1, 0));
    let left: i64 = sqlx::query_scalar("SELECT count(*) FROM notify.channel_message")
        .fetch_one(&mut admin)
        .await
        .unwrap();
    assert_eq!(left, 2);
    let armed = retention::sweep(
        &stack.db,
        &stack.a,
        retention::Kind::Deliveries,
        bounds(false),
        0,
        due,
    )
    .await
    .unwrap();
    assert_eq!((armed.matched, armed.deleted), (1, 1));
    let left: i64 = sqlx::query_scalar("SELECT count(*) FROM notify.channel_message")
        .fetch_one(&mut admin)
        .await
        .unwrap();
    assert_eq!(left, 1, "the fresh delivery stays");
    // The inbox: keep the newest one per user.
    let dry = retention::sweep(
        &stack.db,
        &stack.a,
        retention::Kind::Inbox,
        bounds(true),
        1,
        due,
    )
    .await
    .unwrap();
    assert_eq!((dry.matched, dry.deleted), (2, 0));
    let armed = retention::sweep(
        &stack.db,
        &stack.a,
        retention::Kind::Inbox,
        bounds(false),
        1,
        due,
    )
    .await
    .unwrap();
    assert_eq!((armed.matched, armed.deleted), (2, 2));
    let left: i64 =
        sqlx::query_scalar("SELECT count(*) FROM public.notification WHERE recipient_id=$1")
            .bind(who)
            .fetch_one(&mut admin)
            .await
            .unwrap();
    assert_eq!(left, 1);
    stack.db.close().await;
}

#[test]
fn the_record_route_takes_the_record() {
    let id = uuid::Uuid::now_v7();
    let none = std::collections::BTreeMap::new();
    let sent: std::collections::BTreeMap<String, String> =
        [("tab".to_owned(), "notes".to_owned())].into();
    // R29: the sender's params ride along; the record's own win.
    assert_eq!(
        route_params("core.app.record", Some(("orders", id)), &sent),
        serde_json::json!({"collection": "orders", "id": id, "tab": "notes"})
    );
    assert_eq!(
        route_params("core.app.inbox", None, &sent),
        serde_json::json!({"tab": "notes"})
    );
    assert_eq!(
        route_params("core.app.record", Some(("orders", id)), &none),
        serde_json::json!({"collection": "orders", "id": id})
    );
    assert_eq!(
        route_params("core.inbox", Some(("orders", id)), &none),
        serde_json::json!({})
    );
    assert_eq!(
        route_params("core.app.record", None, &none),
        serde_json::json!({})
    );
}

/// Kn-dev spec p8/25 R19: a flow passes what its run state holds, wire ids.
#[test]
fn a_flows_wire_ids_name_the_recipient_and_the_record() {
    let id = uuid::Uuid::now_v7();
    let wire = kn_wire_id::encode(kn_wire_id::Prefix::parse("usr").unwrap(), id);
    let parameters = json!({"templateKey": "record.task_assigned", "recipient": wire,
        "record": {"type": "orders", "id": wire}, "variables": {"title": "t"}});
    let input = crate::notifications::ops::input_of(
        &parameters,
        16_384,
        None,
        crate::notifications::CoreOnly::default(),
    )
    .unwrap();
    assert_eq!(input.record, Some(("orders".to_owned(), id)));
}
