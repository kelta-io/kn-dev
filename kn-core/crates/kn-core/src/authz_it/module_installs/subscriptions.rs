//! Module events in an install (kn-dev spec p4/05 C3, C4, C5, C8, C19, C20, C24) on a migrated
//! database with core running: the install's `tenant_module_subscription` rows, its
//! `deliveries_from`, the consent's subscription entries, a package's own `event-types` rows, the
//! uninstall's dead letters and the blocker on an event type a flow starts on.

use super::*;

const MODULE: &str = "acc-ledger";
const PAID: &str = "acc-ledger.paid";

fn paid_type() -> Value {
    json!({
        "name": PAID, "displayName": "Paid", "description": "An invoice was paid.",
        "category": MODULE, "owner": format!("module:{MODULE}"), "producers": [format!("module:{MODULE}")],
        "scope": "tenant", "stream": "KELTA_EVENTS", "subject": format!("kelta.event.<tenantId>.{PAID}"),
        "audit": false, "triggerable": true,
        "inputSchema": {"type": "object", "properties": {"invoiceId": {"type": "string"}}},
    })
}

/// A version with the collection `ledger_invoices` it reads, and, with `events`, its own event type.
fn ledger<'a>(version: &'a str, events: bool) -> Version<'a> {
    let mut files = vec![
        records("collections", json!([collection_row("ledger_invoices", "Invoices")])),
        records("permissions", json!([permission_row("ACC_LEDGER__READ")])),
    ];
    if events {
        files.push(records("event-types", json!([paid_type()])));
    }
    Version {
        id: MODULE,
        version,
        files,
        permissions: json!({
            "system": ["ACC_LEDGER__READ"],
            "objects": [{ "collection": "ledger_invoices", "actions": ["read"] }],
        }),
    }
}

fn subscriptions(list: Value) -> Value {
    json!({ "subscriptions": list })
}

impl Fixture {
    /// The install's rows: `(key, event_type, collection, timeout_ms)`.
    async fn subscription_rows(&self, install: Uuid) -> Vec<(String, String, String, i32)> {
        let mut admin = self.h.tdb.admin().await;
        sqlx::query_as(
            "SELECT key, event_type, collection, timeout_ms FROM tenant_module_subscription \
             WHERE tenant_module_id = $1 ORDER BY key, event_type, collection COLLATE \"C\"",
        )
        .bind(install)
        .fetch_all(&mut admin)
        .await
        .unwrap()
    }

    async fn deliveries_from(&self, install: Uuid) -> Option<String> {
        let mut admin = self.h.tdb.admin().await;
        sqlx::query_scalar("SELECT deliveries_from::text FROM tenant_module WHERE id = $1")
            .bind(install)
            .fetch_one(&mut admin)
            .await
            .unwrap()
    }

    /// One dead letter of the install, as the delivery handler files it.
    async fn dead_letter(&self, install: Uuid, seq: i64) {
        let mut admin = self.h.tdb.admin().await;
        sqlx::query(
            "INSERT INTO event_dead_letter (id, tenant_id, consumer, stream, stream_seq, subject, event_id, headers, \
             payload, deliveries, last_error, tenant_module_id, subscription, event_type) \
             VALUES ($1, $2, $3, 'KN_MODULE_DELIVERIES', $4, $5, $6, '{}', '\\x7b7d', 1, 'MODULE_STATUS_400', $7, 'orders', \
             'record.created')",
        )
        .bind(Uuid::now_v7())
        .bind(self.h.b.id.as_uuid())
        .bind(format!("kn-module-{install}"))
        .bind(seq)
        .bind(format!("kn.module.delivery.{}.{install}.orders", self.h.b.id))
        .bind(Uuid::now_v7())
        .bind(install)
        .execute(&mut admin)
        .await
        .unwrap();
    }
}

fn blockers(body: &Value) -> Vec<(String, String)> {
    body["data"]["attributes"]["blockers"]
        .as_array()
        .unwrap()
        .iter()
        .map(|b| {
            (
                b["code"].as_str().unwrap_or_default().to_owned(),
                b["pointer"]
                    .as_str()
                    .or_else(|| b["meta"]["key"].as_str())
                    .unwrap_or_default()
                    .to_owned(),
            )
        })
        .collect()
}

/// C3, C4, C5: the consent lists each `http` subscription; install writes a row per record entry
/// and collection and one per catalog entry; an upgrade replaces the rows and an uninstall deletes
/// them. (A tenant's version may not declare a `native` subscription: `RUNTIME_NOT_ALLOWED`;
/// `core_modules::contributors::subscriptions::tests` covers its rows.)
#[sqlx::test(migrations = false)]
async fn apply_replaces_the_rows(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect, &[]).await;
    let v1 = f
        .stored_with(
            &ledger("1.0.0", true),
            &subscriptions(json!([
                {"key": "orders", "eventTypes": ["record.created", "record.updated"], "collections": ["ledger_invoices"], "timeoutMs": 5000},
                {"key": "own", "eventTypes": [PAID]},
            ])),
        )
        .await;
    let (status, body) = f.plan(&install_of(&v1)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["data"]["attributes"]["blockers"], json!([]), "{body}");
    let listed: Vec<&Value> = body["data"]["attributes"]["consent"]["capabilities"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|c| c["kind"] == "subscription")
        .collect();
    assert_eq!(
        listed,
        [
            &json!({"kind": "subscription", "key": "orders", "runtime": "http",
                "eventTypes": ["record.created", "record.updated"], "collections": ["ledger_invoices"], "timeoutMs": 5000}),
            &json!({"kind": "subscription", "key": "own", "runtime": "http", "eventTypes": [PAID],
                "collections": [], "timeoutMs": 10000}),
        ]
    );
    let (install, _) = f.install(&v1).await;
    assert_eq!(
        f.subscription_rows(install).await,
        [
            (
                "orders".to_owned(),
                "record.created".to_owned(),
                "ledger_invoices".to_owned(),
                5000
            ),
            (
                "orders".to_owned(),
                "record.updated".to_owned(),
                "ledger_invoices".to_owned(),
                5000
            ),
            ("own".to_owned(), PAID.to_owned(), String::new(), 10_000),
        ]
    );
    // C20: the package's event type is the tenant's, owned by the module.
    let owner: Option<String> = {
        let mut admin = f.h.tdb.admin().await;
        sqlx::query_scalar("SELECT owner FROM event_type WHERE tenant_id = $1 AND name = $2")
            .bind(f.h.b.id.as_uuid())
            .bind(PAID)
            .fetch_one(&mut admin)
            .await
            .unwrap()
    };
    assert_eq!(owner.as_deref(), Some("module:acc-ledger"));

    let v2 = f
        .stored_with(
            &ledger("1.1.0", true),
            &subscriptions(
                json!([{"key": "deletes", "eventTypes": ["record.deleted"], "collections": ["ledger_invoices"]}]),
            ),
        )
        .await;
    f.applied(&upgrade_of(install, &v2), false).await;
    assert_eq!(
        f.subscription_rows(install).await,
        [(
            "deletes".to_owned(),
            "record.deleted".to_owned(),
            "ledger_invoices".to_owned(),
            10_000
        )]
    );
    f.settled(install).await;
    f.applied(&uninstall_of(install, true), true).await;
    assert!(f.subscription_rows(install).await.is_empty());
}

/// C8: install and every enable set `deliveries_from` to the transaction's time; an upgrade and a
/// disable leave it.
#[sqlx::test(migrations = false)]
async fn enable_moves_deliveries_from_and_upgrade_does_not(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect, &[]).await;
    let manifest = subscriptions(json!([{"key": "own", "eventTypes": [PAID]}]));
    let v1 = f.stored_with(&ledger("1.0.0", true), &manifest).await;
    let (install, _) = f.install(&v1).await;
    let installed = f.deliveries_from(install).await.expect("install sets it");
    f.settled(install).await;
    let v2 = f.stored_with(&ledger("1.1.0", true), &manifest).await;
    f.applied(&upgrade_of(install, &v2), false).await;
    assert_eq!(f.deliveries_from(install).await.as_deref(), Some(installed.as_str()));
    f.settled(install).await;
    let (status, body) = f.patch_enabled(install, false, false).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(f.deliveries_from(install).await.as_deref(), Some(installed.as_str()));
    f.settled(install).await;
    let (status, body) = f.patch_enabled(install, true, false).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let enabled = f.deliveries_from(install).await.unwrap();
    assert!(enabled > installed, "{enabled} after {installed}");
}

/// C2, C3: a plan's blockers, each at its manifest pointer.
#[sqlx::test(migrations = false)]
async fn a_subscription_outside_the_catalog_or_the_consent_blocks_the_plan(
    pool: PgPoolOptions,
    connect: PgConnectOptions,
) {
    let f = Fixture::new(pool, connect, &[]).await;
    // `ledger_notes` is the version's own, but its consent reads only `ledger_invoices`.
    let mut unread = ledger("1.0.0", false);
    unread.files[0] = records(
        "collections",
        json!([
            collection_row("ledger_invoices", "Invoices"),
            collection_row("ledger_notes", "Notes")
        ]),
    );
    let version = f
        .stored_with(
            &unread,
            &subscriptions(json!([
                {"key": "a", "eventTypes": ["no.such-event", "tenant.created"]},
                {"key": "b", "eventTypes": ["record.created"], "collections": ["ledger_notes"]},
                {"key": "c", "eventTypes": ["record.created"]},
                {"key": "d", "eventTypes": ["user.locked"]},
            ])),
        )
        .await;
    let (status, body) = f.plan(&install_of(&version)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let found = blockers(&body);
    for expected in [
        ("EVENT_TYPE_UNKNOWN", "/subscriptions/0/eventTypes/0"),
        ("EVENT_TYPE_NOT_SUBSCRIBABLE", "/subscriptions/0/eventTypes/1"),
        ("SUBSCRIPTION_NOT_READABLE", "/subscriptions/1/collections/0"),
        ("MODULE_SUBSCRIPTION_INVALID", "/subscriptions/2"),
    ] {
        assert!(
            found.iter().any(|(code, at)| code == expected.0 && at == expected.1),
            "{expected:?} in {found:?}"
        );
    }
}

/// C19: an uninstall lists the install's dead letters as destructive, with their count, and
/// deletes them; a disable keeps them.
#[sqlx::test(migrations = false)]
async fn uninstall_deletes_the_dead_letters(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect, &[]).await;
    let version = f
        .stored_with(
            &ledger("1.0.0", false),
            &subscriptions(
                json!([{"key": "orders", "eventTypes": ["record.created"], "collections": ["ledger_invoices"]}]),
            ),
        )
        .await;
    let (install, _) = f.install(&version).await;
    f.settled(install).await;
    f.dead_letter(install, 1).await;
    f.dead_letter(install, 2).await;
    let (status, body) = f.patch_enabled(install, false, false).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    f.settled(install).await;
    let counted = "SELECT count(*) FROM event_dead_letter WHERE tenant_id = $1 AND tenant_module_id IS NOT NULL";
    assert_eq!(f.h.count(counted, &f.h.b).await, 2, "a disable keeps them");
    let (status, body) = f.plan(&uninstall_of(install, true)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let destructive = body["data"]["attributes"]["destructive"].as_array().unwrap().clone();
    assert!(
        destructive.contains(&json!({"type": "tenant-module-dead-letters", "key": install, "count": 2})),
        "{destructive:?}"
    );
    f.applied(&uninstall_of(install, true), true).await;
    assert_eq!(f.h.count(counted, &f.h.b).await, 0);
}

/// C24: an uninstall, and an upgrade whose package drops the entry, are blocked while a flow
/// starts on the module's event type.
#[sqlx::test(migrations = false)]
async fn in_use_blocks_uninstall_and_a_dropping_upgrade(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect, &[]).await;
    let v1 = f.stored(&ledger("1.0.0", true)).await;
    let (install, _) = f.install(&v1).await;
    f.settled(install).await;
    let flow = json!({"name": "on-paid", "displayName": "On paid",
        "trigger": {"type": "event", "config": {"event": PAID}}, "active": false,
        "definition": {"startAt": "Done", "states": {"Done": {"type": "succeed"}}}});
    let (status, body) = f.h.post(&f.h.b, f.h.b.admin, "flows", flow).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let in_use = |body: &Value| {
        body["data"]["attributes"]["blockers"]
            .as_array()
            .unwrap()
            .iter()
            .find(|b| b["code"] == "EVENT_TYPE_IN_USE")
            .cloned()
    };
    let (status, body) = f.plan(&uninstall_of(install, true)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let blocker = in_use(&body).unwrap_or_else(|| panic!("{body}"));
    assert_eq!(blocker["meta"], json!({"key": PAID, "flows": 1}));
    let dropping = f.stored(&ledger("1.1.0", false)).await;
    let (status, body) = f.plan(&upgrade_of(install, &dropping)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(in_use(&body).is_some(), "{body}");
    let keeping = f.stored(&ledger("1.2.0", true)).await;
    let (status, body) = f.plan(&upgrade_of(install, &keeping)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(in_use(&body).is_none(), "{body}");
}
