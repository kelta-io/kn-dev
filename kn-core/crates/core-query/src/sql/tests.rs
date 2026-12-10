#![allow(clippy::unwrap_used)]

use proptest::prelude::*;

use uuid::Uuid;

use super::{Source, build, by_id, count, served_columns};
use crate::grammar::{self, ListQuery};
use crate::pagination::{Page, PageLimits};
use crate::testing::{gadgets, params};

const TENANT: Uuid = Uuid::from_u128(0x0192_f1a2_b3c4_7d5e_8f70_8192_a3b4_c5d6);

fn source() -> Source {
    Source::for_test("gadget", TENANT)
}

fn list(pairs: &[(&str, &str)]) -> ListQuery {
    grammar::parse(&params(pairs), &gadgets(), 200).unwrap()
}

fn where_clause(query: &ListQuery) -> String {
    let (sql, _) = build(&count(&source(), query));
    sql.split_once(" WHERE ").map(|(_, w)| w.to_owned()).unwrap_or_default()
}

/// R14: the SQL of each operator on each storage type it applies to.
#[test]
fn operator_sql() {
    let cases: &[(&str, &str)] = &[
        ("filter[name][eq]", "a"),
        ("filter[name][neq]", "a"),
        ("filter[name][gt]", "a"),
        ("filter[notes][lte]", "a"),
        ("filter[name][contains]", "a"),
        ("filter[name][starts]", "a"),
        ("filter[name][ends]", "a"),
        ("filter[name][icontains]", "a"),
        ("filter[name][istarts]", "a"),
        ("filter[name][iends]", "a"),
        ("filter[name][ieq]", "a"),
        ("filter[name][in]", "a,b"),
        ("filter[name][isnull]", "true"),
        ("filter[name][isnull]", "false"),
        ("filter[size][gte]", "1"),
        ("filter[big][lt]", "1"),
        ("filter[ratio][gt]", "1.5"),
        ("filter[active][eq]", "true"),
        ("filter[born][lt]", "2026-01-01"),
        ("filter[seen][gte]", "2026-01-01T00:00:00Z"),
        ("filter[data][eq]", "{}"),
        ("filter[data][contains]", "a"),
        ("filter[id][eq]", "0192f1a2-b3c4-7d5e-8f70-8192a3b4c5d6"),
        ("filter[owner][in]", "0192f1a2-b3c4-7d5e-8f70-8192a3b4c5d6"),
        ("filter[owner][eq]", "nobody"),
        ("filter[colour][eq]", "RED"),
    ];
    let mut lines = Vec::new();
    for (key, raw) in cases {
        let query = list(&[(key, raw)]);
        let (_, values) = build(&count(&source(), &query));
        lines.push(format!(
            "{key}={raw}\n  {}\n  {:?}",
            where_clause(&query),
            &values.0.0[1..]
        ));
    }
    insta::assert_snapshot!(lines.join("\n"));
}

/// C10, C11: wildcards are escaped and bound; the case-insensitive operators lower both sides
/// in PostgreSQL.
#[test]
fn case_folding_in_database() {
    let query = list(&[("filter[name][icontains]", "50%_\\X")]);
    let (sql, values) = build(&count(&source(), &query));
    assert!(sql.contains(r#"LOWER("t"."name") LIKE LOWER($2)"#), "{sql}");
    assert_eq!(values.0.0[1], sea_query::Value::String(Some("%50\\%\\_\\\\X%".into())));
    let query = list(&[("filter[name][ieq]", "MiXed")]);
    let (sql, values) = build(&count(&source(), &query));
    assert!(sql.contains(r#"LOWER("t"."name") = LOWER($2)"#), "{sql}");
    assert_eq!(values.0.0[1], sea_query::Value::String(Some("MiXed".into())));
}

/// C19: a read selects `id` and the served columns, never `*` and never a server-only column.
#[test]
fn selects_only_served_columns() {
    let collection = gadgets();
    let query = list(&[]);
    let page = Page::parse(
        None,
        None,
        &PageLimits {
            default_size: 20,
            max_size: 200,
        },
    );
    for select in [
        super::page(&source(), &collection, &query, &page),
        by_id(&source(), &collection, Uuid::nil()),
    ] {
        let (sql, values) = build(&select);
        assert!(!sql.contains('*'), "{sql}");
        assert!(!sql.contains("token"), "{sql}");
        let keys: Vec<&sea_query::Value> = values.0.0.iter().collect();
        assert!(!keys.contains(&&sea_query::Value::String(Some("token".into()))));
        for column in served_columns(&collection) {
            assert!(sql.contains(&format!(r#""t"."{column}""#)), "{column} in {sql}");
        }
    }
    assert!(!served_columns(&collection).contains(&"token"));
    assert_eq!(served_columns(&collection)[0], "id");
}

/// R11, C9: the default order and the `id` tiebreak.
#[test]
fn order_and_page() {
    let collection = gadgets();
    let limits = PageLimits {
        default_size: 20,
        max_size: 200,
    };
    let page = Page::parse(Some("3"), Some("10"), &limits);
    let (sql, _) = build(&super::page(&source(), &collection, &list(&[]), &page));
    assert!(
        sql.contains(r#"ORDER BY "t"."created_at" ASC, "t"."id" ASC LIMIT $"#),
        "{sql}"
    );
    let (sql, _) = build(&super::page(
        &source(),
        &collection,
        &list(&[("sort", "-size,name")]),
        &page,
    ));
    assert!(
        sql.contains(r#"ORDER BY "t"."size" DESC, "t"."name" ASC, "t"."id" ASC"#),
        "{sql}"
    );
    let (sql, _) = build(&super::page(&source(), &collection, &list(&[("sort", "-id")]), &page));
    assert!(sql.contains(r#"ORDER BY "t"."id" DESC LIMIT"#), "{sql}");
}

/// Kn-dev spec ops/db-query-load B3: the tie key `id` takes the last explicit key's direction,
/// so a descending order is one direction throughout and reads an index backwards.
#[test]
fn tie_key_follows_the_last_direction() {
    let collection = gadgets();
    let limits = PageLimits {
        default_size: 20,
        max_size: 200,
    };
    let page = Page::parse(None, Some("10"), &limits);
    let order_of = |sort: &str| {
        let (sql, _) = build(&super::page(&source(), &collection, &list(&[("sort", sort)]), &page));
        sql.split_once("ORDER BY ")
            .unwrap()
            .1
            .split_once(" LIMIT")
            .unwrap()
            .0
            .to_owned()
    };
    assert_eq!(order_of("-createdAt"), r#""t"."created_at" DESC, "t"."id" DESC"#);
    assert_eq!(order_of("createdAt"), r#""t"."created_at" ASC, "t"."id" ASC"#);
    assert_eq!(
        order_of("name,-size"),
        r#""t"."name" ASC, "t"."size" DESC, "t"."id" DESC"#
    );
    assert_eq!(
        order_of("-size,name"),
        r#""t"."size" DESC, "t"."name" ASC, "t"."id" ASC"#
    );
    // Without `sort`, R11 is unchanged.
    let (sql, _) = build(&super::page(&source(), &collection, &list(&[]), &page));
    assert!(sql.contains(r#"ORDER BY "t"."created_at" ASC, "t"."id" ASC"#), "{sql}");
}

proptest! {
    /// C19a (finding 18): no request value reaches the SQL text; each is a bound parameter.
    #[test]
    fn request_text_never_in_sql_string(raw in "[%_\\\\'\";a-zA-Z0-9 ]{0,12}", op in 0usize..8) {
        let marker = format!("\u{2603}{raw}\u{2603}");
        let key = ["filter[name][eq]", "filter[name][contains]", "filter[notes][istarts]",
            "filter[name][in]", "filter[data][iends]", "filter[name][ieq]", "filter[notes][neq]",
            "filter[name][gte]"][op];
        let query = grammar::parse(&params(&[(key, &marker)]), &gadgets(), 200).unwrap();
        let limits = PageLimits { default_size: 20, max_size: 200 };
        let page = Page::parse(None, None, &limits);
        for select in [count(&source(), &query), super::page(&source(), &gadgets(), &query, &page)] {
            let (sql, _) = build(&select);
            prop_assert!(!sql.contains('\u{2603}'), "{sql}");
        }
    }
}
