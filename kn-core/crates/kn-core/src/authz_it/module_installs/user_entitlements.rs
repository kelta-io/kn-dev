//! Kn-dev spec p4/13 C2, C3 on the core process as `serve` wires it, against the real
//! `user-entitlements` collection: only a consenting module's principal writes it, core stamps
//! `provider` and keeps a module to its own rows, one install holds the write grant per tenant,
//! and the rows a module wrote go when it loses that grant.

use super::super::apply_prereqs::SERVICE;
use super::publish::Answered;
use super::*;

const COLLECTION: &str = "user-entitlements";
const WRITE: [&str; 4] = ["read", "create", "edit", "delete"];

fn module(id: &'static str, version: &'static str, actions: &[&str]) -> Version<'static> {
    Version {
        id,
        version,
        files: vec![],
        permissions: json!({ "objects": [{ "collection": COLLECTION, "actions": actions }] }),
    }
}

/// A principal's row document: a member's (`user`), or the tenant's default row (none).
fn row(user: Option<Uuid>, values: Value, provider: Option<&str>) -> Value {
    let mut attributes = json!({ "values": values, "computedAt": "2026-11-13T00:00:00Z", "source": "default" });
    if let Some(provider) = provider {
        attributes["provider"] = json!(provider);
    }
    let mut data = json!({ "type": COLLECTION, "attributes": attributes });
    if let Some(user) = user {
        data["relationships"] = json!({ "user": { "data": { "type": "users", "id": user } } });
    }
    json!({ "data": data })
}

impl Fixture {
    /// Installs `version` until it is `active`; the install and its principal.
    async fn writer(&self, version: &Version<'_>) -> (Uuid, Uuid) {
        let stored = self.stored(version).await;
        let (install, _) = self.install(&stored).await;
        let row = self.settled(install).await;
        assert_eq!(row.status, "active", "{row:?}");
        (install, row.principal)
    }

    async fn write_as(&self, user: Uuid, method: Method, path: &str, document: Option<&Value>) -> Answered {
        self.as_user(user, SERVICE, method, path, document).await
    }

    /// `provider` of every row, by `user_id` (none for the default row).
    async fn providers(&self) -> Vec<(Option<Uuid>, Option<String>)> {
        let mut admin = self.h.tdb.admin().await;
        sqlx::query_as(
            "SELECT user_id, provider FROM user_entitlement WHERE tenant_id = $1 ORDER BY user_id NULLS FIRST",
        )
        .bind(self.h.b.uuid())
        .fetch_all(&mut admin)
        .await
        .unwrap()
    }
}

fn path(f: &Fixture, id: Option<&str>) -> String {
    match id {
        Some(id) => format!("{}/{id}", api_path(&f.h.b, COLLECTION)),
        None => api_path(&f.h.b, COLLECTION),
    }
}

/// C2, C3: a person's write is `403` whatever they hold; the module's principal creates, and core
/// stamps `provider` with its module id, whatever the body says; it edits and deletes only its
/// own rows (`403` for a row another module wrote); a create whose body sets `provider` is `400` (system-maintained), an edit that moves it `403`.
#[sqlx::test(migrations = false)]
async fn provider_is_stamped_and_owned(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect, &[]).await;
    let (_, principal) = f.writer(&module("acc-writer", "1.0.0", &WRITE)).await;
    let member = f.h.b.admin;

    // A tenant admin reads the collection and writes nothing in it.
    let person =
        f.h.call(
            Method::POST,
            &path(&f, None),
            &f.h.b,
            Some(f.h.b.admin),
            Some(row(Some(member), json!({"projects": 1}), None)),
        )
        .await;
    assert_eq!(
        (person.0, code(&person.1)),
        (StatusCode::FORBIDDEN, "FORBIDDEN"),
        "{}",
        person.1
    );

    // `provider` is core's: a body that sets it is refused as a system-maintained field.
    let spoofed = f
        .write_as(
            principal,
            Method::POST,
            &path(&f, None),
            Some(&row(Some(member), json!({"projects": 5}), Some("someone-else"))),
        )
        .await;
    assert_eq!(
        spoofed.refused(),
        (StatusCode::BAD_REQUEST, "systemMaintained"),
        "{}",
        spoofed.body
    );
    // The module's principal creates; the stamp is core's.
    let created = f
        .write_as(
            principal,
            Method::POST,
            &path(&f, None),
            Some(&row(Some(member), json!({"projects": 5, "exports.pdf": true}), None)),
        )
        .await;
    assert_eq!(created.status, StatusCode::CREATED, "{}", created.body);
    let own = resource_id(&created.body);
    assert_eq!(f.providers().await, vec![(Some(member), Some("acc-writer".to_owned()))]);

    // One row per member: a second is refused at the member.
    let again = f
        .write_as(
            principal,
            Method::POST,
            &path(&f, None),
            Some(&row(Some(member), json!({"projects": 7}), None)),
        )
        .await;
    assert_eq!(again.refused(), (StatusCode::BAD_REQUEST, "unique"), "{}", again.body);
    assert_eq!(
        again.body["errors"][0]["source"]["pointer"], "/data/relationships/user",
        "{}",
        again.body
    );

    // A row another module wrote: neither edited nor deleted (core's own SQL stands for it).
    f.h.tdb
        .run_as_platform(&format!(
            "INSERT INTO user_entitlement (id, tenant_id, user_id, \"values\", provider, computed_at, updated_at) \
             VALUES (gen_random_uuid(), '{}', NULL, '{{}}', 'acc-other', now(), now())",
            f.h.b.uuid()
        ))
        .await;
    let other: Uuid = {
        let mut admin = f.h.tdb.admin().await;
        sqlx::query_scalar("SELECT id FROM user_entitlement WHERE tenant_id = $1 AND provider = 'acc-other'")
            .bind(f.h.b.uuid())
            .fetch_one(&mut admin)
            .await
            .unwrap()
    };
    // One default row per tenant: no member to look up, so the constraint answers.
    let second = f
        .write_as(
            principal,
            Method::POST,
            &path(&f, None),
            Some(&row(None, json!({"projects": 1}), None)),
        )
        .await;
    assert_eq!(
        second.refused(),
        (StatusCode::CONFLICT, "UNIQUE_VIOLATION"),
        "{}",
        second.body
    );
    let edit = |id: &str, values: Value| json!({ "data": { "type": COLLECTION, "id": id, "attributes": { "values": values } } });
    let patched = f
        .write_as(
            principal,
            Method::PATCH,
            &path(&f, Some(&other.to_string())),
            Some(&edit(&other.to_string(), json!({"projects": 9}))),
        )
        .await;
    assert_eq!(
        patched.refused(),
        (StatusCode::FORBIDDEN, "FORBIDDEN"),
        "{}",
        patched.body
    );
    let removed = f
        .write_as(principal, Method::DELETE, &path(&f, Some(&other.to_string())), None)
        .await;
    assert_eq!(
        removed.refused(),
        (StatusCode::FORBIDDEN, "FORBIDDEN"),
        "{}",
        removed.body
    );

    // Its own row: edited, but `provider` is not movable; then deleted.
    let moved = json!({ "data": { "type": COLLECTION, "id": own, "attributes": { "provider": "acc-other" } } });
    let patched = f
        .write_as(principal, Method::PATCH, &path(&f, Some(&own)), Some(&moved))
        .await;
    assert_eq!(
        patched.refused(),
        (StatusCode::FORBIDDEN, "FORBIDDEN"),
        "{}",
        patched.body
    );
    let patched = f
        .write_as(
            principal,
            Method::PATCH,
            &path(&f, Some(&own)),
            Some(&edit(&own, json!({"projects": 6}))),
        )
        .await;
    assert_eq!(patched.status, StatusCode::OK, "{}", patched.body);
    assert_eq!(patched.body["data"]["attributes"]["provider"], "acc-writer");
    let removed = f.write_as(principal, Method::DELETE, &path(&f, Some(&own)), None).await;
    assert_eq!(removed.status, StatusCode::NO_CONTENT, "{}", removed.body);
    assert_eq!(f.providers().await, vec![(None, Some("acc-other".to_owned()))]);
}

/// C3: a second install whose consent would write the collection is blocked at plan, at its
/// object grant with the first writer's module id, even while the first is disabled; a reader is
/// not blocked. Two concurrent applies of two writers admit exactly one.
#[sqlx::test(migrations = false)]
async fn one_writer_per_tenant_at_plan_and_apply(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect, &[]).await;
    let (first, _) = f.writer(&module("acc-writer", "1.0.0", &WRITE)).await;
    let second = f.stored(&module("acc-second", "1.0.0", &WRITE)).await;
    let reader = f.stored(&module("acc-reader", "1.0.0", &["read"])).await;

    let blocked = |body: &Value| -> Vec<Value> {
        body["data"]["attributes"]["blockers"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|b| b["code"] == "ENTITLEMENTS_WRITER_CONFLICT")
            .cloned()
            .collect()
    };
    let (status, body) = f.plan(&install_of(&second)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let found = blocked(&body);
    assert_eq!(found.len(), 1, "{body}");
    assert_eq!(found[0]["pointer"], "/permissions/objects/0");
    assert_eq!(found[0]["meta"]["writer"], "acc-writer");
    // The apply refuses it too (the plan's own blocker, recomputed under the guard).
    let (status, body) = f.apply(&install_of(&second), &"0".repeat(64), true).await;
    assert!(
        status == StatusCode::CONFLICT && matches!(code(&body), "PLAN_STALE" | "PLAN_BLOCKED"),
        "{status} {body}"
    );
    // A disabled writer still counts.
    let (status, body) = f.patch_enabled(first, false, false).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, body) = f.plan(&install_of(&second)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(blocked(&body).len(), 1, "{body}");
    // A reader of the collection is not blocked.
    let (status, body) = f.plan(&install_of(&reader)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(blocked(&body).is_empty(), "{body}");
}

/// C3: two applies of two writers at once admit exactly one: the loser serializes behind the
/// winner on the tenant guard and its recomputed plan is blocked.
#[sqlx::test(migrations = false)]
async fn concurrent_applies_admit_one_writer(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect, &[]).await;
    let a = f.stored(&module("acc-writer-a", "1.0.0", &WRITE)).await;
    let b = f.stored(&module("acc-writer-b", "1.0.0", &WRITE)).await;
    // The plans are made before either apply: each has no blocker at that point.
    let (pa, pb) = (install_of(&a), install_of(&b));
    let (da, db) = (f.digest(&pa).await, f.digest(&pb).await);
    let (first, second) = tokio::join!(f.apply(&pa, &da, false), f.apply(&pb, &db, false));
    let mut statuses = [first.0, second.0];
    statuses.sort();
    assert_eq!(
        statuses,
        [StatusCode::CREATED, StatusCode::CONFLICT],
        "{first:?} {second:?}"
    );
    let refused = if first.0 == StatusCode::CREATED { second } else { first };
    assert!(
        matches!(code(&refused.1), "PLAN_BLOCKED" | "PLAN_STALE"),
        "{}",
        refused.1
    );
    assert_eq!(
        f.h.count("SELECT count(*) FROM tenant_module WHERE tenant_id = $1", &f.h.b)
            .await,
        1
    );
}

async fn rows_of(f: &Fixture) -> i64 {
    f.h.count("SELECT count(*) FROM user_entitlement WHERE tenant_id = $1", &f.h.b)
        .await
}

/// C3: an uninstall deletes the rows the module wrote, in its apply, counted under `destructive`
/// (so the apply needs the admin's allowance); another module's rows stay.
#[sqlx::test(migrations = false)]
async fn uninstall_deletes_the_writers_rows(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect, &[]).await;
    let (install, principal) = f.writer(&module("acc-writer", "1.0.0", &WRITE)).await;
    for document in [
        row(Some(f.h.b.admin), json!({"projects": 5}), None),
        row(None, json!({"projects": 1}), None),
    ] {
        let made = f
            .write_as(principal, Method::POST, &path(&f, None), Some(&document))
            .await;
        assert_eq!(made.status, StatusCode::CREATED, "{}", made.body);
    }
    f.h.tdb
        .run_as_platform(&format!(
            "INSERT INTO user_entitlement (id, tenant_id, user_id, \"values\", provider, computed_at, updated_at) \
             SELECT gen_random_uuid(), '{}', id, '{{}}', 'acc-other', now(), now() FROM platform_user \
             WHERE tenant_id = '{}' AND id <> '{}' LIMIT 1",
            f.h.b.uuid(),
            f.h.b.uuid(),
            f.h.b.admin
        ))
        .await;
    let before = rows_of(&f).await;
    assert!(before >= 2, "{before}");

    let planned = uninstall_of(install, false);
    let (status, body) = f.plan(&planned).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let destructive = body["data"]["attributes"]["destructive"].as_array().unwrap();
    assert!(
        destructive
            .iter()
            .any(|d| d == &json!({"type": COLLECTION, "key": "acc-writer", "count": 2})),
        "{destructive:?}"
    );
    let digest = body["data"]["id"].as_str().unwrap().to_owned();
    let (status, refused) = f.apply(&planned, &digest, false).await;
    assert_eq!(
        (status, code(&refused)),
        (StatusCode::CONFLICT, "DESTRUCTIVE_NOT_ALLOWED"),
        "{refused}"
    );
    assert_eq!(rows_of(&f).await, before, "a refused apply deletes nothing");
    let (status, applied) = f.apply(&planned, &digest, true).await;
    assert_eq!(status, StatusCode::CREATED, "{applied}");
    let providers = f.providers().await;
    assert!(
        providers
            .iter()
            .all(|(_, provider)| provider.as_deref() != Some("acc-writer")),
        "{providers:?}"
    );
    assert_eq!(rows_of(&f).await, before - 2, "only the module's rows go");
}

/// C3: an upgrade whose consent drops every write grant deletes the module's rows; one that keeps
/// a write does not.
#[sqlx::test(migrations = false)]
async fn narrowing_upgrade_deletes_rows(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect, &[]).await;
    let (install, principal) = f.writer(&module("acc-writer", "1.0.0", &WRITE)).await;
    let made = f
        .write_as(
            principal,
            Method::POST,
            &path(&f, None),
            Some(&row(Some(f.h.b.admin), json!({"projects": 5}), None)),
        )
        .await;
    assert_eq!(made.status, StatusCode::CREATED, "{}", made.body);

    // A version that still writes (edit only): the rows stay, and there is nothing destructive.
    let keeps = f.stored(&module("acc-writer", "1.1.0", &["read", "edit"])).await;
    let (status, body) = f.plan(&upgrade_of(install, &keeps)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let listed = body["data"]["attributes"]["destructive"].as_array().unwrap();
    assert!(listed.iter().all(|d| d["type"] != COLLECTION), "{listed:?}");

    // A version that only reads: its rows are deleted, counted, and need the allowance.
    let narrows = f.stored(&module("acc-writer", "2.0.0", &["read"])).await;
    let planned = upgrade_of(install, &narrows);
    let (status, body) = f.plan(&planned).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let listed = body["data"]["attributes"]["destructive"].as_array().unwrap();
    assert!(
        listed
            .iter()
            .any(|d| d == &json!({"type": COLLECTION, "key": "acc-writer", "count": 1})),
        "{listed:?}"
    );
    let digest = body["data"]["id"].as_str().unwrap().to_owned();
    let (status, applied) = f.apply(&planned, &digest, true).await;
    assert_eq!(status, StatusCode::CREATED, "{applied}");
    assert_eq!(rows_of(&f).await, 0);
}
