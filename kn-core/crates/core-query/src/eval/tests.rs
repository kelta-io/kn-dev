#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::collections::BTreeSet;

use core_catalogs::{StorageConfig, StorageType};
use kn_db::testing::TestDatabase;
use serde_json::{Value, json};
use sqlx::postgres::{PgConnectOptions, PgPoolOptions};
use sqlx::{Postgres, QueryBuilder};
use uuid::Uuid;

use super::*;
use crate::grammar::{ListQuery, typed};
use crate::sql::{self, Source};

fn field(name: &str, storage: StorageType) -> QueryField {
    let config = match storage {
        StorageType::Integer => StorageConfig {
            bits: Some(64),
            ..StorageConfig::default()
        },
        StorageType::Decimal => StorageConfig {
            precision: Some(12),
            scale: Some(4),
            ..StorageConfig::default()
        },
        _ => StorageConfig::default(),
    };
    QueryField {
        name: name.to_owned(),
        column: name.to_owned(),
        storage,
        config,
        type_name: storage.as_str().to_owned(),
        codec: None,
        money: None,
        defined: None,
    }
}

/// The corpus's fields: one per storage type a Phase 1 field type has, `id` included.
fn fields() -> Vec<QueryField> {
    vec![
        field("id", StorageType::Uuid),
        field("s", StorageType::String),
        field("t", StorageType::Text),
        field("n", StorageType::Integer),
        field("f", StorageType::Float),
        field("d", StorageType::Decimal),
        field("b", StorageType::Boolean),
        field("day", StorageType::Date),
        field("at", StorageType::Datetime),
        field("j", StorageType::Json),
        field("r", StorageType::Reference),
    ]
}

const TABLE: &str = "CREATE TABLE corpus (tenant_id uuid NOT NULL, id uuid PRIMARY KEY, s text, t text, \
     n bigint, f double precision, d numeric(12,4), b boolean, day date, at timestamptz, j jsonb, r uuid)";

const R1: &str = "0195a1b2-0000-7000-8000-000000000001";
const R2: &str = "0195a1b2-0000-7000-8000-000000000002";

/// The fixtures, keyed by column: nulls, case, non-ASCII letters, `LIKE`'s special characters,
/// boundaries.
fn rows() -> Vec<Value> {
    vec![
        json!({"s": "Alpha", "t": "a%b_c\\d", "n": 1, "f": 1.5, "d": "2.5", "b": true, "day": "2026-01-01", "at": "2026-01-01T10:00:00Z", "j": {"k": "v"}, "r": R1}),
        json!({"s": "alpha", "t": "Ünïcode Straße", "n": -3, "f": -0.25, "d": "-2.5000", "b": false, "day": "2025-12-31", "at": "2026-01-01T10:00:00.123456Z", "j": [1, 2], "r": R2}),
        json!({"s": "BETA", "t": "beta", "n": 0, "f": 0.0, "d": "0", "b": true, "day": "2026-06-30", "at": "2025-06-30T23:59:59Z", "j": "text", "r": R1}),
        json!({"s": "", "t": "", "n": 9_007_199_254_740_993_i64, "f": 1e300, "d": "99999999.9999", "b": null, "day": "0001-01-01", "at": "1970-01-01T00:00:00Z", "j": 3, "r": null}),
        json!({"s": null, "t": null, "n": null, "f": null, "d": null, "b": null, "day": null, "at": null, "j": null, "r": null}),
        json!({"s": "zeta é", "t": "ÉCOLE école", "n": 42, "f": 42.0, "d": "42.0001", "b": false, "day": "2026-01-02", "at": "2026-01-02T00:00:00+02:00", "j": {"a": [true, null]}, "r": R2}),
        json!({"s": "Gamma%", "t": "under_score", "n": 7, "f": 0.1, "d": "0.1", "b": true, "day": "2026-01-01", "at": "2026-01-01T10:00:00.000001Z", "j": false, "r": R1}),
    ]
}

/// The values each field is probed with (as a request sends them).
fn probes(field: &QueryField) -> Vec<&'static str> {
    match field.storage {
        StorageType::String | StorageType::Text => vec![
            "alpha", "Alpha", "ALPHA", "al", "pha", "a%b", "_", "\\", "%", "beta", "Straße", "STRASSE", "ünï", "ÜNÏ",
            "école", "É", "", "zeta é", "Gamma%", "b",
        ],
        StorageType::Integer => vec!["1", "-3", "0", "42", "9007199254740993", "7", "100"],
        StorageType::Float => vec!["1.5", "-0.25", "0", "0.1", "42", "1e300", "2"],
        StorageType::Decimal => vec![
            "2.5",
            "-2.5",
            "0",
            "0.1",
            "42.0001",
            "42",
            "99999999.9999",
            "1e1",
            "0.00001",
        ],
        StorageType::Boolean => vec!["true", "false"],
        StorageType::Date => vec!["2026-01-01", "2025-12-31", "0001-01-01", "2026-06-30", "2027-01-01"],
        StorageType::Datetime => vec![
            "2026-01-01T10:00:00Z",
            "2026-01-01T10:00:00.123456Z",
            "2026-01-01T08:00:00+00:00",
            "2025-12-31T22:00:00Z",
            "1970-01-01",
            "2026-01-01T10:00:00.000001Z",
        ],
        StorageType::Json => vec!["{\"k\": \"v\"}", "[1, 2]", "\"text\"", "3", "k", "false"],
        StorageType::Uuid | StorageType::Reference => vec![R1, R2, "0195a1b2-0000-7000-8000-000000000009"],
        StorageType::Vector | StorageType::Bytes | StorageType::Money => vec![],
    }
}

fn typed_value(field: &QueryField, raw: &str) -> Typed {
    typed(field, raw).unwrap_or_else(|| panic!("{} takes {raw}", field.name))
}

/// Every condition the matrix allows on `field`, with its probes.
fn conditions(field: &QueryField) -> Vec<Condition> {
    let mut out = vec![
        Condition::IsNull {
            field: field.clone(),
            null: true,
        },
        Condition::IsNull {
            field: field.clone(),
            null: false,
        },
    ];
    let probes = probes(field);
    for op in Operator::ALL {
        if !op.applies_to(field.storage) || matches!(op, Operator::IsNull) {
            continue;
        }
        if op == Operator::In {
            for pair in probes.windows(2) {
                out.push(Condition::In {
                    field: field.clone(),
                    values: pair.iter().map(|raw| typed_value(field, raw)).collect(),
                });
            }
            continue;
        }
        for raw in &probes {
            out.push(Condition::Compare {
                field: field.clone(),
                op,
                value: typed_value(field, raw),
            });
        }
    }
    out
}

/// A served image of a row read back from the database: each value in its served form, keyed
/// by field name (what the store and the events carry).
fn image(row: &Value) -> Image {
    let mut image = Image::new();
    for f in fields() {
        let raw = row.get(&f.column).cloned().unwrap_or(Value::Null);
        let value = if raw.is_null() {
            raw
        } else {
            f.storage.normalize(&f.config, &raw)
        };
        image.insert(f.name.clone(), value);
    }
    image
}

/// S1: every operator of the list grammar's filter matrix, on every storage type, over the
/// fixtures, gives the same rows in SQL and in memory; a `JSON` condition on a non-null value
/// is undecidable in memory (the caller re-reads).
#[sqlx::test(migrations = false)]
async fn sql_and_memory_agree(pool: PgPoolOptions, connect: PgConnectOptions) {
    let tdb = TestDatabase::provision(pool, connect).await;
    let mut conn = tdb.admin().await;
    sqlx::query(TABLE).execute(&mut conn).await.unwrap();
    let tenant = Uuid::now_v7();
    for row in rows() {
        let mut row = row;
        row["tenant_id"] = json!(tenant);
        row["id"] = json!(Uuid::now_v7());
        sqlx::query("INSERT INTO corpus SELECT * FROM jsonb_populate_record(NULL::corpus, $1::text::jsonb)")
            .bind(row.to_string())
            .execute(&mut conn)
            .await
            .unwrap();
    }
    let stored: Vec<String> = sqlx::query_scalar("SELECT to_jsonb(c)::text FROM corpus c ORDER BY id")
        .fetch_all(&mut conn)
        .await
        .unwrap();
    let images: Vec<Image> = stored
        .iter()
        .map(|text| image(&serde_json::from_str(text).unwrap()))
        .collect();
    let source = Source::for_test("corpus", tenant);
    let mut checked = 0;
    for field in fields() {
        for condition in conditions(&field) {
            let query = ListQuery {
                filters: vec![condition.clone()],
                ..ListQuery::default()
            };
            let (text, values) = sql::build(&sql::ids(&source, &query));
            let in_sql: BTreeSet<Uuid> = QueryBuilder::<Postgres>::with_arguments(text, values)
                .build_query_scalar::<Uuid>()
                .fetch_all(&mut conn)
                .await
                .unwrap_or_else(|e| panic!("{condition:?}: {e}"))
                .into_iter()
                .collect();
            for image in &images {
                let id = Uuid::try_parse(image["id"].as_str().unwrap()).unwrap();
                let memory = super::condition(&condition, image);
                let expected = in_sql.contains(&id);
                match memory {
                    Some(m) => assert_eq!(m, expected, "{condition:?} on {image:?}"),
                    None => assert!(
                        field.storage == StorageType::Json && !image[&field.name].is_null(),
                        "{condition:?} is undecidable on {image:?}"
                    ),
                }
                checked += 1;
            }
        }
    }
    assert!(checked > 2000, "the corpus ran {checked} checks");
}

fn gadget_image() -> Image {
    json!({"id": R1, "s": "x", "n": 3}).as_object().unwrap().clone()
}

/// A field absent from the image is undecidable; a false condition decides the AND anyway.
#[test]
fn absent_field_is_undecidable_unless_another_condition_is_false() {
    let image = gadget_image();
    let absent = Condition::Compare {
        field: field("hidden", StorageType::String),
        op: Operator::Eq,
        value: Typed::Text("x".into()),
    };
    let false_one = Condition::Compare {
        field: field("n", StorageType::Integer),
        op: Operator::Gt,
        value: Typed::Integer(5),
    };
    let true_one = Condition::Compare {
        field: field("s", StorageType::String),
        op: Operator::Eq,
        value: Typed::Text("x".into()),
    };
    assert_eq!(matches(std::slice::from_ref(&absent), &image), None);
    assert_eq!(matches(&[absent.clone(), true_one.clone()], &image), None);
    assert_eq!(matches(&[absent, false_one], &image), Some(false));
    assert_eq!(matches(&[true_one], &image), Some(true));
    assert_eq!(matches(&[], &image), Some(true));
    assert_eq!(matches(&[Condition::Nothing], &image), Some(false));
}

/// Decimals compare exactly, whatever their written form.
#[test]
fn decimals_compare_exactly() {
    let d = |s| Decimal::parse(s).unwrap();
    assert_eq!(d("2.50"), d("2.5"));
    assert_eq!(d("-0"), d("0.000"));
    assert_eq!(d("1e3"), d("1000"));
    assert_eq!(d("1E-2"), d("0.01"));
    assert!(d("0.30000000000000001") > d("0.3"));
    assert!(d("-2.5") < d("-2.4999"));
    assert!(d("12") < d("12.5"));
    assert!(d("100") > d("99.9999"));
    assert!(Decimal::parse("1.2.3").is_none());
    assert!(Decimal::parse("").is_none());
    assert!(Decimal::parse(".").is_none());
}

#[test]
fn array_null_empty_operands_and_ordered_equality() {
    let mut field = crate::grammar::query_field(&crate::testing::gadgets(), "name").unwrap();
    field.config.many = true;
    let test = |op, operands: &[&str], stored| {
        let condition = Condition::Array {
            field: field.clone(),
            op,
            values: operands.iter().map(|s| (*s).to_owned()).collect(),
        };
        let image = serde_json::from_value(json!({"name":stored})).unwrap();
        super::condition(&condition, &image)
    };
    assert_eq!(test(Operator::ContainsAll, &[], json!([])), Some(true));
    assert_eq!(test(Operator::ContainsAny, &[], json!(["x"])), Some(false));
    assert_eq!(test(Operator::ContainsAll, &[], Value::Null), Some(false));
    assert_eq!(test(Operator::Neq, &[], Value::Null), Some(false));
    assert_eq!(test(Operator::Eq, &["a", "b"], json!(["b", "a"])), Some(false));
    assert_eq!(test(Operator::Eq, &["a", "b"], json!(["a", "b"])), Some(true));
    assert_eq!(test(Operator::ContainsAll, &["a", "a"], json!(["a"])), Some(true));
}

/// Kn-dev spec p9/03 R21, C12 (reviewer B3); p9/05 R19: a reach is decided in SQL or by the
/// realtime probe, never from the image. Answered `true` (a reach-scoped statement read the row,
/// `scope::in_scope`'s lock), an image is in reach in either form, whatever node it names.
#[test]
fn reach_is_satisfied_by_a_scoped_image() {
    let image = gadget_image();
    let node = Uuid::now_v7();
    let reaches = [
        crate::grammar::Reach::Nodes(vec![node].into()),
        crate::grammar::Reach::Subtree {
            tenant: Uuid::now_v7(),
            node,
            up: false,
            assignment: None,
        },
        crate::grammar::Reach::Subtree {
            tenant: Uuid::now_v7(),
            node,
            up: true,
            assignment: None,
        },
    ];
    for reach in reaches {
        let scoped = [Condition::Reach(reach.clone())];
        assert_eq!(
            crate::eval::matches_in_reach(&scoped, &image, Some(true)),
            Some(true),
            "{reach:?}"
        );
        assert!(crate::scope::in_scope(&image, &scoped), "{reach:?}");
    }
}

/// Kn-dev spec p9/05 R19 (reviewer bot B1): a reach with no answer is undecidable, never
/// satisfied: an image holds no closure, so without the probe's answer the check re-reads or
/// delivers nothing. A false answer admits nothing, whatever the other conditions say.
#[test]
fn reach_without_an_answer_is_undecidable() {
    let image = gadget_image();
    let reach = Condition::Reach(crate::grammar::Reach::Nodes(vec![Uuid::now_v7()].into()));
    assert_eq!(condition(&reach, &image), None);
    assert_eq!(matches(std::slice::from_ref(&reach), &image), None);
    assert_eq!(
        crate::eval::matches_in_reach(std::slice::from_ref(&reach), &image, None),
        None
    );
    assert_eq!(
        crate::eval::matches_in_reach(std::slice::from_ref(&reach), &image, Some(false)),
        Some(false)
    );
    assert_eq!(
        crate::eval::matches_in_reach(std::slice::from_ref(&reach), &image, Some(true)),
        Some(true)
    );
    // In reach and the rest, three-valued.
    use crate::eval::in_reach_and;
    assert_eq!(in_reach_and(None, Some(true)), None);
    assert_eq!(in_reach_and(None, Some(false)), Some(false));
    assert_eq!(in_reach_and(Some(false), None), Some(false));
    assert_eq!(in_reach_and(Some(true), None), None);
    assert_eq!(in_reach_and(Some(true), Some(true)), Some(true));
    assert_eq!(in_reach_and(Some(false), Some(true)), Some(false));
}
