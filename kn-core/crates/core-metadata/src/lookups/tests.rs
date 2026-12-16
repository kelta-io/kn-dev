#![allow(clippy::unwrap_used, clippy::expect_used)]

use serde_json::json;

use super::*;

fn field(column: &str, value_type: ValueType, cast: &'static str) -> LookupField {
    LookupField {
        column: column.to_owned(),
        value_type,
        cast,
        readable: true,
    }
}

fn rates() -> LookupTable {
    LookupTable {
        name: "rates".to_owned(),
        table: "rates".to_owned(),
        system: false,
        shared: true,
        fields: BTreeMap::from([
            ("region".to_owned(), field("region", ValueType::Text, "text")),
            ("plan".to_owned(), field("plan", ValueType::Text, "text")),
            ("rate".to_owned(), field("rate", ValueType::Number, "numeric")),
            ("startsOn".to_owned(), field("starts_on", ValueType::Date, "date")),
            ("endsOn".to_owned(), field("ends_on", ValueType::Date, "date")),
            ("code".to_owned(), field("code", ValueType::Text, "text")),
            (
                "secret".to_owned(),
                LookupField {
                    readable: false,
                    ..field("secret", ValueType::Text, "text")
                },
            ),
        ]),
        ranges: vec![LookupRange {
            key: vec!["region".to_owned(), "plan".to_owned()],
            from: "startsOn".to_owned(),
            to: "endsOn".to_owned(),
            kind: RangeKind::Date,
        }],
        uniques: vec![vec!["code".to_owned()]],
    }
}

fn catalog(table: LookupTable) -> LookupTables {
    LookupTables {
        tables: BTreeMap::from([(table.name.clone(), Arc::new(table))]),
    }
}

fn code(result: Result<LookupSignature, Refusal>) -> &'static str {
    result.unwrap_err().code
}

#[test]
fn a_dated_call_needs_a_range_key_on_exactly_its_keys_in_any_order() {
    let tables = catalog(rates());
    let signature = tables.resolve("rates", "rate", &["plan", "region"], true).unwrap();
    assert_eq!(signature.result, ValueType::Number);
    assert_eq!(signature.as_of, Some(ValueType::Date));
    assert_eq!(signature.keys[0].0, "plan");
    assert_eq!(
        code(tables.resolve("rates", "rate", &["region"], true)),
        "LOOKUP_KEY_MISMATCH"
    );
    assert_eq!(
        code(tables.resolve("rates", "rate", &["region", "region"], true)),
        "LOOKUP_KEY_MISMATCH"
    );
    let mismatch = tables.resolve("rates", "rate", &["code"], true).unwrap_err();
    assert!(mismatch.message.contains("[region, plan]"), "{}", mismatch.message);
}

#[test]
fn the_undated_form_needs_a_unique_constraint() {
    let tables = catalog(rates());
    assert_eq!(tables.resolve("rates", "rate", &["code"], false).unwrap().as_of, None);
    assert_eq!(
        code(tables.resolve("rates", "rate", &["region", "plan"], false)),
        "LOOKUP_NO_UNIQUE_KEY"
    );
}

#[test]
fn a_node_collection_an_unknown_table_and_an_unreadable_field_are_refused() {
    let mut node = rates();
    node.shared = false;
    assert_eq!(
        code(catalog(node).resolve("rates", "rate", &["code"], false)),
        "LOOKUP_TABLE_SCOPE"
    );
    let tables = catalog(rates());
    assert_eq!(
        code(tables.resolve("nope", "rate", &["code"], false)),
        "LOOKUP_TABLE_SCOPE"
    );
    assert_eq!(
        code(tables.resolve("rates", "secret", &["code"], false)),
        "LOOKUP_FIELD_TYPE"
    );
    assert_eq!(
        code(tables.resolve("rates", "missing", &["code"], false)),
        "LOOKUP_FIELD_TYPE"
    );
}

fn call(as_of: AsOf, keys: &[(&str, serde_json::Value)]) -> LookupCall {
    LookupCall {
        table: "rates".to_owned(),
        field: "rate".to_owned(),
        as_of,
        keys: keys.iter().map(|(n, v)| ((*n).to_owned(), v.clone())).collect(),
    }
}

fn built(table: &LookupTable, call: &LookupCall) -> Result<(String, sea_query_sqlx::SqlxValues), Unreadable> {
    use sea_query::{Alias, IntoIden as _, PostgresQueryBuilder, SchemaName, TableName, TableRef};
    use sea_query_sqlx::SqlxBinder as _;
    let from = TableRef::Table(
        TableName(
            Some(SchemaName(None, Alias::new("t_1").into_iden())),
            Alias::new("rates").into_iden(),
        ),
        None,
    );
    statement(table, from, uuid::Uuid::nil(), call).map(|select| select.build_sqlx(PostgresQueryBuilder))
}

#[test]
fn a_dated_read_is_one_point_read_on_the_constraint_expression() {
    let (sql, values) = built(
        &rates(),
        &call(
            AsOf::Date("2026-03-01".to_owned()),
            &[("region", json!("EU")), ("plan", json!("pro"))],
        ),
    )
    .unwrap();
    assert_eq!(
        sql,
        "SELECT to_jsonb(\"rate\") AS \"value\", CAST(\"id\" AS text) AS \"id\" FROM \"t_1\".\"rates\" \
         WHERE \"tenant_id\" = $1 AND \"region\" = CAST(CAST($2 AS text) AS text) AND \"plan\" = CAST(CAST($3 AS text) AS text) \
         AND daterange(\"starts_on\", \"ends_on\", '[]') @> CAST(CAST($4 AS text) AS date) LIMIT $5"
    );
    drop(values);
}

#[test]
fn an_undated_read_has_no_range_and_a_datetime_range_is_half_open() {
    let (undated, _) = built(&rates(), &call(AsOf::Undated, &[("code", json!(7))])).unwrap();
    assert!(!undated.contains("range"), "{undated}");
    assert!(
        undated.contains("\"code\" = CAST(CAST($2 AS text) AS text)"),
        "{undated}"
    );
    let mut timed = rates();
    timed.ranges[0].kind = RangeKind::DateTime;
    let (sql, _) = built(
        &timed,
        &call(
            AsOf::Datetime("2026-03-01T00:00:00Z".to_owned()),
            &[("region", json!("EU")), ("plan", json!("pro"))],
        ),
    )
    .unwrap();
    assert!(
        sql.contains("tstzrange(\"starts_on\", \"ends_on\", '[)') @> CAST(CAST($4 AS text) AS timestamptz)"),
        "{sql}"
    );
}

#[test]
fn a_call_a_definition_no_longer_serves_has_no_statement() {
    let gone = LookupCall {
        field: "secret".to_owned(),
        ..call(AsOf::Undated, &[("code", json!("x"))])
    };
    assert_eq!(built(&rates(), &gone).unwrap_err(), Unreadable::Gone);
    let no_key = call(AsOf::Undated, &[("region", json!("EU"))]);
    assert_eq!(built(&rates(), &no_key).unwrap_err(), Unreadable::NoKey);
}

fn host(limit: usize) -> Arc<Batch> {
    Batch::new(limit, Arc::new(DecisionTables::default()))
}

#[test]
fn identical_tuples_are_read_once() {
    let batch = host(500);
    let c = call(AsOf::Undated, &[("code", json!("a"))]);
    assert_eq!(batch.lookup(&c), HostAnswer::Pending);
    assert_eq!(batch.lookup(&c), HostAnswer::Pending);
    let pending = batch.take_pending();
    assert_eq!(pending.len(), 1);
    batch.answer(&pending[0].0, HostAnswer::Found(json!(7)), None);
    assert_eq!(batch.lookup(&c), HostAnswer::Found(json!(7)));
    assert!(batch.take_pending().is_empty());
}

#[test]
fn past_the_per_request_cap_a_lookup_is_lookup_limit() {
    let batch = host(2);
    for key in ["a", "b"] {
        assert_eq!(
            batch.lookup(&call(AsOf::Undated, &[("code", json!(key))])),
            HostAnswer::Pending
        );
    }
    assert_eq!(
        batch.lookup(&call(AsOf::Undated, &[("code", json!("c"))])),
        HostAnswer::Failed("LOOKUP_LIMIT")
    );
    // A tuple already counted still reads.
    assert_eq!(
        batch.lookup(&call(AsOf::Undated, &[("code", json!("a"))])),
        HostAnswer::Pending
    );
    assert_eq!(batch.take_pending().len(), 2);
}
