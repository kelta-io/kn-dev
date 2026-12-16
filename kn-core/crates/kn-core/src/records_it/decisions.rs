//! Decision tables over the real hooks (kn-dev spec p10/05 R17-R23, R33): the save checks and
//! the tests that run on save. They live here, as the seal rule tests do, because only the core
//! service has the migrations and the hooks wired together.

use super::*;

fn attributes(tests: Value) -> Value {
    json!({
        "name": "levels",
        "inputs": [{"name": "amount", "type": "NUMBER", "required": true}],
        "outputs": [{"name": "level", "type": "NUMBER"}],
        "rows": [
            {"name": "big", "when": "amount > 100", "then": {"level": 2}},
            {"name": "any", "when": "true", "then": {"level": 1}}
        ],
        "tests": tests
    })
}

fn passing() -> Value {
    json!([{"name": "big", "inputs": {"amount": 500}, "expect": {"matched": true, "outputs": {"level": 2}}}])
}

fn failing() -> Value {
    json!([
        {"name": "big", "inputs": {"amount": 500}, "expect": {"matched": true, "outputs": {"level": 2}}},
        {"name": "small", "inputs": {"amount": 5}, "expect": {"matched": true, "outputs": {"level": 9}}}
    ])
}

/// R33: a save whose embedded test fails is refused `422 DECISION_TEST_FAILED` at the test's
/// pointer, naming the test and both answers; nothing is stored. The same table with the right
/// expectation saves, and a later edit that breaks a test is refused too.
#[sqlx::test(migrations = false)]
async fn a_failing_test_refuses_the_save(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let (status, body) = h
        .call(Method::POST, "decision-tables", Some(document(attributes(failing()))))
        .await;
    assert_eq!(
        (status, code(&body)),
        (StatusCode::UNPROCESSABLE_ENTITY, "DECISION_TEST_FAILED"),
        "{body}"
    );
    assert_eq!(body["errors"][0]["source"]["pointer"], "/data/attributes/tests/1");
    assert_eq!(body["errors"][0]["meta"]["test"], "small");
    assert_eq!(body["errors"][0]["meta"]["expected"]["outputs"]["level"], 9);
    assert_eq!(body["errors"][0]["meta"]["actual"]["outputs"]["level"], 1);
    assert_eq!(h.count("decision-tables").await, 0);

    let created = h.create("decision-tables", attributes(passing())).await;
    assert_eq!(h.count("decision-tables").await, 1);
    // An edit of a row that breaks the stored test is refused, and the table keeps its rows.
    let id = super::id(&created);
    let (status, body) = h
        .call(
            Method::PATCH,
            &format!("decision-tables/{id}"),
            Some(document(json!({"rows": [{"name": "big", "when": "amount > 100", "then": {"level": 3}}, {"when": "true", "then": {"level": 1}}]}))),
        )
        .await;
    assert_eq!(
        (status, code(&body)),
        (StatusCode::UNPROCESSABLE_ENTITY, "DECISION_TEST_FAILED"),
        "{body}"
    );
    h.stop().await;
}

/// R18, R19, R23: a row's `when` sees inputs only (a clock or an unknown name is refused at the
/// row's pointer), a `then` value is typed to its output, and identical `unique` conditions are
/// `decisionOverlap`.
#[sqlx::test(migrations = false)]
async fn a_bad_definition_is_refused_at_its_pointer(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let mut bad = attributes(json!([]));
    bad["rows"] = json!([{"when": "TODAY() > amount", "then": {"level": 1}}]);
    let (status, body) = h.call(Method::POST, "decision-tables", Some(document(bad))).await;
    assert_eq!(
        (status, code(&body)),
        (StatusCode::BAD_REQUEST, "FORMULA_INVALID"),
        "{body}"
    );
    assert_eq!(body["errors"][0]["source"]["pointer"], "/data/attributes/rows/0/when");

    let mut typed = attributes(json!([]));
    typed["rows"] = json!([{"when": "true", "then": {"level": "high"}}]);
    let (status, body) = h.call(Method::POST, "decision-tables", Some(document(typed))).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(
        body["errors"][0]["source"]["pointer"],
        "/data/attributes/rows/0/then/level"
    );

    let mut overlap = attributes(json!([]));
    overlap["hitPolicy"] = json!("unique");
    overlap["rows"] = json!([
        {"when": "amount > 1", "then": {"level": 1}},
        {"when": "amount  >  1", "then": {"level": 2}}
    ]);
    let (status, body) = h.call(Method::POST, "decision-tables", Some(document(overlap))).await;
    assert_eq!(
        (status, code(&body)),
        (StatusCode::BAD_REQUEST, "decisionOverlap"),
        "{body}"
    );
    assert_eq!(h.count("decision-tables").await, 0);
    h.stop().await;
}
