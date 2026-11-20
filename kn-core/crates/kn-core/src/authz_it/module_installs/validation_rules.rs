//! Kn-dev spec p6/01 C9 on the core process as `serve` wires it: a module package ships a
//! validation rule for its own collection. The apply writes it as the consenting admin, the
//! record write meets it, an uninstall removes it, a tenant's deactivation survives an upgrade,
//! and a rule on a collection the package does not create is a plan blocker.

use super::*;

const COLLECTION: &str = "acc_rule_items";
const RULE: &str = "low-before-high";

fn rule(collection: &str) -> Value {
    json!({
        "collectionId": collection,
        "name": RULE,
        "errorConditionFormula": "AND(NOT(ISBLANK(low)), NOT(ISBLANK(high)), high < low)",
        "errorMessage": "High is below low.",
        "errorField": "high",
    })
}

fn module(id: &'static str, version: &'static str, rule_on: &str) -> Version<'static> {
    let field =
        |name: &str| json!({ "collectionId": COLLECTION, "name": name, "fieldType": "INTEGER", "displayName": name });
    Version {
        id,
        version,
        files: vec![
            records("collections", json!([collection_row(COLLECTION, "Rule items")])),
            records("fields", json!([field("low"), field("high")])),
            records("validation-rules", json!([rule(rule_on)])),
        ],
        permissions: json!({ "system": [], "objects": [{ "collection": COLLECTION, "actions": ["read"] }] }),
    }
}

/// The admin's create of a record, retried while the new collection is not served yet.
async fn create(f: &Fixture, attributes: Value) -> (StatusCode, Value) {
    let body = json!({ "data": { "type": COLLECTION, "attributes": attributes } });
    let mut answer = (StatusCode::SERVICE_UNAVAILABLE, Value::Null);
    for _ in 0..100 {
        answer =
            f.h.call(
                Method::POST,
                &api_path(&f.h.b, COLLECTION),
                &f.h.b,
                Some(f.h.b.admin),
                Some(body.clone()),
            )
            .await;
        if answer.0 != StatusCode::SERVICE_UNAVAILABLE && answer.0 != StatusCode::NOT_FOUND {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    answer
}

/// The packaged rule's `(id, active, provenance)`, if it exists.
async fn rule_row(f: &Fixture) -> Option<(Uuid, bool, Option<String>)> {
    let mut admin = f.h.tdb.admin().await;
    sqlx::query_as(
        "SELECT r.id, r.active, p.package_key FROM validation_rule r
           LEFT JOIN package_resource p ON p.tenant_id = r.tenant_id AND p.resource_id = r.id
          WHERE r.tenant_id = $1 AND r.name = $2",
    )
    .bind(f.h.b.uuid())
    .bind(RULE)
    .fetch_optional(&mut admin)
    .await
    .unwrap()
}

#[sqlx::test(migrations = false)]
async fn a_packaged_validation_rule_refuses_and_uninstalls(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect, &[]).await;

    // A rule on a collection the package does not create is a blocker at plan time.
    let foreign = f.stored(&module("acc-foreign", "1.0.0", "users")).await;
    let (status, plan) = f.plan(&install_of(&foreign)).await;
    assert_eq!(status, StatusCode::OK, "{plan}");
    // The formula's fields are not users' either (REFERENCE_UNRESOLVED); the confinement is its
    // own blocker.
    let blocker = plan["data"]["attributes"]["blockers"]
        .as_array()
        .unwrap()
        .iter()
        .find(|blocker| blocker["code"] == "MODULE_COLLECTION_NOT_OWN")
        .unwrap_or_else(|| panic!("{plan}"))
        .clone();
    assert_eq!(blocker["meta"]["type"], "validation-rules", "{plan}");
    assert_eq!(blocker["meta"]["key"], format!("users:{RULE}"), "{plan}");
    assert_eq!(blocker["meta"]["collection"], "users", "{plan}");

    // The own-collection rule installs with the package and refuses a bad write.
    let first = f.stored(&module("acc-rules", "1.0.0", COLLECTION)).await;
    let (install, _) = f.install(&first).await;
    f.settled(install).await;
    let (id, active, provenance) = rule_row(&f).await.expect("the packaged rule is written");
    assert!(active);
    assert_eq!(provenance.as_deref(), Some("module:acc-rules"));
    let (status, answer) = create(&f, json!({ "low": 5, "high": 1 })).await;
    assert_eq!(
        (status, code(&answer)),
        (StatusCode::UNPROCESSABLE_ENTITY, "VALIDATION_RULE_FAILED"),
        "{answer}"
    );
    assert_eq!(
        answer["errors"][0]["source"]["pointer"], "/data/attributes/high",
        "{answer}"
    );
    let (status, answer) = create(&f, json!({ "low": 1, "high": 5 })).await;
    assert_eq!(status, StatusCode::CREATED, "{answer}");

    // A tenant deactivates the rule; an upgrade keeps the edit.
    let path = format!("{}/{id}", api_path(&f.h.b, "validation-rules"));
    let body = json!({ "data": { "type": "validation-rules", "id": id, "attributes": { "active": false } } });
    let (status, answer) =
        f.h.call(Method::PATCH, &path, &f.h.b, Some(f.h.b.admin), Some(body))
            .await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    let second = f.stored(&module("acc-rules", "1.0.1", COLLECTION)).await;
    f.applied(&upgrade_of(install, &second), true).await;
    f.settled(install).await;
    let (_, active, _) = rule_row(&f).await.expect("the rule stays");
    assert!(!active, "the tenant's deactivation survives the upgrade");
    let (status, answer) = create(&f, json!({ "low": 5, "high": 1 })).await;
    assert_eq!(
        status,
        StatusCode::CREATED,
        "an inactive rule refuses nothing: {answer}"
    );

    // The uninstall removes the rule with its collection.
    f.applied(&uninstall_of(install, true), true).await;
    assert!(rule_row(&f).await.is_none(), "the uninstall removes the packaged rule");
}
