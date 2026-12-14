//! Kn-dev spec p9/12 R25, R27: a frozen subtree takes no record write, for the root too; the
//! pipeline names the member, the trigger is the guarantee. Records outside the subtree are
//! untouched.

use core_org_tree::lifecycle::{self, Requester, status};

use super::tree::Tree;
use super::*;

const FROZEN: &str = lifecycle::ORG_NODE_OFFBOARDING;
const AT_NODE: &str = "/data/relationships/orgNode";

impl Harness {
    /// Suspends `node` and starts its offboarding as the admin at the root: the offboarding's id.
    async fn freeze(&self, node: Uuid) -> Uuid {
        self.system_update(core_org_tree::NODES, node, json!({"status": "SUSPENDED"}), false)
            .await;
        let mut admin = self.tdb.admin().await;
        let assignment: Uuid = sqlx::query_scalar(
            "SELECT id FROM org_assignment WHERE tenant_id = $1 AND user_id = $2 AND org_node_id = $1",
        )
        .bind(self.scope.id().as_uuid())
        .bind(self.admin)
        .fetch_one(&mut admin)
        .await
        .unwrap();
        drop(admin);
        let mut tx = self
            .db
            .begin_tenant(&self.scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
        let requester = Requester {
            user: self.admin,
            assignment,
        };
        let started = lifecycle::start(&mut tx, node, requester, std::time::Duration::from_secs(5))
            .await
            .unwrap();
        tx.commit().await.unwrap();
        started.id
    }

    /// Sets offboarding `id`'s status as the platform, as a later step would.
    async fn offboarding_to(&self, id: Uuid, to: &str) {
        let mut admin = self.tdb.admin().await;
        sqlx::query("UPDATE org_node_offboarding SET status = $3 WHERE tenant_id = $1 AND id = $2")
            .bind(self.scope.id().as_uuid())
            .bind(id)
            .bind(to)
            .execute(&mut admin)
            .await
            .unwrap();
    }
}

/// `gadgets` and the `parts` that look them up, and the tree.
async fn collections(h: &Harness) -> Tree {
    h.define("gadgets", Some("name"), gadget_fields(), true).await;
    h.define(
        "parts",
        None,
        json!([
            {"name": "name", "type": "STRING"},
            {"name": "gadget", "type": "LOOKUP", "reference": {"collection": "gadgets"}},
        ]),
        true,
    )
    .await;
    h.tree().await
}

/// The refusal's code, pointer and `meta.offboarding`.
fn refusal(body: &Value) -> (String, String, String) {
    let error = &body["errors"][0];
    (
        error["code"].as_str().unwrap_or_default().to_owned(),
        error["source"]["pointer"].as_str().unwrap_or_default().to_owned(),
        error["meta"]["offboarding"].as_str().unwrap_or_default().to_owned(),
    )
}

/// R25: a create, a move into, an update and a delete at a frozen node, and a reference to a
/// record there, are `409 ORG_NODE_OFFBOARDING` at their member; clearing such a reference and
/// every write outside the subtree pass.
#[sqlx::test(migrations = false)]
async fn frozen_subtree_refuses_record_writes(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let t = collections(&h).await;
    let inside = h.at("gadgets", t.a1, json!({"name": "in"})).await;
    let outside = h.at("gadgets", t.b, json!({"name": "out"})).await;
    let linked_in = h
        .at_linked(
            "parts",
            t.root,
            json!({"name": "p"}),
            &[("gadget", "gadgets", Some(inside.as_str()))],
        )
        .await;
    let offboarding = h.freeze(t.a).await.to_string();
    let a1 = t.a1.to_string();

    let create = linked(json!({"name": "new"}), &[("orgNode", "org-nodes", Some(a1.as_str()))]);
    let (status, body) = h.call(Method::POST, "gadgets", Some(create)).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(
        refusal(&body),
        (FROZEN.to_owned(), AT_NODE.to_owned(), offboarding.clone())
    );

    let move_in = linked(json!({}), &[("orgNode", "org-nodes", Some(a1.as_str()))]);
    let (status, body) = h
        .call(Method::PATCH, &format!("gadgets/{outside}"), Some(move_in))
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(
        refusal(&body),
        (FROZEN.to_owned(), AT_NODE.to_owned(), offboarding.clone())
    );

    let (status, body) = h
        .call(
            Method::PATCH,
            &format!("gadgets/{inside}"),
            Some(document(json!({"size": 2}))),
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(refusal(&body).0, FROZEN);

    let (status, body) = h.call(Method::DELETE, &format!("gadgets/{inside}"), None).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(refusal(&body).0, FROZEN);

    // The root reads A1, so only the freeze refuses the reference (p9/03 R28).
    let root = t.root.to_string();
    let reference = linked(
        json!({"name": "q"}),
        &[
            ("orgNode", "org-nodes", Some(root.as_str())),
            ("gadget", "gadgets", Some(inside.as_str())),
        ],
    );
    let (status, body) = h.call(Method::POST, "parts", Some(reference)).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(
        refusal(&body),
        (
            FROZEN.to_owned(),
            "/data/relationships/gadget".to_owned(),
            offboarding.clone()
        )
    );

    // Clearing a reference into the subtree passes (R39 needs it); so does every write outside.
    let cleared = linked(json!({}), &[("gadget", "gadgets", None)]);
    let (status, body) = h
        .call(Method::PATCH, &format!("parts/{linked_in}"), Some(cleared))
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, body) = h
        .call(
            Method::PATCH,
            &format!("gadgets/{outside}"),
            Some(document(json!({"size": 3}))),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    h.at("gadgets", t.b, json!({"name": "beside"})).await;
    h.stop().await;
}

/// R25, R27: a delete outside the subtree whose `SET NULL` would change a record in it is refused
/// by the trigger, inside the delete's statement.
#[sqlx::test(migrations = false)]
async fn an_outside_delete_that_sets_null_inside_is_refused(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let t = h.tree().await;
    // A tenant collection's record is read by every node, so a record at A1 may reference it.
    h.define_with(
        "hubs",
        json!([{"name": "name", "type": "STRING"}]),
        json!({"treeScope": "tenant"}),
    )
    .await
    .unwrap();
    h.define(
        "spokes",
        None,
        json!([
            {"name": "name", "type": "STRING"},
            {"name": "hub", "type": "LOOKUP", "reference": {"collection": "hubs"}},
        ]),
        true,
    )
    .await;
    let hub = h.create("hubs", json!({"name": "shared"})).await["id"]
        .as_str()
        .unwrap()
        .to_owned();
    h.at_linked(
        "spokes",
        t.a1,
        json!({"name": "s"}),
        &[("hub", "hubs", Some(hub.as_str()))],
    )
    .await;
    let offboarding = h.freeze(t.a).await.to_string();
    let (status, body) = h.call(Method::DELETE, &format!("hubs/{hub}"), None).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    let (code, _, named) = refusal(&body);
    assert_eq!(code, FROZEN);
    assert_eq!(named, offboarding);
    h.stop().await;
}

/// R27, R43: a record at a frozen node is deleted only while its offboarding is `PURGING`; a
/// cancelled offboarding unfreezes it.
#[sqlx::test(migrations = false)]
async fn record_delete_passes_only_while_purging(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let t = collections(&h).await;
    let first = h.at("gadgets", t.a1, json!({"name": "first"})).await;
    let second = h.at("gadgets", t.a1, json!({"name": "second"})).await;
    let offboarding = h.freeze(t.a).await;
    let (status, body) = h.call(Method::DELETE, &format!("gadgets/{first}"), None).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    h.offboarding_to(offboarding, status::PURGING).await;
    let (status, body) = h.call(Method::DELETE, &format!("gadgets/{first}"), None).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let (status, body) = h
        .call(
            Method::PATCH,
            &format!("gadgets/{second}"),
            Some(document(json!({"size": 1}))),
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    h.stop().await;
}

/// R25: a rollup into the subtree is refused: a child sits at its master's node (p9/03 R29), so a
/// child of a frozen master, created, changed or deleted from the root, is `409
/// ORG_NODE_OFFBOARDING`, and the master's rollup keeps its value. A master beside the subtree
/// still takes its children.
#[sqlx::test(migrations = false)]
async fn a_rollup_into_the_subtree_is_refused(pool: PgPoolOptions, connect: PgConnectOptions) {
    use super::rollups::{line, orders, total};

    let h = Harness::new(pool, connect).await;
    orders(&h).await;
    let t = h.tree().await;
    let inside = h.at("orders", t.a1, json!({"state": "open"})).await;
    let beside = h.at("orders", t.b, json!({"state": "open"})).await;
    let first = line(&h, &inside, 5).await;
    line(&h, &inside, 7).await;
    let offboarding = h.freeze(t.a).await.to_string();

    let child = linked(json!({"amount": 30}), &[("owner", "orders", Some(inside.as_str()))]);
    let (status, body) = h.call(Method::POST, "lines", Some(child)).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    let (code, _, named) = refusal(&body);
    assert_eq!((code.as_str(), named.as_str()), (FROZEN, offboarding.as_str()));
    let (status, body) = h
        .call(
            Method::PATCH,
            &format!("lines/{first}"),
            Some(document(json!({"amount": 50}))),
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(refusal(&body).0, FROZEN);
    let (status, body) = h.call(Method::DELETE, &format!("lines/{first}"), None).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(refusal(&body).0, FROZEN);
    assert_eq!(total(&h, &inside).await, 12.0);

    line(&h, &beside, 4).await;
    assert_eq!(total(&h, &beside).await, 4.0);
    h.stop().await;
}
