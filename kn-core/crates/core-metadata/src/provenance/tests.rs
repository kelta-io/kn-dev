use serde_json::json;

use super::*;
use crate::testing::registry_with;

/// The vectors of spec p1/03 R28, computed with today's `ContentHashUtil` (Jackson canonical
/// JSON, SHA-256).
#[test]
fn hash_matches_reference_vectors() {
    let vectors = [
        (
            json!({"name": "Standard User", "description": "Read, create, and edit records in all collections", "isSystem": true}),
            "46a5db701ddeeb56c28ef669d0c7ccb02ccdc6266530e560fcbdb22357ed3d87",
        ),
        (
            json!({"zeta": null, "alpha": 42, "nested": {"b": [1, "two", false], "a": "é ü 漢"}, "quote": "a\"b\\c\n"}),
            "591ad92148b5ed2df2257ed1d965b9c7caffabeeb9ffacd8bb0435946ad1ad16",
        ),
        (
            json!({"key": "STRING", "active": true, "aliases": ["string"], "storageConfig": null}),
            "981108450e1696bee544b64e217ce0ca8564e01b41881cb1a89a73290a107358",
        ),
    ];
    for (value, hash) in vectors {
        assert_eq!(hash_of(&value), hash, "{value}");
    }
}

#[test]
fn content_hash_leaves_out_identity_audit_and_server_only() {
    let registry = registry_with(&[], Vec::new());
    let profiles = registry.get("profiles").expect("kernel profiles");
    let plain = json!({"name": "Standard User", "description": "Read, create, and edit records in all collections", "isSystem": true});
    let mut stored = plain.as_object().cloned().unwrap_or_default();
    stored.insert("id".into(), json!("0190f0a0-0000-7000-8000-000000000001"));
    stored.insert("tenantId".into(), json!("0190f0a0-0000-7000-8000-000000000002"));
    stored.insert("createdAt".into(), json!("2026-11-01T00:00:00Z"));
    stored.insert("updatedBy".into(), json!(null));
    // `isSystem` is system-maintained: out of the hash since kn-dev spec p3/04 B13.
    let mut content = plain.as_object().cloned().unwrap_or_default();
    content.remove("isSystem");
    assert_eq!(content_hash(profiles, &stored), hash_of(&Value::Object(content)));
}

/// Kn-dev spec p3/04 B13: a system-maintained field is not content, so the runtime writing one
/// leaves the hash alone; a hash recorded under the previous rule (R28's vector) is recognised
/// until the row changes.
#[test]
fn system_maintained_fields_are_not_content() {
    let registry = registry_with(&[], Vec::new());
    let profiles = registry.get("profiles").expect("kernel profiles");
    let stored = json!({"name": "Standard User", "description": "Read, create, and edit records in all collections", "isSystem": true});
    let stored = stored.as_object().cloned().unwrap_or_default();
    let mut flipped = stored.clone();
    flipped.insert("isSystem".into(), json!(false));
    assert_eq!(content_hash(profiles, &stored), content_hash(profiles, &flipped));

    let legacy = "46a5db701ddeeb56c28ef669d0c7ccb02ccdc6266530e560fcbdb22357ed3d87";
    assert!(recorded_by_legacy_rule(profiles, &stored, Some(legacy)));
    assert!(
        !recorded_by_legacy_rule(profiles, &flipped, Some(legacy)),
        "the row changed"
    );
    let current = content_hash(profiles, &stored);
    assert!(!recorded_by_legacy_rule(profiles, &stored, Some(&current)));
    assert!(!recorded_by_legacy_rule(profiles, &stored, None));
}

/// A system-maintained field added after kn-dev spec p3/04 B13 (p4/02's `servicePrincipal`) reads
/// back at its default on a row hashed under the previous rule, which never counted it.
#[test]
fn the_legacy_rule_leaves_out_fields_added_after_it() {
    let registry = registry_with(&[], Vec::new());
    let profiles = registry.get("profiles").expect("kernel profiles");
    let stored = json!({
        "name": "Standard User",
        "description": "Read, create, and edit records in all collections",
        "isSystem": true,
        "servicePrincipal": false,
    });
    let stored = stored.as_object().cloned().unwrap_or_default();
    let legacy = "46a5db701ddeeb56c28ef669d0c7ccb02ccdc6266530e560fcbdb22357ed3d87";
    assert!(recorded_by_legacy_rule(profiles, &stored, Some(legacy)));
    let mut without = stored.clone();
    without.remove("servicePrincipal");
    assert_eq!(content_hash(profiles, &stored), content_hash(profiles, &without));
}

/// The apply rule table of the Provenance contract.
#[test]
fn apply_rule_table() {
    use Action::*;
    use Ownership::*;
    let cases = [
        (false, None, None, "d", Create),
        (true, None, Some("c"), "d", Adopt),
        (false, Some((Created, Some("d"))), None, "d", KeepDeleted),
        (false, Some((Adopted, None)), None, "d", KeepDeleted),
        (true, Some((Created, Some("d"))), Some("d"), "d", Keep),
        (true, Some((Created, Some("old"))), Some("old"), "d", Update),
        (true, Some((Created, Some("old"))), Some("edited"), "d", KeepModified),
        (true, Some((Created, None)), Some("c"), "d", KeepModified),
        (true, Some((Adopted, Some("c"))), Some("c"), "d", Keep),
        (true, Some((Adopted, Some("c"))), Some("edited"), "d", KeepModified),
    ];
    for (present, provenance, current, desired, action) in cases {
        assert_eq!(
            decide(present, provenance, current, desired),
            action,
            "{present} {provenance:?} {current:?}"
        );
    }
}

/// R29.
#[test]
fn removal_decisions() {
    use Ownership::*;
    assert_eq!(removal(Adopted, true, Some("a"), Some("a")), Removal::Keep("adopted"));
    assert_eq!(removal(Created, false, Some("a"), None), Removal::Nothing);
    assert_eq!(removal(Created, true, None, Some("a")), Removal::Keep("unverifiable"));
    assert_eq!(removal(Created, true, Some("a"), Some("b")), Removal::Keep("modified"));
    assert_eq!(removal(Created, true, Some("a"), Some("a")), Removal::Remove);
}

#[test]
fn ownership_round_trips() {
    for ownership in [Ownership::Created, Ownership::Adopted] {
        assert_eq!(Ownership::parse(ownership.as_str()), Some(ownership));
    }
    assert_eq!(Ownership::parse("OTHER"), None);
}

// ---- Integration: the apply rule on a database (C20, R28) ---------------------------------

mod db {
    #![allow(clippy::unwrap_used)]

    use kn_db::TenantId;
    use kn_db::testing::TestDatabase;
    use serde_json::json;
    use sqlx::postgres::{PgConnectOptions, PgPoolOptions};

    use crate::loader::Item;
    use crate::testing::{TEST_FILES, count, database, install, profiles_with, registry_of, tenant};

    const STANDARD: &str = "Standard User";

    fn actions(items: &[Item], collection: &str) -> Vec<(String, &'static str)> {
        items
            .iter()
            .filter(|i| i.collection.as_deref() == Some(collection))
            .map(|i| (i.natural_key.clone(), i.action.as_str()))
            .collect()
    }

    /// The core package with the Standard User description changed: an upgrade.
    fn upgraded(description: &str) -> std::sync::Arc<core_model::SystemCollectionRegistry> {
        let profiles = profiles_with(|records| {
            for r in records.iter_mut().filter(|r| r["name"] == STANDARD) {
                r["description"] = json!(description);
            }
        });
        registry_of(
            &[TEST_FILES, &[("records/profiles.json", profiles.as_str())]].concat(),
            Vec::new(),
        )
    }

    fn base() -> std::sync::Arc<core_model::SystemCollectionRegistry> {
        registry_of(TEST_FILES, Vec::new())
    }

    async fn description(tdb: &TestDatabase, tenant: TenantId) -> Option<String> {
        let mut admin = tdb.admin().await;
        sqlx::query_scalar("SELECT description FROM profile WHERE tenant_id = $1 AND name = $2")
            .bind(tenant.as_uuid())
            .bind(STANDARD)
            .fetch_optional(&mut admin)
            .await
            .unwrap()
    }

    async fn provenance(tdb: &TestDatabase, tenant: TenantId) -> (String, Option<String>) {
        let mut admin = tdb.admin().await;
        sqlx::query_as(
            "SELECT ownership, content_hash FROM package_resource \
             WHERE tenant_id = $1 AND resource_type = 'profiles' AND natural_key = $2",
        )
        .bind(tenant.as_uuid())
        .bind(STANDARD)
        .fetch_one(&mut admin)
        .await
        .unwrap()
    }

    async fn fixture_tx(db: &kn_db::Db, tenant: TenantId) -> kn_db::PlatformTx<'_> {
        let mut tx = db.begin_platform("test: declared provenance fixture").await.unwrap();
        tx.security_metadata_exclusive(tenant).await.unwrap();
        sqlx::query("SELECT pg_advisory_xact_lock($1)")
            .bind(0x6b6e_5f61_646d_696e_i64)
            .execute(tx.conn())
            .await
            .unwrap();
        tx
    }

    /// R28: an absent record is created and recorded `CREATED` with the hash of the row as read
    /// back; a present record without provenance is adopted with its own hash and never written.
    #[sqlx::test(migrations = false)]
    async fn create_then_adopt(pool: PgPoolOptions, connect: PgConnectOptions) {
        let tdb = database(pool, connect).await;
        let a = tenant(&tdb, "acme").await;
        let items = install(&tdb.db(), base(), a).await;
        assert!(
            actions(&items, "profiles")
                .iter()
                .all(|(_, action)| *action == "CREATE")
        );
        let (ownership, hash) = provenance(&tdb, a).await;
        assert_eq!(ownership, "CREATED");
        // Today's Standard User row without the system-maintained `isSystem` (kn-dev spec p3/04
        // B13); the reference hash with it is recognised as the previous rule's.
        assert_eq!(
            hash.as_deref(),
            Some("13f8326b03d75e598842543d5c459f8010ed2e8abab45ca82a332f14831b5664"),
            "the hash of today's Standard User row"
        );

        let b = tenant(&tdb, "globex").await;
        let db = tdb.db();
        let mut tx = fixture_tx(&db, b).await;
        sqlx::query("INSERT INTO profile(id,tenant_id,name,description,is_system,updated_at) VALUES($1,$2,$3,'Ours',true,now())").bind(uuid::Uuid::now_v7()).bind(b.as_uuid()).bind(STANDARD).execute(tx.conn()).await.unwrap();
        tx.commit().await.unwrap();
        let items = install(&tdb.db(), base(), b).await;
        assert!(actions(&items, "profiles").contains(&(STANDARD.into(), "ADOPT")));
        let (ownership, hash) = provenance(&tdb, b).await;
        assert_eq!(ownership, "ADOPTED");
        assert!(hash.is_some());
        assert_eq!(description(&tdb, b).await.as_deref(), Some("Ours"), "never written");
        let items = install(&tdb.db(), upgraded("New text"), b).await;
        assert_eq!(actions(&items, "profiles"), [], "an adopted row is KEEP on upgrade");
        assert_eq!(description(&tdb, b).await.as_deref(), Some("Ours"));
    }

    /// C20: an unedited `CREATED` row gets the new package content.
    #[sqlx::test(migrations = false)]
    async fn upgrade_updates_unedited_created(pool: PgPoolOptions, connect: PgConnectOptions) {
        let tdb = database(pool, connect).await;
        let a = tenant(&tdb, "acme").await;
        install(&tdb.db(), base(), a).await;
        let (_, before) = provenance(&tdb, a).await;
        let items = install(&tdb.db(), upgraded("New text"), a).await;
        assert_eq!(actions(&items, "profiles"), [(STANDARD.into(), "UPDATE")]);
        assert_eq!(description(&tdb, a).await.as_deref(), Some("New text"));
        let (_, after) = provenance(&tdb, a).await;
        assert_ne!(before, after, "the new hash is recorded");
        let items = install(&tdb.db(), upgraded("New text"), a).await;
        assert_eq!(actions(&items, "profiles"), [], "then KEEP");
    }

    /// Kn-dev spec p3/04 B13: a hash recorded under the previous rule (system-maintained fields
    /// counted: R28's reference vector) still reads as unedited. An upgrade updates the row and
    /// re-records its hash under the current rule.
    #[sqlx::test(migrations = false)]
    async fn a_hash_of_the_previous_rule_reads_as_unedited(pool: PgPoolOptions, connect: PgConnectOptions) {
        let tdb = database(pool, connect).await;
        let a = tenant(&tdb, "acme").await;
        install(&tdb.db(), base(), a).await;
        let (_, current) = provenance(&tdb, a).await;
        let mut admin = tdb.admin().await;
        sqlx::query(
            "UPDATE package_resource SET content_hash = '46a5db701ddeeb56c28ef669d0c7ccb02ccdc6266530e560fcbdb22357ed3d87' \
             WHERE tenant_id = $1 AND resource_type = 'profiles' AND natural_key = $2",
        )
        .bind(a.as_uuid())
        .bind(STANDARD)
        .execute(&mut admin)
        .await
        .unwrap();
        let items = install(&tdb.db(), base(), a).await;
        assert_eq!(actions(&items, "profiles"), [], "KEEP: unedited");
        assert_eq!(
            provenance(&tdb, a).await.1,
            current,
            "re-recorded under the current rule"
        );
        sqlx::query(
            "UPDATE package_resource SET content_hash = '46a5db701ddeeb56c28ef669d0c7ccb02ccdc6266530e560fcbdb22357ed3d87' \
             WHERE tenant_id = $1 AND resource_type = 'profiles' AND natural_key = $2",
        )
        .bind(a.as_uuid())
        .bind(STANDARD)
        .execute(&mut admin)
        .await
        .unwrap();
        let items = install(&tdb.db(), upgraded("New text"), a).await;
        assert_eq!(actions(&items, "profiles"), [(STANDARD.into(), "UPDATE")]);
        assert_eq!(description(&tdb, a).await.as_deref(), Some("New text"));
    }

    /// C20: an edited row is never overwritten, whoever created it.
    #[sqlx::test(migrations = false)]
    async fn keeps_edited_and_adopted(pool: PgPoolOptions, connect: PgConnectOptions) {
        let tdb = database(pool, connect).await;
        let a = tenant(&tdb, "acme").await;
        install(&tdb.db(), base(), a).await;
        let db = tdb.db();
        let mut tx = fixture_tx(&db, a).await;
        sqlx::query("UPDATE profile SET description='Edited' WHERE tenant_id=$1 AND name=$2")
            .bind(a.as_uuid())
            .bind(STANDARD)
            .execute(tx.conn())
            .await
            .unwrap();
        tx.commit().await.unwrap();
        let items = install(&tdb.db(), upgraded("New text"), a).await;
        assert_eq!(actions(&items, "profiles"), [(STANDARD.into(), "KEEP_MODIFIED")]);
        assert_eq!(description(&tdb, a).await.as_deref(), Some("Edited"));
    }

    /// C20: a row the tenant deleted is never re-created.
    #[sqlx::test(migrations = false)]
    async fn never_recreates_deleted(pool: PgPoolOptions, connect: PgConnectOptions) {
        let tdb = database(pool, connect).await;
        let a = tenant(&tdb, "acme").await;
        install(&tdb.db(), base(), a).await;
        let db = tdb.db();
        let mut tx = fixture_tx(&db, a).await;
        sqlx::query("DELETE FROM profile WHERE tenant_id=$1 AND name=$2")
            .bind(a.as_uuid())
            .bind(STANDARD)
            .execute(tx.conn())
            .await
            .unwrap();
        tx.commit().await.unwrap();
        let items = install(&tdb.db(), upgraded("New text"), a).await;
        assert_eq!(actions(&items, "profiles"), [(STANDARD.into(), "KEEP_DELETED")]);
        assert_eq!(description(&tdb, a).await, None);
    }

    /// C20: an upgrade that drops a record keeps the row and reports it.
    #[sqlx::test(migrations = false)]
    async fn never_deletes(pool: PgPoolOptions, connect: PgConnectOptions) {
        let tdb = database(pool, connect).await;
        let a = tenant(&tdb, "acme").await;
        install(&tdb.db(), base(), a).await;
        let profiles = profiles_with(|records| records.retain(|r| r["name"] != STANDARD));
        let registry = registry_of(
            &[TEST_FILES, &[("records/profiles.json", profiles.as_str())]].concat(),
            Vec::new(),
        );
        let items = install(&tdb.db(), registry, a).await;
        assert_eq!(actions(&items, "profiles"), [(STANDARD.into(), "ORPHANED")]);
        assert_eq!(count(&tdb, "SELECT count(*) FROM profile").await, 9);
    }
}

/// Spec p2/08 → Tree membership: a package row is modified when its recorded hash is null or
/// differs from its current one.
#[test]
fn modified_when_hash_differs_or_is_null() {
    assert!(!modified(Some("abc"), "abc"));
    assert!(modified(Some("abc"), "abd"));
    assert!(modified(None, "abc"));
    assert_eq!(package_provenance("core"), "core");
    assert_eq!(package_provenance("kn-edge"), "module:kn-edge");
    assert_eq!(package_provenance("bundle:crm"), "bundle:crm");
}

/// Spec p2/08 → Tree membership: tenant rows and modified package rows are in the tree;
/// platform rows never; a personal item never.
#[test]
fn personal_items_are_never_in_tree() {
    assert!(in_tree(TENANT, false, false));
    assert!(!in_tree(TENANT, false, true));
    assert!(!in_tree("core", false, false));
    assert!(in_tree("core", true, false));
    assert!(!in_tree("core", true, true));
    assert!(in_tree("module:kn-edge", true, false));
    assert!(!in_tree(PLATFORM, true, false));
    assert!(!in_tree(PLATFORM, false, false));
}

// ---- Spec p2/41 R25: package upgrades of an admin view ----------------------------------------

#[test]
fn package_update_needs_a_created_modified_row_whose_package_moved() {
    let created = Some(Ownership::Created);
    assert!(package_update(created, Some("a"), "edited", Some("b")));
    assert!(
        !package_update(created, Some("a"), "edited", Some("a")),
        "package unchanged"
    );
    assert!(
        !package_update(created, Some("a"), "a", Some("b")),
        "unedited: the upgrade updates it"
    );
    assert!(!package_update(
        Some(Ownership::Adopted),
        Some("a"),
        "edited",
        Some("b")
    ));
    assert!(
        !package_update(created, Some("a"), "edited", None),
        "no packaged content"
    );
}

mod views {
    #![allow(clippy::unwrap_used)]

    use std::sync::Arc;

    use core_model::SystemCollectionRegistry;
    use kn_db::TenantId;
    use kn_db::testing::TestDatabase;
    use serde_json::{Value, json};
    use sqlx::postgres::{PgConnectOptions, PgPoolOptions};

    use crate::config::{self, ConfigTypes, NoPlatformRows};
    use crate::graph::NodeId;
    use crate::hooks::Hooks;
    use crate::loader::Item;
    use crate::store::Tx;
    use crate::testing::{TEST_FILES, begin, database, install, registry_of, tenant};

    const VIEW: &str = "core.views";
    const VIEWS_FILE: &str = include_str!("../../../../metadata/system/records/ui-views.json");

    fn base() -> Arc<SystemCollectionRegistry> {
        registry_of(TEST_FILES, Vec::new())
    }

    /// The core package with `core.views`' description changed: an upgrade.
    fn upgraded() -> Arc<SystemCollectionRegistry> {
        let mut file: Value = serde_json::from_str(VIEWS_FILE).unwrap();
        for record in file["records"].as_array_mut().unwrap() {
            if record["name"] == json!(VIEW) {
                record["description"] = json!("The upgraded description.");
            }
        }
        let text = serde_json::to_string(&file).unwrap();
        registry_of(
            &[TEST_FILES, &[("records/ui-views.json", text.as_str())]].concat(),
            Vec::new(),
        )
    }

    fn action(items: &[Item]) -> Option<&'static str> {
        items
            .iter()
            .find(|i| i.collection.as_deref() == Some("ui-views") && i.natural_key == VIEW)
            .map(|i| i.action.as_str())
    }

    async fn edit(tdb: &TestDatabase, tenant: TenantId) {
        let mut admin = tdb.admin().await;
        sqlx::query("UPDATE ui_view SET description = 'Edited by the tenant', updated_at = now() WHERE tenant_id = $1 AND name = $2")
            .bind(tenant.as_uuid())
            .bind(VIEW)
            .execute(&mut admin)
            .await
            .unwrap();
    }

    async fn description(tdb: &TestDatabase, tenant: TenantId) -> String {
        let mut admin = tdb.admin().await;
        sqlx::query_scalar("SELECT description FROM ui_view WHERE tenant_id = $1 AND name = $2")
            .bind(tenant.as_uuid())
            .bind(VIEW)
            .fetch_one(&mut admin)
            .await
            .unwrap()
    }

    /// `(modified, packageUpdate)` of the view, read with `registry`'s package as this binary's.
    async fn flags(tdb: &TestDatabase, tenant: TenantId, registry: Arc<SystemCollectionRegistry>) -> (bool, bool) {
        let types = ConfigTypes::new(registry);
        let db = tdb.db();
        let mut tx = begin(&db, tenant).await;
        let snapshot = config::load(&mut Tx::Tenant(&mut tx), &types, &Hooks::default(), &NoPlatformRows)
            .await
            .unwrap();
        tx.commit().await.unwrap();
        let item = &snapshot.items[&NodeId::new("ui-views", VIEW)];
        (item.modified, item.package_update)
    }

    /// R25: an edited row shows `packageUpdate` once the package's content moves, never before.
    #[sqlx::test(migrations = false)]
    async fn package_update_is_set_on_a_modified_row(pool: PgPoolOptions, connect: PgConnectOptions) {
        let tdb = database(pool, connect).await;
        let a = tenant(&tdb, "acme").await;
        install(&tdb.db(), base(), a).await;
        assert_eq!(flags(&tdb, a, base()).await, (false, false));
        assert_eq!(
            flags(&tdb, a, upgraded()).await,
            (false, false),
            "unedited: migrate updates it"
        );
        edit(&tdb, a).await;
        assert_eq!(flags(&tdb, a, base()).await, (true, false), "edited, package unchanged");
        assert_eq!(flags(&tdb, a, upgraded()).await, (true, true), "edited, package moved");
    }

    /// R25, Q2: an upgrade keeps an edited view whole and flags it.
    #[sqlx::test(migrations = false)]
    async fn package_update_upgrade_keeps_an_edited_view(pool: PgPoolOptions, connect: PgConnectOptions) {
        let tdb = database(pool, connect).await;
        let a = tenant(&tdb, "acme").await;
        install(&tdb.db(), base(), a).await;
        edit(&tdb, a).await;
        let items = install(&tdb.db(), upgraded(), a).await;
        assert_eq!(action(&items), Some("KEEP_MODIFIED"));
        assert_eq!(description(&tdb, a).await, "Edited by the tenant");
        assert_eq!(flags(&tdb, a, upgraded()).await, (true, true));
    }

    /// R25: an upgrade updates an unedited view, which then shows no update.
    #[sqlx::test(migrations = false)]
    async fn package_update_upgrades_an_unedited_view(pool: PgPoolOptions, connect: PgConnectOptions) {
        let tdb = database(pool, connect).await;
        let a = tenant(&tdb, "acme").await;
        install(&tdb.db(), base(), a).await;
        let items = install(&tdb.db(), upgraded(), a).await;
        assert_eq!(action(&items), Some("UPDATE"));
        assert_eq!(description(&tdb, a).await, "The upgraded description.");
        assert_eq!(flags(&tdb, a, upgraded()).await, (false, false));
    }
}
