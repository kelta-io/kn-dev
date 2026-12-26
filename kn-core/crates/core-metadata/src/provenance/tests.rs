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

/// A field added to a collection reads back as `null` on every row stored before it, and a hash
/// recorded then never had the key. Such a row is unmodified: `components` gained `bundle` and
/// `authorPermission` after rows were installed, and every installed component read as
/// tenant-modified, so no package upgrade reached it (a view builder showed `kn.record-list` 1.0.0,
/// placements `["route"]`, against views written for 1.6.1).
#[test]
fn a_field_added_since_the_hash_is_not_a_modification() {
    let registry = registry_with(&[], Vec::new());
    let components = registry.get("components").expect("core components");
    let installed = json!({
        "key": "kn.stack",
        "displayName": "Stack",
        "description": "A vertical stack.",
        "category": "layout",
        "icon": "rows",
        "version": "1.0.0",
        "placements": ["route"],
        "codeExport": null,
        "propsSchema": {"type": "object"},
        "events": [],
        "slots": [],
        "testIds": [],
        "a11y": {},
    });
    let installed = installed.as_object().cloned().unwrap_or_default();
    // The hash as it was recorded: `codeExport` was a field then, so its null is content.
    let recorded = content_hash(components, &installed);
    let mut now = installed.clone();
    now.insert("bundle".into(), Value::Null);
    now.insert("authorPermission".into(), Value::Null);
    assert_ne!(content_hash(components, &now), recorded, "the read-back shape changed");
    assert!(recorded_by_legacy_rule(components, &now, Some(&recorded)));

    // A real edit still reads as one, null or not.
    let mut edited = now.clone();
    edited.insert("codeExport".into(), json!({"module": "@x/y", "name": "Z"}));
    assert!(!recorded_by_legacy_rule(components, &edited, Some(&recorded)));
    let mut cleared = now.clone();
    cleared.insert("icon".into(), Value::Null);
    assert!(!recorded_by_legacy_rule(components, &cleared, Some(&recorded)));
    let mut set = now.clone();
    set.insert("bundle".into(), json!("setup"));
    assert!(!recorded_by_legacy_rule(components, &set, Some(&recorded)));
    // A hash under the current rule is not a legacy one.
    assert!(!recorded_by_legacy_rule(
        components,
        &now,
        Some(&content_hash(components, &now))
    ));
}

/// A field added with a default reads back at it on older rows (`permissions` gained
/// `serviceGrantable` and `delegationGrantable`, default `true`), and is not an edit either.
#[test]
fn a_defaulted_field_added_since_the_hash_is_not_a_modification() {
    let registry = registry_with(&[], Vec::new());
    let permissions = registry.get("permissions").expect("core permissions");
    let installed = json!({
        "name": "VIEW_SETUP",
        "displayName": "View Setup",
        "description": "View the setup and configuration area",
        "category": "Application Setup",
        "sortOrder": 10,
        "platformOnly": false,
        "dataActions": [],
        "copies": [],
    });
    let installed = installed.as_object().cloned().unwrap_or_default();
    let recorded = content_hash(permissions, &installed);
    let mut now = installed.clone();
    now.insert("serviceGrantable".into(), json!(true));
    now.insert("delegationGrantable".into(), json!(true));
    assert!(recorded_by_legacy_rule(permissions, &now, Some(&recorded)));
    let mut edited = now.clone();
    edited.insert("serviceGrantable".into(), json!(false));
    assert!(!recorded_by_legacy_rule(permissions, &edited, Some(&recorded)));
    let mut renamed = now.clone();
    renamed.insert("displayName".into(), json!("Setup viewer"));
    assert!(!recorded_by_legacy_rule(permissions, &renamed, Some(&recorded)));
}

// Complete read-back shape of the old core RICH_TEXT catalog entry (before migration
// 0113), with today's nullable/default columns. The independently computed vectors
// below deliberately keep all the other unset fields. No staging records or hashes are used.
fn historical_field_type() -> Record {
    json!({
        "id":"0190f0a0-0000-7000-8000-000000000001",
        "key":"RICH_TEXT", "displayName":"Rich Text",
        "description":"Formatted text, stored as HTML.",
        "computed":false, "platformDerived":false, "storageType":"text",
        "storageConfig":null, "validation":null, "companions":null, "unique":false,
        "schema":null, "codec":null, "aliases":["rich_text"], "relationship":null,
        "renderer":"rich_text", "formatter":null, "masking":null,
        "search":"fulltext", "behavior":null, "active":true
    })
    .as_object()
    .cloned()
    .unwrap_or_default()
}

const FIELD_TYPE_PRE_BEHAVIOR: &str = "f7c32b02dfb14fcc454ac750b19a803fc181257dcbec9f4ad7f9d9bb5f491d51";
const FIELD_TYPE_PRE_CODEC: &str = "c577c82f732ed9b38dcd2e4162bb562587d5150bca2b93b0448eef6399bac3cc";
const FIELD_TYPE_PRE_B13: &str = "14ed4a469c779e79bd336d91fbec2e574a4fadaa63d342895ba82a70312a7910";

#[test]
fn field_type_historical_suffix_matches_above_the_generic_cap() {
    let registry = registry_with(&[], Vec::new());
    let field_types = registry.get("field-types").expect("kernel field-types");
    let row = historical_field_type();
    let content = content_of(field_types, &row, true);
    assert_eq!(
        content
            .iter()
            .filter(|(key, value)| unset(field_types, key, value))
            .count(),
        12
    );
    let old_mode = content_of(field_types, &row, false);
    assert_eq!(
        old_mode
            .iter()
            .filter(|(key, value)| unset(field_types, key, value))
            .count(),
        13
    );
    assert!(recorded_by_legacy_rule(
        field_types,
        &row,
        Some(&hash_of(&Value::Object(old_mode)))
    ));
    for (keys, mode, hash) in [
        (&["behavior"][..], true, FIELD_TYPE_PRE_BEHAVIOR),
        (&["codec", "behavior"][..], true, FIELD_TYPE_PRE_CODEC),
        (&["codec", "behavior"][..], false, FIELD_TYPE_PRE_B13),
    ] {
        let mut earlier = content_of(field_types, &row, mode);
        for key in keys {
            earlier.remove(*key);
        }
        assert_eq!(hash_of(&Value::Object(earlier)), hash);
        assert!(recorded_by_legacy_rule(field_types, &row, Some(hash)));
    }
    // Eleven unset members still exceeds the cap. The value of `codec` is retained in the
    // exact earlier hash if it existed before behavior joined.
    let mut with_codec = row.clone();
    with_codec.insert("codec".into(), json!("rich-text"));
    with_codec.insert("storageType".into(), json!("json"));
    let mut earlier = content_of(field_types, &with_codec, true);
    assert_eq!(
        earlier
            .iter()
            .filter(|(key, value)| unset(field_types, key, value))
            .count(),
        11
    );
    earlier.remove("behavior");
    assert!(recorded_by_legacy_rule(
        field_types,
        &with_codec,
        Some(&hash_of(&Value::Object(earlier)))
    ));
    assert!(!recorded_by_legacy_rule(
        field_types,
        &row,
        Some(&content_hash(field_types, &row))
    ));
    assert!(!recorded_by_legacy_rule(field_types, &row, None));
    assert!(!recorded_by_legacy_rule(field_types, &row, Some("unrecognized")));
}

#[test]
fn field_type_historical_suffix_does_not_hide_edits_or_other_omissions() {
    let registry = registry_with(&[], Vec::new());
    let field_types = registry.get("field-types").expect("kernel field-types");
    let row = historical_field_type();
    for (key, value) in [
        ("description", json!("Tenant edit")),
        ("renderer", Value::Null),
        ("codec", json!("rich-text")),
        ("behavior", json!("defined-values")),
        ("behavior", json!("none")),
    ] {
        let mut edited = row.clone();
        edited.insert(key.to_owned(), value);
        assert!(
            !recorded_by_legacy_rule(field_types, &edited, Some(FIELD_TYPE_PRE_CODEC)),
            "{key}"
        );
    }
    let mut edited = row.clone();
    edited.insert("platformDerived".into(), json!(true));
    assert!(!recorded_by_legacy_rule(field_types, &edited, Some(FIELD_TYPE_PRE_B13)));
    // Dropping only codec or an unrelated unset field is not a historical suffix above the cap.
    for hash in [
        "6dabc5e6cb3ee78cd8ed5f4ad53ecea1ebbf0bbd804e48025d87e7be81b4ae6e",
        "9b3c3edaf72025f676948cf4348d74d09ff6a2518a3a5cf42e9c111094e909af",
    ] {
        assert!(!recorded_by_legacy_rule(field_types, &row, Some(hash)));
    }
    // The generic limit is unchanged for another collection even where its names happen to
    // include the same two unset members as field-types.
    let mut fields = vec![
        json!({"name":"name","type":"STRING","required":true}),
        json!({"name":"codec","type":"STRING"}),
        json!({"name":"behavior","type":"STRING"}),
    ];
    let mut generic = Record::from_iter([
        ("name".to_owned(), json!("Fixture")),
        ("codec".to_owned(), Value::Null),
        ("behavior".to_owned(), Value::Null),
    ]);
    for i in 0..9 {
        let key = format!("optional{i}");
        fields.push(json!({"name":key,"type":"STRING"}));
        generic.insert(key, Value::Null);
    }
    let spec=json!({"name":"legacy-things","displayName":"Legacy things","table":"legacy_thing","idPrefix":"zlg","fields":fields}).to_string();
    let generic_registry = registry_with(&[("collections/legacy-things.json", spec.as_str())], Vec::new());
    let other = generic_registry.get("legacy-things").expect("fixture collection");
    let content = content_of(other, &generic, true);
    assert_eq!(
        content.iter().filter(|(key, value)| unset(other, key, value)).count(),
        11
    );
    let mut earlier = content;
    earlier.remove("behavior");
    assert!(!recorded_by_legacy_rule(
        other,
        &generic,
        Some(&hash_of(&Value::Object(earlier)))
    ));
}

#[test]
fn historical_field_type_is_not_added_to_the_tenant_config_tree() {
    use crate::config::{ConfigTypes, NoPlatformRows, ProvenanceRow, build};
    use crate::hooks::Hooks;
    use std::collections::{BTreeMap, HashMap};
    let types = ConfigTypes::new(std::sync::Arc::new(registry_with(&[], Vec::new())));
    let row = historical_field_type();
    let id = Uuid::parse_str(row["id"].as_str().expect("fixture id")).expect("fixture uuid");
    let provenance = HashMap::from([(
        ("field-types".to_owned(), id),
        ProvenanceRow {
            package: CORE_PACKAGE.to_owned(),
            hash: Some(FIELD_TYPE_PRE_CODEC.to_owned()),
            ownership: Some(Ownership::Created),
        },
    )]);
    let snapshot = |record| {
        build(
            &types,
            &Hooks::default(),
            &NoPlatformRows,
            BTreeMap::from([("field-types".to_owned(), vec![record])]),
            &provenance,
        )
    };
    let actual = snapshot(row.clone());
    let item = actual.items.values().next().expect("one field type");
    assert!(!item.modified);
    assert!(!item.in_tree);
    assert!(!item.package_update);
    let mut edited = row;
    edited.insert("description".into(), json!("Tenant edit"));
    let actual = snapshot(edited);
    let item = actual.items.values().next().expect("one field type");
    assert!(item.modified);
    assert!(item.in_tree);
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
        // B13), with kn-dev spec p9/07's empty `assignableProfiles` and p10/19's `touchMode`; the reference hash with
        // `isSystem` is recognised as the previous rule's.
        assert_eq!(
            hash.as_deref(),
            Some("486457280c9fc7b750a7c178637203eb5d4d0f30e8ba086f1fa079e9fce2674c"),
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

    /// A hash recorded before a field joined the collection: the row read back without the
    /// member then, and with it unset (`null` or its default) now. The row is unedited, so an
    /// upgrade updates it, as staging's `components` rows were not (kn-core 0.27.0 hashes, before
    /// `bundle` and `authorPermission`).
    #[sqlx::test(migrations = false)]
    async fn a_hash_from_before_a_field_reads_as_unedited(pool: PgPoolOptions, connect: PgConnectOptions) {
        let tdb = database(pool, connect).await;
        let a = tenant(&tdb, "acme").await;
        let registry = base();
        install(&tdb.db(), registry.clone(), a).await;
        let profiles = registry.get("profiles").unwrap();
        // `description` stands in for the field added since: the row reads it back as `null`, and
        // the recorded hash never had the member.
        let mut admin = tdb.admin().await;
        sqlx::query("UPDATE profile SET description = NULL WHERE tenant_id = $1 AND name = $2")
            .bind(a.as_uuid())
            .bind(STANDARD)
            .execute(&mut admin)
            .await
            .unwrap();
        let db = tdb.db();
        let mut tx = db.begin_platform("test: read the row").await.unwrap();
        let id: uuid::Uuid = sqlx::query_scalar("SELECT id FROM profile WHERE tenant_id = $1 AND name = $2")
            .bind(a.as_uuid())
            .bind(STANDARD)
            .fetch_one(tx.conn())
            .await
            .unwrap();
        let row = crate::store::find(&mut crate::store::Tx::PlatformFor(&mut tx, a), profiles, id, false)
            .await
            .unwrap()
            .unwrap();
        tx.commit().await.unwrap();
        assert_eq!(row.get("description"), Some(&serde_json::Value::Null), "{row:?}");
        let mut before = row.clone();
        before.remove("description");
        let earlier = super::content_hash(profiles, &before);
        assert_ne!(earlier, super::content_hash(profiles, &row));
        sqlx::query(
            "UPDATE package_resource SET content_hash = $3 \
             WHERE tenant_id = $1 AND resource_type = 'profiles' AND natural_key = $2",
        )
        .bind(a.as_uuid())
        .bind(STANDARD)
        .bind(&earlier)
        .execute(&mut admin)
        .await
        .unwrap();
        let items = install(&tdb.db(), upgraded("New text"), a).await;
        assert_eq!(actions(&items, "profiles"), [(STANDARD.into(), "UPDATE")]);
        assert_eq!(description(&tdb, a).await.as_deref(), Some("New text"));
    }

    /// The historical field-types omission is accepted by the ordinary package loader.
    /// A current row is rehashed in place, an old rich-text catalog row is upgraded by the
    /// package, and a genuine edit stays KEEP_MODIFIED. No reset or schema-data conversion.
    #[sqlx::test(migrations = false)]
    async fn field_type_historical_hash_rehashes_and_upgrades_without_overwriting_edits(
        pool: PgPoolOptions,
        connect: PgConnectOptions,
    ) {
        use super::{content_hash, content_of, hash_of};
        use crate::store::{self, Tx};
        use serde_json::Value;
        let tdb = database(pool, connect).await;
        let tenant = tenant(&tdb, "acme").await;
        let registry = base();
        let collection = registry.get("field-types").unwrap();
        let db = tdb.db();
        install(&db, registry.clone(), tenant).await;
        let mut admin = tdb.admin().await;
        let read = |key: &'static str| {
            let db = db.clone();
            async move {
                let mut tx = db
                    .begin_platform("test: read field-type provenance fixture")
                    .await
                    .unwrap();
                let id: uuid::Uuid = sqlx::query_scalar("SELECT id FROM field_type WHERE tenant_id=$1 AND key=$2")
                    .bind(tenant.as_uuid())
                    .bind(key)
                    .fetch_one(tx.conn())
                    .await
                    .unwrap();
                let row = store::find(&mut Tx::PlatformFor(&mut tx, tenant), collection, id, false)
                    .await
                    .unwrap()
                    .unwrap();
                tx.rollback().await.unwrap();
                row
            }
        };
        let hash = |row: &super::Record, suffix: &[&str]| {
            let mut earlier = content_of(collection, row, true);
            for key in suffix {
                earlier.remove(*key);
            }
            hash_of(&Value::Object(earlier))
        };
        let string = read("STRING").await;
        let string_legacy = hash(&string, &["codec", "behavior"]);
        let now = content_hash(collection, &string);
        assert_ne!(string_legacy, now);
        sqlx::query("UPDATE package_resource SET content_hash=$3 WHERE tenant_id=$1 AND package_key='core' AND resource_type='field-types' AND natural_key=$2 AND ownership='CREATED'").bind(tenant.as_uuid()).bind("STRING").bind(&string_legacy).execute(&mut admin).await.unwrap();
        let items = install(&db, registry.clone(), tenant).await;
        assert!(
            !actions(&items, "field-types").iter().any(|(key, _)| key == "STRING"),
            "unchanged STRING is KEEP"
        );
        let rehashed:String=sqlx::query_scalar("SELECT content_hash FROM package_resource WHERE tenant_id=$1 AND package_key='core' AND resource_type='field-types' AND natural_key='STRING'").bind(tenant.as_uuid()).fetch_one(&mut admin).await.unwrap();
        assert_eq!(rehashed, now);
        // Model the stored source catalog definition before the approved rich-text codec upgrade.
        let mut tx = fixture_tx(&db, tenant).await;
        sqlx::query("UPDATE field_type SET description='Formatted text, stored as HTML.',storage_type='text',codec=NULL WHERE tenant_id=$1 AND key='RICH_TEXT'").bind(tenant.as_uuid()).execute(tx.conn()).await.unwrap();
        tx.commit().await.unwrap();
        let rich = read("RICH_TEXT").await;
        let rich_legacy = hash(&rich, &["codec", "behavior"]);
        sqlx::query("UPDATE package_resource SET content_hash=$3 WHERE tenant_id=$1 AND package_key='core' AND resource_type='field-types' AND natural_key=$2 AND ownership='CREATED'").bind(tenant.as_uuid()).bind("RICH_TEXT").bind(&rich_legacy).execute(&mut admin).await.unwrap();
        let items = install(&db, registry.clone(), tenant).await;
        assert!(actions(&items, "field-types").contains(&("RICH_TEXT".to_owned(), "UPDATE")));
        let upgraded = read("RICH_TEXT").await;
        assert_eq!(upgraded["codec"], "rich-text");
        assert_eq!(upgraded["storageType"], "json");
        let rehashed:String=sqlx::query_scalar("SELECT content_hash FROM package_resource WHERE tenant_id=$1 AND package_key='core' AND resource_type='field-types' AND natural_key='RICH_TEXT'").bind(tenant.as_uuid()).fetch_one(&mut admin).await.unwrap();
        assert_eq!(rehashed, content_hash(collection, &upgraded));
        // Same historical STRING receipt, but change an actual retained member.
        sqlx::query("UPDATE package_resource SET content_hash=$3 WHERE tenant_id=$1 AND package_key='core' AND resource_type='field-types' AND natural_key=$2 AND ownership='CREATED'").bind(tenant.as_uuid()).bind("STRING").bind(&string_legacy).execute(&mut admin).await.unwrap();
        let mut tx = fixture_tx(&db, tenant).await;
        sqlx::query("UPDATE field_type SET description='Fixture edit' WHERE tenant_id=$1 AND key='STRING'")
            .bind(tenant.as_uuid())
            .execute(tx.conn())
            .await
            .unwrap();
        tx.commit().await.unwrap();
        let items = install(&db, registry.clone(), tenant).await;
        assert!(actions(&items, "field-types").contains(&("STRING".to_owned(), "KEEP_MODIFIED")));
        assert_eq!(read("STRING").await["description"], "Fixture edit");
        let retained:String=sqlx::query_scalar("SELECT content_hash FROM package_resource WHERE tenant_id=$1 AND package_key='core' AND resource_type='field-types' AND natural_key='STRING'").bind(tenant.as_uuid()).fetch_one(&mut admin).await.unwrap();
        assert_eq!(retained, string_legacy);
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
