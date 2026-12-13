//! Kn-dev spec ops/db-query-load B1, B3, C1–C4 on a migrated database: a default-order page
//! reads `co_<t>` with no sort, and cursor pages read a whole collection once.

use core_query::Page;
use core_query::sql::{self, Source};
use sqlx::{Postgres, QueryBuilder};

use super::*;

/// `items` (`title`), with `n` rows inserted by hand, one second apart, then analyzed.
async fn items(h: &Harness, n: u32) -> Uuid {
    let id = h
        .define(
            "items",
            Some("title"),
            json!([{"name": "title", "type": "STRING"}]),
            true,
        )
        .await;
    let schema = h.scope.data_schema().as_str().to_owned();
    h.tdb
        .run_as_platform(&format!(
            "INSERT INTO \"{schema}\".items (id, tenant_id, org_node_id, created_at, updated_at, title) \
             SELECT gen_random_uuid(), '{t}', '{t}', timestamptz '2026-01-01' + make_interval(secs => g), now(), 'item ' || g \
             FROM generate_series(1, {n}) g; ANALYZE \"{schema}\".items",
            t = h.scope.id()
        ))
        .await;
    id
}

/// `EXPLAIN (FORMAT JSON)` of `select` in a tenant transaction.
async fn plan<V>(h: &Harness, built: impl FnOnce(&Source, &Collection) -> (String, V)) -> Value
where
    V: sqlx::IntoArguments<Postgres>,
{
    let mut tx =
        h.db.begin_tenant(&h.scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    let resolved = h.engine.resolve(&mut tx, "items", Fresh::Registry).await.unwrap();
    let source = Source::of(&tx, &resolved.collection).unwrap();
    let (text, values) = built(&source, &resolved.collection);
    let plan: Value = QueryBuilder::<Postgres>::with_arguments(format!("EXPLAIN (FORMAT JSON) {text}"), values)
        .build_query_scalar()
        .fetch_one(tx.conn())
        .await
        .unwrap();
    tx.rollback().await.unwrap();
    plan
}

/// Every node of a plan, depth first.
fn nodes(plan: &Value) -> Vec<&Value> {
    fn walk<'a>(node: &'a Value, out: &mut Vec<&'a Value>) {
        out.push(node);
        for child in node["Plans"].as_array().into_iter().flatten() {
            walk(child, out);
        }
    }
    let mut out = Vec::new();
    walk(&plan[0]["Plan"], &mut out);
    out
}

/// B1, K2: a default-order page on 20 000 rows reads `co_<t>` and sorts nothing.
#[sqlx::test(migrations = false)]
async fn default_order_reads_the_index(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    items(&h, 20_000).await;
    let page = Page {
        number: 3,
        size: 20,
        requested: None,
    };
    let first = plan(&h, |source, collection| {
        sql::build(&sql::page(source, collection, &core_query::ListQuery::default(), &page))
    })
    .await;
    let found = nodes(&first);
    assert!(found.iter().any(|n| n["Index Name"] == "co_items"), "{first:#}");
    assert!(!found.iter().any(|n| n["Node Type"] == "Sort"), "{first:#}");
    // B3: `-createdAt` reads the same index backwards, also without a sort.
    let query = core_query::grammar::parse(
        &[("sort".to_owned(), "-createdAt".to_owned())],
        &{
            let mut tx =
                h.db.begin_tenant(&h.scope, kn_db::NodeBinding::root("test"))
                    .await
                    .unwrap();
            let c = h
                .engine
                .resolve(&mut tx, "items", Fresh::Registry)
                .await
                .unwrap()
                .collection;
            tx.rollback().await.unwrap();
            c
        },
        200,
    )
    .unwrap();
    let backwards = plan(&h, |source, collection| {
        sql::build(&sql::page(source, collection, &query, &page))
    })
    .await;
    let found = nodes(&backwards);
    assert!(found.iter().any(|n| n["Index Name"] == "co_items"), "{backwards:#}");
    assert!(!found.iter().any(|n| n["Node Type"] == "Sort"), "{backwards:#}");
}

/// The `rest` of a `links` URL, for [`Harness::call`].
fn rest_of(link: &Value) -> String {
    let link = link.as_str().unwrap();
    link.strip_prefix(&format!("/{SLUG}/api/")).unwrap().to_owned()
}

/// C1–C4: cursor pages read every row once, in order, and the last has no `next`; no count.
#[sqlx::test(migrations = false)]
async fn cursor_pages_read_every_row_once(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    items(&h, 45).await;
    for sort in ["", "&sort=-createdAt", "&sort=id", "&sort=createdAt,-id"] {
        let mut rest = format!("items?page[after]=&page[size]=10{sort}");
        let mut seen = Vec::new();
        let mut pages = 0;
        loop {
            let (status, body) = h.call(Method::GET, &rest, None).await;
            assert_eq!(status, StatusCode::OK, "{body:#}");
            assert!(body["meta"]["page"].get("total").is_none(), "{body:#}");
            assert!(body["links"].get("last").is_none() && body["links"].get("prev").is_none());
            pages += 1;
            seen.extend(
                body["data"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|r| r["id"].as_str().unwrap().to_owned()),
            );
            match body["links"].get("next") {
                Some(next) => rest = rest_of(next),
                None => break,
            }
        }
        assert_eq!(pages, 5, "{sort}");
        assert_eq!(seen.len(), 45, "{sort}");
        let distinct: BTreeSet<&String> = seen.iter().collect();
        assert_eq!(distinct.len(), 45, "no repeat ({sort})");
        // The offset list in the same order is the same sequence.
        let (_, all) = h.call(Method::GET, &format!("items?page[size]=45{sort}"), None).await;
        let expected: Vec<String> = all["data"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| r["id"].as_str().unwrap().to_owned())
            .collect();
        assert_eq!(seen, expected, "{sort}");
    }
}

/// C1, C3: the refusals, each `400 INVALID_QUERY` at `page[after]`.
#[sqlx::test(migrations = false)]
async fn cursor_refusals(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    items(&h, 3).await;
    let (_, first) = h.call(Method::GET, "items?page[after]=&page[size]=1", None).await;
    let next = rest_of(&first["links"]["next"]);
    let cursor = next
        .split(['?', '&'])
        .find_map(|p| {
            p.strip_prefix("page%5Bafter%5D=")
                .or_else(|| p.strip_prefix("page[after]="))
        })
        .unwrap_or_else(|| panic!("no cursor in {next}"))
        .to_owned();
    for rest in [
        "items?page[after]=&sort=title".to_owned(),
        "items?page[after]=&page[number]=2".to_owned(),
        "items?page[after]=not-a-cursor".to_owned(),
        format!("items?page[after]={cursor}&sort=-createdAt"),
    ] {
        let (status, body) = h.call(Method::GET, &rest, None).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{rest}: {body:#}");
        assert_eq!(body["errors"][0]["code"], "INVALID_QUERY", "{rest}");
        assert_eq!(body["errors"][0]["source"]["parameter"], "page[after]", "{rest}");
    }
    // The same cursor with its own sort is a page.
    let (status, _) = h.call(Method::GET, &next, None).await;
    assert_eq!(status, StatusCode::OK);
}
