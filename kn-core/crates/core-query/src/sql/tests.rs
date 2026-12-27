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
        ("filter[owner][in]", "usr_02y92jMBzpuyVNAm2mKVwk"),
        ("filter[owner][eq]", "usr_02y92jMBzpuyVNAm2mKVwk"),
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

/// Kn-dev spec p8/36 R41: a picklist key orders by the option's place, then by value, each option
/// bound as a parameter; any other field orders by its column alone.
#[test]
fn picklist_sorts_by_position() {
    let collection = crate::testing::tickets();
    let limits = PageLimits {
        default_size: 20,
        max_size: 200,
    };
    let page = Page::parse(None, Some("10"), &limits);
    for (sort, direction) in [("state", "ASC"), ("-state", "DESC")] {
        let query = crate::grammar::parse(&params(&[("sort", sort)]), &collection, 200).unwrap();
        assert_eq!(query.sort[0].options, ["open", "in_review", "closed"]);
        let (sql, values) = build(&super::page(&source(), &collection, &query, &page));
        let order = sql.split_once("ORDER BY ").unwrap().1;
        assert!(order.starts_with("array_position(CAST($"), "{sql}");
        assert!(
            order.contains(&format!(
                r#" AS text[]), CAST("t"."state" AS text)) {direction}, "t"."state" {direction}, "t"."id" {direction}"#
            )),
            "{sql}"
        );
        assert!(
            !sql.contains("in_review"),
            "an option is bound, never in the text: {sql}"
        );
        assert!(format!("{values:?}").contains("in_review"));
    }
    let query = crate::grammar::parse(&params(&[("sort", "name")]), &collection, 200).unwrap();
    assert!(query.sort[0].options.is_empty());
}

/// Kn-dev spec p9/03 R20, C12: a reach of at most K nodes renders `org_node_id = ANY($n)` with the
/// ids bound as one array; a larger reach renders the closure subquery of kn-db's policy text,
/// with the tenant and the node bound; `down-and-up` adds the ancestors. Each is `AND`ed with the
/// query's own filters.
#[test]
fn reach_renders_array_and_subquery() {
    use crate::grammar::{Condition, Reach};
    use crate::scope::ReadScope;
    let (a, b, node) = (Uuid::from_u128(0xa), Uuid::from_u128(0xb), Uuid::from_u128(0xc));
    let rendered = |reach: Reach| {
        let mut select = count(&source(), &list(&[("filter[name][eq]", "x")]));
        super::narrow(&mut select, &ReadScope::testing_rows(vec![Condition::Reach(reach)]));
        build(&select)
    };

    let (sql, values) = rendered(Reach::Nodes(vec![a, b].into()));
    assert!(
        sql.contains(r#""t"."name" = $2 AND "t"."org_node_id" = ANY($3)"#),
        "{sql}"
    );
    assert!(!sql.contains("org_node_closure"), "{sql}");
    assert_eq!(values.0.0.len(), 3, "{values:?}");
    assert_eq!(values.0.0[0], sea_query::Value::Uuid(Some(TENANT)));
    assert!(
        matches!(&values.0.0[2], sea_query::Value::Array(_, Some(ids)) if ids.len() == 2),
        "the ids are one bound array: {values:?}"
    );
    assert!(!sql.contains(&a.to_string()) && !sql.contains(&b.to_string()), "{sql}");

    let (sql, values) = rendered(Reach::Subtree {
        tenant: TENANT,
        node,
        up: false,
        assignment: None,
    });
    // kn-db's E2 (`policy::reach_expression`), built with sea-query so every value is bound.
    let arm = |pick: &str, at: &str, tenant: &str, node: &str| {
        format!(
            r#""t"."org_node_id" IN (SELECT "c"."{pick}" FROM "public"."org_node_closure" AS "c" WHERE "c"."tenant_id" = {tenant} AND "c"."{at}" = {node})"#
        )
    };
    let down = arm("descendant_id", "ancestor_id", "$3", "$4");
    assert!(sql.ends_with(&format!(r#""t"."name" = $2 AND {down}"#)), "{sql}");
    assert_eq!(
        &values.0.0[2..],
        [sea_query::Value::Uuid(Some(TENANT)), sea_query::Value::Uuid(Some(node))],
        "{values:?}"
    );
    assert!(!sql.contains(&node.to_string()), "{sql}");

    let (sql, values) = rendered(Reach::Subtree {
        tenant: TENANT,
        node,
        up: true,
        assignment: None,
    });
    let down = arm("descendant_id", "ancestor_id", "$3", "$4");
    let ancestors = arm("ancestor_id", "descendant_id", "$5", "$6");
    assert!(
        sql.ends_with(&format!(r#""t"."name" = $2 AND ({down} OR {ancestors})"#)),
        "{sql}"
    );
    // Each arm binds the tenant and the node again: every placeholder has its value.
    assert_eq!(
        &values.0.0[2..],
        [
            sea_query::Value::Uuid(Some(TENANT)),
            sea_query::Value::Uuid(Some(node)),
            sea_query::Value::Uuid(Some(TENANT)),
            sea_query::Value::Uuid(Some(node)),
        ],
        "{values:?}"
    );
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
