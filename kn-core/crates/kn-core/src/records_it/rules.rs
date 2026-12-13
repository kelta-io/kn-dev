//! Validation rules over the real hooks (spec p2/26): the rule tests that need the definition
//! version or the cascade. They live here as the other tests of this file do: only the core
//! service has the migrations and the hooks wired together.

use super::*;
use core_model::VALIDATION_RULES;

/// A rule on `collection`, committed; without `echo` this process keeps the old definition.
async fn rule(h: &Harness, collection: Uuid, attributes: Value, echo: bool) -> Uuid {
    let actor = h.actor();
    let request = Request::testing(&actor, None, None);
    let rules = h.pipeline.registry().get(VALIDATION_RULES).unwrap();
    let mut body = json!({"collectionId": collection.to_string()});
    body.as_object_mut()
        .unwrap()
        .extend(attributes.as_object().unwrap().clone());
    let mut tx =
        h.db.begin_tenant(&h.scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    let written = h
        .pipeline
        .create(&mut Tx::Tenant(&mut tx), &request, rules, record(body))
        .await
        .unwrap();
    let id = id_of(&written.record);
    h.commit(tx, written.pending, echo).await;
    id
}

fn too_big() -> Value {
    json!({
        "name": "too_big",
        "errorConditionFormula": "size > 5",
        "errorMessage": "Too big",
    })
}

/// C5: a committed rule is in force on a pod that has not heard of it: the write finds the
/// definition version moved, retries from the database and meets the rule. Spec p2/26 names this
/// `core-query::a_stale_definition_runs_the_new_rule` as well.
#[sqlx::test(migrations = false)]
async fn a_rule_write_makes_a_stale_pod_retry(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let gadgets = h.define("gadgets", Some("name"), gadget_fields(), true).await;
    rule(&h, gadgets, too_big(), false).await;
    let (status, body) = h
        .call(Method::POST, "gadgets", Some(document(json!({"name": "a", "size": 9}))))
        .await;
    assert_eq!(
        (status, code(&body)),
        (StatusCode::UNPROCESSABLE_ENTITY, "VALIDATION_RULE_FAILED"),
        "{body}"
    );
    assert_eq!(body["errors"][0]["detail"], "Too big");
    assert_eq!(h.count("gadgets").await, 0);
    h.stop().await;
}

/// C5, the other way: a refusal by a rule deleted since is not the answer of a stale pod.
#[sqlx::test(migrations = false)]
async fn a_deleted_rule_refuses_nothing_on_a_stale_pod(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let gadgets = h.define("gadgets", Some("name"), gadget_fields(), true).await;
    let held = rule(&h, gadgets, too_big(), true).await;
    h.system_write(VALIDATION_RULES, Some(held), json!({})).await;
    let created = h.create("gadgets", json!({"name": "a", "size": 9})).await;
    assert_eq!(created["attributes"]["size"], 9);
    h.stop().await;
}

/// C6: clearing a lookup in a delete cascade is no user's edit, so a rule cannot stop it.
#[sqlx::test(migrations = false)]
async fn lookup_clear_skips_rules(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    h.define("tasks", None, json!([{"name": "title", "type": "STRING"}]), true)
        .await;
    let linkrefs = h
        .define(
            "linkrefs",
            None,
            json!([
                {"name": "label", "type": "STRING"},
                {"name": "task", "type": "LOOKUP", "reference": {"collection": "tasks"}},
            ]),
            true,
        )
        .await;
    let task = super::id(&h.create("tasks", json!({"title": "t"})).await);
    let link = super::id(
        &h.create_document(
            "linkrefs",
            linked(json!({"label": "l"}), &[("task", "tasks", Some(&task))]),
        )
        .await,
    );
    let needs_task = json!({
        "name": "needs_task",
        "errorConditionFormula": "ISBLANK(task)",
        "errorMessage": "A task is required",
    });
    rule(&h, linkrefs, needs_task, true).await;
    let (status, body) = h.call(Method::DELETE, &format!("tasks/{task}"), None).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let (status, body) = h.call(Method::GET, &format!("linkrefs/{link}"), None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(*related(&body["data"], "task"), Value::Null, "{body}");
    h.stop().await;
}

/// Spec p2/21 R7: a rule runs on the write's plain record, which holds no protected value, so a
/// rule reading one would judge a `null`. Its save is refused, directly or through a formula.
#[sqlx::test(migrations = false)]
async fn a_rule_cannot_read_a_protected_field(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let notes = h
        .define(
            "notes",
            None,
            json!([
                {"name": "title", "type": "STRING"},
                {"name": "sealed", "type": "STRING", "encrypted": true},
                {"name": "shout", "type": "FORMULA",
                 "formula": {"expression": "UPPER(sealed)", "returnType": "TEXT"}},
            ]),
            true,
        )
        .await;
    let actor = h.actor();
    let request = Request::testing(&actor, None, None);
    let rules = h.pipeline.registry().get(VALIDATION_RULES).unwrap();
    for expression in ["sealed = 'x'", "shout = 'x'"] {
        let body = json!({
            "collectionId": notes.to_string(),
            "name": "reads_sealed",
            "errorConditionFormula": expression,
            "errorMessage": "No",
        });
        let mut tx =
            h.db.begin_tenant(&h.scope, kn_db::NodeBinding::root("test"))
                .await
                .unwrap();
        let refused = h
            .pipeline
            .create(&mut Tx::Tenant(&mut tx), &request, rules, record(body))
            .await
            .expect_err("a rule reading a protected field is refused");
        assert!(format!("{refused:?}").contains("PROTECTED_FIELD"), "{refused:?}");
        tx.rollback().await.unwrap();
    }
    h.stop().await;
}
