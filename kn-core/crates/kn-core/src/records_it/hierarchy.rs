//! The tree operators, the depth cap and the cycle check over the record routes (kn-dev spec p2/42
//! R11–R16, C4). The black-box tests are `acceptance/api/tests/hierarchy.spec.ts`; these run the
//! same rules against the real hooks and migrations, with the test gate's read scope.

use core_metadata::WriteError;

use super::*;

/// `nodes` (`name`, `size`) and its hierarchical self lookup `parent`; `peers`, a plain self
/// lookup.
async fn nodes(h: &Harness) -> Uuid {
    let id = h
        .define(
            "nodes",
            Some("name"),
            json!([{"name": "name", "type": "STRING"}, {"name": "size", "type": "INTEGER"}]),
            true,
        )
        .await;
    for (name, hierarchical) in [("parent", true), ("peer", false)] {
        add_field(
            h,
            json!({"collectionId": id.to_string(), "name": name, "fieldType": "LOOKUP",
                   "referenceTarget": "nodes", "hierarchical": hierarchical}),
        )
        .await
        .unwrap();
    }
    id
}

pub(super) async fn add_field(h: &Harness, body: Value) -> Result<(), WriteError> {
    let actor = h.actor();
    let request = Request::testing(&actor, None, None);
    let fields = h.pipeline.registry().get("fields").unwrap();
    let mut tx =
        h.db.begin_tenant(&h.scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    let written = h
        .pipeline
        .create(&mut Tx::Tenant(&mut tx), &request, fields, record(body))
        .await?;
    h.commit(tx, written.pending, true).await;
    Ok(())
}

/// A node named `name` of `size` under `parent`.
async fn node(h: &Harness, name: &str, size: i64, parent: Option<&str>) -> String {
    super::id(
        &h.create_document(
            "nodes",
            linked(json!({"name": name, "size": size}), &[("parent", "nodes", parent)]),
        )
        .await,
    )
}

/// A chain of `n` nodes `n0` (the root) … `n{n-1}`.
async fn chain(h: &Harness, n: usize) -> Vec<String> {
    let mut ids: Vec<String> = Vec::new();
    for i in 0..n {
        let parent = ids.last().cloned();
        ids.push(node(h, &format!("n{i}"), 10, parent.as_deref()).await);
    }
    ids
}

fn names(body: &Value) -> Vec<String> {
    body["data"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["attributes"]["name"].as_str().unwrap().to_owned())
        .collect()
}

async fn list(h: &Harness, query: &str) -> Value {
    let (status, body) = h.call(Method::GET, &format!("nodes?{query}"), None).await;
    assert_eq!(status, StatusCode::OK, "{query}: {body}");
    body
}

/// R11: `ancestorsOf` answers the path root first, without the start; R13: `descendantOf` scopes a
/// list to a branch; a filter beside it narrows the branch.
#[sqlx::test(migrations = false)]
async fn ancestors_and_descendants(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    nodes(&h).await;
    let ids = chain(&h, 4).await;
    let side = node(&h, "side", 1, Some(&ids[1])).await;
    let path = list(&h, &format!("filter[parent][ancestorsOf]={}", ids[3])).await;
    assert_eq!(names(&path), ["n0", "n1", "n2"]);
    assert!(path["meta"].get("truncated").is_none(), "{path}");
    let mut below = names(&list(&h, &format!("filter[parent][descendantOf]={}", ids[1])).await);
    below.sort();
    assert_eq!(below, ["n2", "n3", "side"]);
    let small = list(
        &h,
        &format!("filter[parent][descendantOf]={}&filter[size][lt]=5", ids[0]),
    )
    .await;
    assert_eq!(names(&small), ["side"]);
    assert_eq!(small["meta"]["page"]["total"], json!(1));
    // Kn-dev spec p10/09 R23: a start that is no wire id of the collection is a 400, not an empty answer.
    let (status, refused) = h
        .call(Method::GET, "nodes?filter[parent][descendantOf]=not-an-id", None)
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{refused}");
    assert_eq!(refused["errors"][0]["meta"]["reason"], "malformed", "{refused}");
    let _ = side;
    h.stop().await;
}

/// R12: on any other field the operators answer `400 INVALID_QUERY` in the matrix's words.
#[sqlx::test(migrations = false)]
async fn refused_off_a_hierarchical_self_lookup(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    nodes(&h).await;
    let root = node(&h, "root", 1, None).await;
    for (field, type_name) in [("peer", "LOOKUP"), ("name", "STRING"), ("size", "INTEGER")] {
        for op in ["ancestorsOf", "descendantOf"] {
            let (status, body) = h
                .call(Method::GET, &format!("nodes?filter[{field}][{op}]={root}"), None)
                .await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
            assert_eq!(code(&body), "INVALID_QUERY");
            assert_eq!(
                detail(&body),
                format!("operator '{op}' does not apply to field '{field}' of type {type_name}")
            );
        }
    }
    // C4: `hierarchical` only on a LOOKUP of the field's own collection.
    let gadgets = h
        .define("gadgets", None, json!([{"name": "label", "type": "STRING"}]), true)
        .await;
    let error = add_field(
        &h,
        json!({"collectionId": gadgets.to_string(), "name": "up", "fieldType": "LOOKUP",
               "referenceTarget": "nodes", "hierarchical": true}),
    )
    .await
    .unwrap_err();
    assert!(
        matches!(&error, WriteError::Validation(errors) if errors.iter().any(|e| e.pointer() == "/data/attributes/hierarchical")),
        "{error:?}"
    );
    h.stop().await;
}

/// R11 (scope): every step meets the read scope; an unreadable step ends the path, an unreadable
/// start answers nothing.
#[sqlx::test(migrations = false)]
async fn scope_applies_to_every_step(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    nodes(&h).await;
    let root = node(&h, "root", 10, None).await;
    let hidden = node(&h, "hidden", 1, Some(&root)).await;
    let mid = node(&h, "mid", 10, Some(&hidden)).await;
    let leaf = node(&h, "leaf", 10, Some(&mid)).await;
    h.narrow("nodes", 5);
    assert_eq!(
        names(&list(&h, &format!("filter[parent][ancestorsOf]={leaf}")).await),
        ["mid"]
    );
    assert_eq!(
        names(&list(&h, &format!("filter[parent][descendantOf]={root}")).await),
        Vec::<String>::new()
    );
    assert_eq!(
        names(&list(&h, &format!("filter[parent][ancestorsOf]={hidden}")).await),
        Vec::<String>::new()
    );
    h.stop().await;
}

/// R14: the walk stops at `query.hierarchy.max-depth`; deeper rows are left out and the answer
/// says `meta.truncated: true`.
#[sqlx::test(migrations = false)]
async fn depth_cap_sets_truncated(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::with(pool, connect, &[("query.hierarchy.max-depth", "3")]).await;
    nodes(&h).await;
    let ids = chain(&h, 6).await;
    let below = list(&h, &format!("filter[parent][descendantOf]={}", ids[0])).await;
    assert_eq!(names(&below).len(), 3);
    assert_eq!(below["meta"]["truncated"], json!(true));
    let up = list(&h, &format!("filter[parent][ancestorsOf]={}", ids[5])).await;
    assert_eq!(names(&up), ["n2", "n3", "n4"]);
    assert_eq!(up["meta"]["truncated"], json!(true));
    let short = list(&h, &format!("filter[parent][descendantOf]={}", ids[3])).await;
    assert_eq!(names(&short).len(), 2);
    assert!(short["meta"].get("truncated").is_none(), "{short}");
    h.stop().await;
}

/// R15, C4: a write that makes a cycle answers `422 HIERARCHY_CYCLE` at the lookup; a move within
/// the tree is fine.
#[sqlx::test(migrations = false)]
async fn cycle_write_is_422(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    nodes(&h).await;
    let ids = chain(&h, 3).await;
    let other = node(&h, "other", 1, None).await;
    let set_parent = |id: &str, parent: &str| {
        let mut body = linked(json!({}), &[("parent", "nodes", Some(parent))]);
        body["data"]["id"] = json!(id);
        body
    };
    for (id, parent) in [(&ids[0], &ids[2]), (&ids[0], &ids[0]), (&ids[1], &ids[2])] {
        let (status, body) = h
            .call(Method::PATCH, &format!("nodes/{id}"), Some(set_parent(id, parent)))
            .await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
        assert_eq!(code(&body), "HIERARCHY_CYCLE");
        assert_eq!(
            body["errors"][0]["source"]["pointer"],
            json!("/data/relationships/parent"),
            "{body}"
        );
    }
    // The plain self lookup is no tree: no check.
    let mut peer = linked(json!({}), &[("peer", "nodes", Some(&ids[0]))]);
    peer["data"]["id"] = json!(ids[0]);
    let (status, body) = h.call(Method::PATCH, &format!("nodes/{}", ids[0]), Some(peer)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, body) = h
        .call(
            Method::PATCH,
            &format!("nodes/{}", ids[2]),
            Some(set_parent(&ids[2], &other)),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        names(&list(&h, &format!("filter[parent][ancestorsOf]={}", ids[2])).await),
        ["other"]
    );
    h.stop().await;
}

/// R16, C7: child counts are the aggregate grouped by the lookup, under the read scope.
#[sqlx::test(migrations = false)]
async fn child_counts_respect_read_scope(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    nodes(&h).await;
    let a = node(&h, "a", 10, None).await;
    let b = node(&h, "b", 10, None).await;
    for (name, size) in [("a1", 10), ("a2", 1), ("a3", 10)] {
        node(&h, name, size, Some(&a)).await;
    }
    node(&h, "b1", 1, Some(&b)).await;
    h.narrow("nodes", 5);
    let (status, body) = h
        .call(
            Method::GET,
            &format!("nodes/_aggregate?groupBy=parent&filter[parent][in]={a},{b}"),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let groups = body["data"]["attributes"]["groups"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    let keys: Vec<&str> = groups.iter().filter_map(|g| g["key"]["parent"].as_str()).collect();
    assert_eq!(
        keys,
        [a.as_str()],
        "a parent with no readable child has no group: {body}"
    );
    let counts: Vec<i64> = groups.iter().filter_map(|g| g["count"].as_i64()).collect();
    assert_eq!(counts, [2], "{body}");
    h.stop().await;
}

/// C1: `ui-hierarchies` refuses a level outside the schema or out of order.
#[sqlx::test(migrations = false)]
async fn ui_hierarchies_are_checked(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let collection = nodes(&h).await;
    let tree = |levels: Value| json!({"data": {"type": "ui-hierarchies", "attributes": {"name": "work", "displayName": "Work", "levels": levels}}});
    let (status, body) = h
        .call(
            Method::POST,
            "ui-hierarchies",
            Some(tree(
                json!([{"key": "node", "collection": "nodes", "label": "name", "joins": []}]),
            )),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    let (status, body) = h
        .call(
            Method::POST,
            "ui-hierarchies",
            Some(tree(json!([
                {"key": "node", "collection": "nodes", "label": "name", "recursive": "parent"},
                {"key": "leaf", "collection": "nodes", "label": "name", "parent": {"level": "nope", "field": "parent"}}
            ]))),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(code(&body), "level", "{body}");
    let (status, body) = h
        .call(
            Method::POST,
            "ui-hierarchies",
            Some(tree(
                json!([{"key": "node", "collection": "nodes", "label": "name", "recursive": "parent"}]),
            )),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    // A level's collection is a restricting reference: the tree holds it.
    let (status, body) = h
        .call(
            Method::DELETE,
            &format!("collections/{collection}?confirmDestructive=true"),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    h.stop().await;
}
