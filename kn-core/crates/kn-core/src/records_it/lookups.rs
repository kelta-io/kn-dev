//! Kn-dev spec p10/05 R1-R13: `LOOKUP` and `LOOKUPREQUIRED` over the real hooks, the real record
//! routes and Postgres. A formula field reads a dated reference collection; a validation rule
//! judges a write by it; a table the formula may not read is refused at save.

use super::*;
use core_model::VALIDATION_RULES;

/// `rates` (tenant tree scope; one row per region and period) and `orders` that look it up.
async fn setup(h: &Harness) -> Uuid {
    h.define_with(
        "rates",
        json!([
            {"name": "region", "type": "STRING", "required": true},
            {"name": "startsOn", "type": "DATE", "required": true},
            {"name": "endsOn", "type": "DATE"},
            {"name": "rate", "type": "DOUBLE"},
        ]),
        json!({
            "treeScope": "tenant",
            "rangeKeys": [{"key": ["region"], "from": "startsOn", "to": "endsOn"}],
        }),
    )
    .await
    .unwrap();
    for (region, from, to, rate) in [
        ("EU", "2026-01-01", Some("2026-06-30"), 0.1),
        ("EU", "2026-07-01", None, 0.2),
        ("US", "2026-01-01", None, 0.3),
    ] {
        h.create(
            "rates",
            json!({"region": region, "startsOn": from, "endsOn": to, "rate": rate}),
        )
        .await;
    }
    h.define(
        "orders",
        None,
        json!([
            {"name": "region", "type": "STRING"},
            {"name": "placedOn", "type": "DATE"},
            {"name": "rate", "type": "FORMULA",
             "formula": {"expression": "LOOKUP(\"rates\", \"rate\", placedOn, \"region\", region)", "returnType": "NUMBER"}},
            {"name": "needed", "type": "FORMULA",
             "formula": {"expression": "LOOKUPREQUIRED(\"rates\", \"rate\", placedOn, \"region\", region)", "returnType": "NUMBER"}},
        ]),
        true,
    )
    .await
}

async fn rate_of(h: &Harness, placed: &str, region: &str) -> Value {
    let order = h.create("orders", json!({"region": region, "placedOn": placed})).await;
    order["attributes"].clone()
}

/// R1, R4, R5: the field of the row valid on the date; a closed `DATE` range; no row is null for
/// `LOOKUP` and `LOOKUP_NOT_FOUND` for `LOOKUPREQUIRED`.
#[sqlx::test(migrations = false)]
async fn a_formula_field_reads_the_row_valid_on_the_date(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    setup(&h).await;
    assert_eq!(rate_of(&h, "2026-03-01", "EU").await["rate"], json!(0.1));
    assert_eq!(
        rate_of(&h, "2026-06-30", "EU").await["rate"],
        json!(0.1),
        "closed at its end"
    );
    assert_eq!(rate_of(&h, "2026-07-01", "EU").await["rate"], json!(0.2));
    assert_eq!(rate_of(&h, "2030-01-01", "EU").await["rate"], json!(0.2), "an open end");
    assert_eq!(rate_of(&h, "2026-03-01", "US").await["rate"], json!(0.3));
    let none = rate_of(&h, "2025-12-31", "EU").await;
    assert_eq!(none["rate"], Value::Null, "no row is null");
    assert_eq!(none["needed"], Value::Null);
    let no_key = rate_of(&h, "2026-03-01", "ZZ").await;
    assert_eq!(no_key["rate"], Value::Null);
    h.stop().await;
}

/// R4, R5: a null as-of or a null key matches nothing, and says `LOOKUP_NOT_FOUND` where required.
#[sqlx::test(migrations = false)]
async fn a_null_date_or_key_matches_nothing(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    setup(&h).await;
    let order = h.create("orders", json!({"region": "EU"})).await;
    assert_eq!(order["attributes"]["rate"], Value::Null);
    let (status, body) = h.call(Method::GET, "orders", None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let errors = &body["data"][0]["meta"]["formulaErrors"];
    assert_eq!(errors["needed"]["code"], "LOOKUP_NOT_FOUND", "{body}");
    h.stop().await;
}

/// R9: a request that asks for more distinct tuples than the cap is partly answered and says so.
#[sqlx::test(migrations = false)]
async fn past_the_per_request_cap_the_rest_say_lookup_limit(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::with(pool, connect, &[("formulas.lookup.max-per-request", "2")]).await;
    setup(&h).await;
    for day in ["2026-02-01", "2026-03-01", "2026-04-01"] {
        h.create("orders", json!({"region": "EU", "placedOn": day})).await;
    }
    let (status, body) = h.call(Method::GET, "orders?sort=placedOn", None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let rows = body["data"].as_array().unwrap();
    // `rate` and `needed` read the same tuple: two rows hold the budget, the third is past it.
    assert_eq!(rows[0]["attributes"]["rate"], json!(0.1), "{body}");
    assert_eq!(rows[1]["attributes"]["rate"], json!(0.1), "{body}");
    assert_eq!(rows[2]["attributes"]["rate"], Value::Null, "{body}");
    assert_eq!(
        rows[2]["meta"]["formulaErrors"]["rate"]["code"], "LOOKUP_LIMIT",
        "{body}"
    );
    h.stop().await;
}

/// R8, R11 (b), R4: a validation rule judges a write by a lookup, as the engine.
#[sqlx::test(migrations = false)]
async fn a_validation_rule_may_look_up(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let orders = setup(&h).await;
    let actor = h.actor();
    let request = Request::testing(&actor, None, None);
    let rules = h.pipeline.registry().get(VALIDATION_RULES).unwrap();
    let body = json!({
        "collectionId": orders.to_string(),
        "name": "rate_known",
        "errorConditionFormula": "LOOKUP(\"rates\", \"rate\", placedOn, \"region\", region) = NULL",
        "errorMessage": "No rate for that day",
    });
    let mut tx =
        h.db.begin_tenant(&h.scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    let written = h
        .pipeline
        .create(&mut Tx::Tenant(&mut tx), &request, rules, record(body))
        .await
        .unwrap();
    h.commit(tx, written.pending, true).await;
    h.create("orders", json!({"region": "EU", "placedOn": "2026-03-01"}))
        .await;
    let (status, body) = h
        .call(
            Method::POST,
            "orders",
            Some(document(json!({"region": "EU", "placedOn": "2025-01-01"}))),
        )
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(code(&body), "VALIDATION_RULE_FAILED");
    h.stop().await;
}

/// R2: a node-scoped collection is no lookup table, and the save says why.
#[sqlx::test(migrations = false)]
async fn a_node_collection_is_refused_at_save(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    h.define_with(
        "tiers",
        json!([
            {"name": "code", "type": "STRING"},
            {"name": "rate", "type": "DOUBLE"},
        ]),
        json!({"uniqueConstraints": [{"fields": ["code"]}]}),
    )
    .await
    .unwrap();
    let error = h
        .define_with(
            "sales",
            json!([
                {"name": "code", "type": "STRING"},
                {"name": "rate", "type": "FORMULA",
                 "formula": {"expression": "LOOKUP(\"tiers\", \"rate\", NULL, \"code\", code)", "returnType": "NUMBER"}},
            ]),
            json!({}),
        )
        .await
        .unwrap_err();
    assert!(format!("{error:?}").contains("LOOKUP_TABLE_SCOPE"), "{error:?}");
    h.stop().await;
}

/// R6: the answer does not depend on order, and two rows for one tuple is a defect, not a guess.
#[sqlx::test(migrations = false)]
async fn two_rows_is_ambiguous_defect(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    setup(&h).await;
    let mut admin = h.tdb.admin().await;
    sqlx::raw_sql(
        "DO $$ DECLARE r record; BEGIN \
         FOR r IN SELECT n.nspname AS s, t.relname AS t, c.conname AS c FROM pg_constraint c \
           JOIN pg_class t ON t.oid = c.conrelid JOIN pg_namespace n ON n.oid = t.relnamespace \
           WHERE t.relname = 'rates' AND c.contype = 'x' \
         LOOP EXECUTE format('ALTER TABLE %I.%I DROP CONSTRAINT %I', r.s, r.t, r.c); END LOOP; END $$",
    )
    .execute(&mut admin)
    .await
    .unwrap();
    drop(admin);
    h.create(
        "rates",
        json!({"region": "EU", "startsOn": "2026-03-01", "endsOn": "2026-03-31", "rate": 0.9}),
    )
    .await;
    let order = rate_of(&h, "2026-03-15", "EU").await;
    assert_eq!(order["rate"], Value::Null, "overlapping rows answer no value");
    let (_, body) = h.call(Method::GET, "orders", None).await;
    assert_eq!(
        body["data"][0]["meta"]["formulaErrors"]["rate"]["code"], "LOOKUP_AMBIGUOUS",
        "{body}"
    );
    h.stop().await;
}

/// R7: the statement is one point read the constraint's gist index serves.
#[sqlx::test(migrations = false)]
async fn lookup_uses_the_range_index(pool: PgPoolOptions, connect: PgConnectOptions) {
    use core_formula::{AsOf, LookupCall};
    use core_metadata::lookups::{LookupTable, statement};
    use sea_query_sqlx::SqlxBinder as _;
    let h = Harness::new(pool, connect).await;
    setup(&h).await;
    let mut tx =
        h.db.begin_tenant(&h.scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    let resolved = h
        .engine
        .resolve(&mut tx, "rates", Fresh::Registry)
        .await
        .unwrap()
        .collection;
    let table = LookupTable::of(&resolved);
    let call = LookupCall {
        table: "rates".to_owned(),
        field: "rate".to_owned(),
        as_of: AsOf::Date("2026-03-01".to_owned()),
        keys: vec![("region".to_owned(), json!("EU"))],
    };
    let from = tx.user_table("rates").unwrap().table_ref();
    let select = statement(&table, from, tx.tenant().as_uuid(), &call).unwrap();
    sqlx::query("SET LOCAL enable_seqscan = off")
        .execute(tx.conn())
        .await
        .unwrap();
    let (text, values) = select.build_sqlx(sea_query::PostgresQueryBuilder);
    let plan: Vec<(String,)> = sqlx::QueryBuilder::<sqlx::Postgres>::with_arguments(format!("EXPLAIN {text}"), values)
        .build_query_as()
        .fetch_all(tx.conn())
        .await
        .unwrap();
    let plan = plan.into_iter().map(|(line,)| line).collect::<Vec<_>>().join("\n");
    assert!(plan.contains("Index"), "the constraint's index serves it:\n{plan}");
    assert!(!plan.contains("Seq Scan"), "a lookup never scans:\n{plan}");
    tx.rollback().await.unwrap();
    h.stop().await;
}

/// R12: a field a formula names as a result or a key cannot be deleted; one nothing names can.
#[sqlx::test(migrations = false)]
async fn a_field_a_formula_names_is_in_use(pool: PgPoolOptions, connect: PgConnectOptions) {
    use core_query::Fresh;
    let h = Harness::new(pool, connect).await;
    setup(&h).await;
    h.define("notes", None, json!([{"name": "body", "type": "STRING"}]), true)
        .await;
    let delete = async |collection: &str, field: &str| {
        let mut tx =
            h.db.begin_tenant(&h.scope, kn_db::NodeBinding::root("test"))
                .await
                .unwrap();
        let id = h
            .engine
            .resolve(&mut tx, collection, Fresh::Database { lock: false })
            .await
            .unwrap()
            .collection
            .field(field)
            .unwrap()
            .id
            .unwrap();
        tx.rollback().await.unwrap();
        let actor = h.actor();
        let request = Request::testing(&actor, None, None);
        let fields = h.pipeline.registry().get(FIELDS).unwrap();
        let mut tx =
            h.db.begin_tenant(&h.scope, kn_db::NodeBinding::root("test"))
                .await
                .unwrap();
        let result = h
            .pipeline
            .delete(&mut Tx::Tenant(&mut tx), &request, fields, id, true)
            .await;
        tx.rollback().await.unwrap();
        result.map(|_| ())
    };
    for field in ["rate", "region"] {
        let refused = delete("rates", field).await.unwrap_err();
        assert_eq!(
            (refused.status(), refused.code()),
            (409, "IN_USE"),
            "rates.{field}: {refused:?}"
        );
    }
    delete("rates", "startsOn").await.unwrap_err();
    delete("notes", "body").await.unwrap();
    h.stop().await;
}

/// R12: a rename of a result or key field a formula names, and a change of range
/// keys that leaves the dated lookup without its key set, answer `409 IN_USE`; unnamed items
/// are not the guard's.
#[sqlx::test(migrations = false)]
async fn a_rename_or_a_range_key_change_a_lookup_depends_on_is_in_use(pool: PgPoolOptions, connect: PgConnectOptions) {
    use core_query::Fresh;
    let h = Harness::new(pool, connect).await;
    setup(&h).await;
    h.define("notes", None, json!([{"name": "body", "type": "STRING"}]), true)
        .await;
    let ids = async |collection: &str, field: Option<&str>| {
        let mut tx =
            h.db.begin_tenant(&h.scope, kn_db::NodeBinding::root("test"))
                .await
                .unwrap();
        let resolved = h
            .engine
            .resolve(&mut tx, collection, Fresh::Database { lock: false })
            .await
            .unwrap();
        tx.rollback().await.unwrap();
        match field {
            Some(field) => resolved.collection.field(field).unwrap().id.unwrap(),
            None => resolved.collection.id.unwrap(),
        }
    };
    let update = async |kind: &str, id: Uuid, body: Value| {
        let actor = h.actor();
        let request = Request::testing(&actor, None, None);
        let collection = h.pipeline.registry().get(kind).unwrap();
        let mut tx =
            h.db.begin_tenant(&h.scope, kn_db::NodeBinding::root("test"))
                .await
                .unwrap();
        let result = h
            .pipeline
            .update(&mut Tx::Tenant(&mut tx), &request, collection, id, record(body))
            .await;
        tx.rollback().await.unwrap();
        result.map(|_| ())
    };
    for field in ["rate", "region"] {
        let refused = update(FIELDS, ids("rates", Some(field)).await, json!({"name": "renamed"}))
            .await
            .unwrap_err();
        assert_eq!((refused.status(), refused.code()), (409, "IN_USE"), "rates.{field}");
    }
    let table = ids("rates", None).await;
    let refused = update(COLLECTIONS, table, json!({"name": "renamedRates"}))
        .await
        .unwrap_err();
    // A collection's name is immutable (spec p1/07), so a table is never renamed from under a
    // lookup; the guard covers the field names and the range keys.
    assert_eq!(refused.status(), 400, "the table: {refused:?}");
    let refused = update(
        COLLECTIONS,
        table,
        json!({"rangeKeys": [{"key": ["region", "rate"], "from": "startsOn", "to": "endsOn"}]}),
    )
    .await
    .unwrap_err();
    assert_eq!((refused.status(), refused.code()), (409, "IN_USE"), "the key set");
    // A name nothing names is refused by the immutability rule, not by the lookup guard.
    let free = update(FIELDS, ids("notes", Some("body")).await, json!({"name": "text"}))
        .await
        .unwrap_err();
    assert_eq!(free.status(), 400, "{free:?}");
    h.stop().await;
}

/// A call of a flow tool as the engine makes it, in a transaction that is rolled back.
async fn run_tool(
    h: &Harness,
    tool: Arc<dyn core_flow_runs::StepTool>,
    parameters: Value,
) -> Result<Value, core_flow_runs::FlowError> {
    let call = core_flow_runs::ToolCall {
        tenant: &h.scope,
        run_id: Uuid::now_v7(),
        step_id: Uuid::now_v7(),
        call_id: Uuid::now_v7(),
        flow_id: None,
        record: None,
        deadline: tokio::time::Instant::now() + std::time::Duration::from_secs(10),
        root_run_id: Uuid::now_v7(),
        actor: None,
        actor_via: None,
        parameters: &parameters,
        written: None,
        context: None,
    };
    let prepared = tool.prepare(call).await?;
    let mut tx =
        h.db.begin_tenant(&h.scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    let answer = prepared.call(&mut tx).await;
    tx.rollback().await.unwrap();
    answer.map(|a| a.output)
}

/// R28: the flow tool reads the same row as `LOOKUP`; no row is `found: false`; a collection that
/// is no lookup table, or keys that match no constraint, are refusals the flow can catch.
#[sqlx::test(migrations = false)]
async fn the_lookup_flow_tool_reads_what_the_formula_reads(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    setup(&h).await;
    let tool = crate::lookup_tools::tool(h.pipeline.host_source().unwrap());
    let found = run_tool(
        &h,
        tool.clone(),
        json!({"table": "rates", "field": "rate", "asOf": "2026-07-01", "keys": {"region": "EU"}}),
    )
    .await
    .unwrap();
    assert_eq!(
        (found["found"].clone(), found["value"].clone()),
        (json!(true), json!(0.2)),
        "{found}"
    );
    assert!(found["record"].is_string(), "{found}");
    let none = run_tool(
        &h,
        tool.clone(),
        json!({"table": "rates", "field": "rate", "asOf": "2025-01-01", "keys": {"region": "EU"}}),
    )
    .await
    .unwrap();
    assert_eq!(none["found"], json!(false), "{none}");
    let scope = run_tool(
        &h,
        tool.clone(),
        json!({"table": "orders", "field": "rate", "keys": {"region": "EU"}}),
    )
    .await
    .unwrap_err();
    assert_eq!(scope.name, "LOOKUP_TABLE_SCOPE");
    let mismatch = run_tool(
        &h,
        tool.clone(),
        json!({"table": "rates", "field": "rate", "asOf": "2026-07-01", "keys": {"rate": 1}}),
    )
    .await
    .unwrap_err();
    assert_eq!(mismatch.name, "LOOKUP_KEY_MISMATCH");
    let bad = run_tool(
        &h,
        tool,
        json!({"table": "rates", "field": "rate", "keys": {}, "extra": 1}),
    )
    .await
    .unwrap_err();
    assert_eq!(bad.name, core_flow_runs::errors::PARAMETERS_INVALID);
    h.stop().await;
}
