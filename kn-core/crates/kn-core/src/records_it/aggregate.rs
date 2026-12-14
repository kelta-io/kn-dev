//! Kn-dev spec p9/05 R9: `_aggregate` at an org node counts only the binding's reach, in a
//! hierarchy walk and in time buckets too.

use super::hierarchy::add_field;
use super::*;

/// `parts` (`name`, `happenedAt`) with the hierarchical self lookup `parent`.
async fn parts(h: &Harness) {
    let id = h
        .define(
            "parts",
            Some("name"),
            json!([{"name": "name", "type": "STRING"}, {"name": "happenedAt", "type": "DATETIME"}]),
            true,
        )
        .await;
    add_field(
        h,
        json!({"collectionId": id.to_string(), "name": "parent", "fieldType": "LOOKUP",
               "referenceTarget": "parts", "hierarchical": true}),
    )
    .await
    .unwrap();
}

/// The `count` of an aggregate with no `groupBy` at the bound node.
async fn count(h: &Harness, query: &str) -> i64 {
    let (status, body) = h.call(Method::GET, &format!("parts/_aggregate?{query}"), None).await;
    assert_eq!(status, StatusCode::OK, "{query}: {body}");
    body["data"]["attributes"]["groups"][0]["count"].as_i64().unwrap()
}

/// R9 (p2/42): each step of a walk is bound to the scope, reach included, so a walk stops where
/// the reach ends. `x` at A1 heads the branch; `y` at A and `w` at A under it, `r` at the root
/// under `y` (p9/03 R28: a reference points into the referencing record's reach).
#[sqlx::test(migrations = false)]
async fn hierarchy_walk_stays_in_reach(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    parts(&h).await;
    let t = h.tree().await;
    let x = h.at("parts", t.a1, json!({"name": "x"})).await;
    let y = h
        .at_linked("parts", t.a, json!({"name": "y"}), &[("parent", "parts", Some(&x))])
        .await;
    h.at_linked("parts", t.a, json!({"name": "w"}), &[("parent", "parts", Some(&y))])
        .await;
    h.at_linked("parts", t.root, json!({"name": "r"}), &[("parent", "parts", Some(&y))])
        .await;
    h.at("parts", t.b, json!({"name": "b"})).await;
    let below = format!("filter[parent][descendantOf]={x}");
    assert_eq!(count(&h, &below).await, 3, "the root walks the whole branch");
    assert_eq!(count(&h, "").await, 5);
    h.bind(Some(t.a));
    assert_eq!(count(&h, &below).await, 2, "A walks y and w; r is the root's");
    assert_eq!(count(&h, "").await, 3);
    h.bind(Some(t.a1));
    assert_eq!(count(&h, &below).await, 0, "A1 reads x only: its child y is A's");
    assert_eq!(count(&h, "").await, 1);
    h.bind(Some(t.b));
    assert_eq!(count(&h, &below).await, 0);
    h.stop().await;
}

/// R9 (p2/43): a time-bucketed answer counts only reach, and fills its empty buckets the same way
/// at every node.
#[sqlx::test(migrations = false)]
async fn time_buckets_count_only_reach(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    parts(&h).await;
    let t = h.tree().await;
    for (name, node, at) in [
        ("r", t.root, "2026-03-01T10:00:00Z"),
        ("a", t.a, "2026-03-01T11:00:00Z"),
        ("b", t.b, "2026-03-02T10:00:00Z"),
        ("a1", t.a1, "2026-03-03T10:00:00Z"),
    ] {
        h.at("parts", node, json!({"name": name, "happenedAt": at})).await;
    }
    let query = "parts/_aggregate?groupBy=happenedAt&timeBucket=day\
                 &filter[happenedAt][gte]=2026-03-01T00:00:00Z&filter[happenedAt][lt]=2026-03-05T00:00:00Z";
    let buckets = async |node: Option<Uuid>| -> (Vec<i64>, Value) {
        h.bind(node);
        let (status, body) = h.call(Method::GET, query, None).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let counts = body["data"]["attributes"]["groups"]
            .as_array()
            .unwrap()
            .iter()
            .map(|g| g["count"].as_i64().unwrap())
            .collect();
        (counts, body["data"]["attributes"]["total"].clone())
    };
    assert_eq!(buckets(None).await, (vec![2, 1, 1, 0], json!(4)));
    assert_eq!(buckets(Some(t.a)).await, (vec![1, 0, 1, 0], json!(2)));
    assert_eq!(buckets(Some(t.a1)).await, (vec![0, 0, 1, 0], json!(1)));
    assert_eq!(buckets(Some(t.b)).await, (vec![0, 1, 0, 0], json!(1)));
    h.stop().await;
}
