//! Kn-dev spec p9/06 R56–R58, R61 on the core process as `serve` wires it: an audited request
//! names its actor's node, and a read below the reader's node writes one `records.ancestor-read`
//! (`core_authz::audit::ancestor_read`), failing closed. The spec's names are
//! `crate::audit_it`'s, which call these bodies.

use std::collections::BTreeSet;

use kn_service::assertion::Binding;

use super::*;

const READERS: &str = "ancestor-readers";
const AREA: &str = "area";

/// One returned event: its details and the actor's node and assignment.
#[derive(Debug)]
pub(crate) struct Event {
    pub(crate) details: Value,
    pub(crate) node: Option<Uuid>,
    pub(crate) assignment: Option<Uuid>,
}

/// The tree of `b`: root ⟶ `A` ⟶ (`A1`, `A2`), and `B` beside `A`.
pub(crate) struct Tree {
    pub(crate) root: Uuid,
    pub(crate) a: Uuid,
    pub(crate) a1: Uuid,
    pub(crate) a2: Uuid,
}

impl Harness {
    /// An `area` node `name` under `parent` (the type made on first use).
    async fn area(&self, name: &str, parent: Uuid) -> Uuid {
        let t = &self.b;
        let (status, body) = self
            .get(&api_path(t, &format!("org-node-types?filter[name]={AREA}")), t, t.admin)
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        if body["data"].as_array().is_none_or(Vec::is_empty) {
            let kind = json!({"data": {"type": "org-node-types",
                "attributes": {"name": AREA, "displayName": "Area", "allowedParents": ["root", AREA]}}});
            let (status, body) = self
                .call(
                    Method::POST,
                    &api_path(t, "org-node-types"),
                    t,
                    Some(t.admin),
                    Some(kind),
                )
                .await;
            assert_eq!(status, StatusCode::CREATED, "{body}");
        }
        let node = json!({"data": {"type": "org-nodes",
            "attributes": {"name": name, "nodeType": AREA},
            "relationships": {"parent": {"data": {"type": "org-nodes", "id": parent}}}}});
        let (status, body) = self
            .call(Method::POST, &api_path(t, "org-nodes"), t, Some(t.admin), Some(node))
            .await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        crate::testing::parse_any(body["data"]["id"].as_str().unwrap()).unwrap()
    }

    /// `b`'s tree.
    pub(crate) async fn ancestor_tree(&self) -> Tree {
        let root = self.b.uuid();
        let a = self.area("A", root).await;
        let a1 = self.area("A1", a).await;
        let a2 = self.area("A2", a).await;
        Tree { root, a, a1, a2 }
    }

    /// A user collection `name` of `b` (with `title` and `fields`, and `attributes` on the
    /// definition), readable by [`READERS`].
    pub(crate) async fn readable(&self, name: &str, fields: Value, attributes: Value) {
        let t = &self.b;
        let mut fields = fields;
        fields
            .as_array_mut()
            .unwrap()
            .insert(0, json!({"name": "title", "type": "STRING"}));
        let mut body = definition(name, fields);
        if let (Value::Object(extra), Some(Value::Object(target))) = (attributes, body.pointer_mut("/data/attributes"))
        {
            target.extend(extra);
        }
        let (status, body) = self
            .call(Method::POST, &definitions_path(t, None), t, Some(t.admin), Some(body))
            .await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        let collection = self.collection_id(t, name).await;
        let profile = self.readers_profile().await;
        let object = json!({"profileId": profile, "collectionId": collection,
            "canCreate": false, "canRead": true, "canEdit": false, "canDelete": false});
        let (status, body) = self.post(t, t.admin, "profile-object-permissions", object).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
    }

    /// [`READERS`] (made on first use, with `API_ACCESS`).
    async fn readers_profile(&self) -> Uuid {
        let t = &self.b;
        let (status, body) = self
            .get(&api_path(t, &format!("profiles?filter[name]={READERS}")), t, t.admin)
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        if let Some(found) = body["data"].as_array().and_then(|rows| rows.first()) {
            return crate::testing::parse_any(found["id"].as_str().unwrap()).unwrap();
        }
        let (status, body) = self.post(t, t.admin, "profiles", json!({"name": READERS})).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        let profile = resource_id(&body);
        let grant = json!({"profileId": profile, "permissionName": "API_ACCESS"});
        let (status, body) = self.post(t, t.admin, "profile-system-permissions", grant).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        crate::testing::parse_any(&profile).unwrap()
    }

    /// A reader of `b` with [`READERS`] at the root and at `node`: the binding at `node`.
    pub(crate) async fn reader_at(&self, email: &str, node: Uuid) -> (Uuid, Binding) {
        let t = &self.b;
        let profile = self.readers_profile().await;
        let reader = self.user(t, email, READERS).await;
        let (status, body) = self.assign(t, t.admin, reader, node, profile).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        let assignment = crate::testing::parse_any(&resource_id(&body)).unwrap();
        (reader, Binding { node, assignment })
    }

    /// A record of `collection` at `node`, written by `b`'s admin at the root; its id.
    pub(crate) async fn record_at(
        &self,
        collection: &str,
        node: Uuid,
        attributes: Value,
        relationships: Value,
    ) -> String {
        let t = &self.b;
        let mut relationships = relationships;
        relationships["orgNode"] = json!({"data": {"type": "org-nodes", "id": node}});
        let body = json!({"data": {"type": collection, "attributes": attributes, "relationships": relationships}});
        let (status, body) = self
            .call(Method::POST, &api_path(t, collection), t, Some(t.admin), Some(body))
            .await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        resource_id(&body)
    }

    /// A `GET` of `rest` (below `/b/api/`) as `user` bound by `binding`, headers included.
    pub(crate) async fn read_bound(
        &self,
        binding: Binding,
        user: Uuid,
        rest: &str,
    ) -> (StatusCode, Value, reqwest::header::HeaderMap) {
        let path = api_path(&self.b, rest);
        let path = crate::testing::wire_path(self.registry.prefixes(), &path);
        let assertion =
            self.running
                .signer
                .bound(binding)
                .for_request(crate::AUDIENCE, self.b.uuid(), Some(user), "GET", &path);
        let response = self
            .http
            .get(self.running.url(&path))
            .header(kn_service::assertion::HEADER, assertion)
            .send()
            .await
            .unwrap();
        let headers = response.headers().clone();
        let (status, body) = read(response).await;
        (status, body, headers)
    }

    /// Every `event_type` event of `b` so far, pending or stored (an event is in at least one
    /// of the two from its enqueue on), oldest first.
    pub(crate) async fn events(&self, event_type: &str) -> Vec<Event> {
        let mut admin = self.tdb.admin().await;
        let rows: Vec<(Uuid, Value, Option<Uuid>, Option<Uuid>)> = sqlx::query_as(
            "SELECT id, details, node, assignment FROM ( \
               SELECT id, details, actor_org_node_id AS node, actor_org_assignment_id AS assignment, occurred_at \
                 FROM audit_event WHERE tenant_id = $1 AND event_type = $2 \
               UNION \
               SELECT event_id, p -> 'payload' -> 'details', (p -> 'payload' -> 'actor' ->> 'orgNode')::uuid, \
                      (p -> 'payload' -> 'actor' ->> 'orgAssignment')::uuid, (p ->> 'timestamp')::timestamptz \
                 FROM (SELECT event_id, convert_from(payload, 'UTF8')::jsonb AS p FROM audit_pending \
                       WHERE tenant_id = $1) pending \
                 WHERE p ->> 'eventType' = $2 \
             ) events ORDER BY occurred_at, id",
        )
        .bind(self.b.uuid())
        .bind(event_type)
        .fetch_all(&mut admin)
        .await
        .unwrap();
        let mut seen = BTreeSet::new();
        rows.into_iter()
            .filter(|(id, ..)| seen.insert(*id))
            .map(|(_, details, node, assignment)| Event {
                details,
                node,
                assignment,
            })
            .collect()
    }
}

fn sorted(nodes: &[Uuid]) -> Value {
    let mut nodes = nodes.to_vec();
    nodes.sort();
    json!(nodes.iter().map(Uuid::to_string).collect::<Vec<_>>())
}

const ANCESTOR_READ: &str = core_authz::audit::ANCESTOR_READ;

/// A read at A of rows at A, A1 and A2 names A1 and A2 once (R57); the event names the reader's
/// node and assignment (R56).
async fn read_below_is_audited(h: &Harness) {
    let tree = h.ancestor_tree().await;
    h.readable("notes", json!([]), json!({})).await;
    for node in [tree.root, tree.a, tree.a1, tree.a2] {
        h.record_at("notes", node, json!({"title": "n"}), json!({})).await;
    }
    let (reader, binding) = h.reader_at("reader@b.example.com", tree.a).await;
    let (status, body, _) = h.read_bound(binding, reader, "notes").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["data"].as_array().unwrap().len(), 3, "{body}");
    let events = h.events(ANCESTOR_READ).await;
    assert_eq!(events.len(), 1, "{events:?}");
    assert_eq!(
        events[0].details,
        json!({"collection": "notes", "nodes": sorted(&[tree.a1, tree.a2]), "nodeCount": 2, "rowCount": 2})
    );
    assert_eq!(events[0].node, Some(tree.a));
    assert_eq!(events[0].assignment, Some(binding.assignment));
}

/// R57: rows a `down-and-up` read returns from A's ancestors do not count, nor do rows at A;
/// only the row at A1 does.
pub(crate) async fn down_and_up_ancestor_rows_do_not_count(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let tree = h.ancestor_tree().await;
    h.readable("policies", json!([]), json!({"treeReads": "down-and-up"}))
        .await;
    h.record_at("policies", tree.root, json!({"title": "root"}), json!({}))
        .await;
    h.record_at("policies", tree.a, json!({"title": "a"}), json!({})).await;
    let (reader, binding) = h.reader_at("reader@b.example.com", tree.a).await;
    let (status, body, _) = h.read_bound(binding, reader, "policies").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["data"].as_array().unwrap().len(), 2, "{body}");
    assert!(
        h.events(ANCESTOR_READ).await.is_empty(),
        "rows at A and above count for nothing"
    );

    h.record_at("policies", tree.a1, json!({"title": "a1"}), json!({}))
        .await;
    let (status, body, _) = h.read_bound(binding, reader, "policies").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["data"].as_array().unwrap().len(), 3, "{body}");
    let events = h.events(ANCESTOR_READ).await;
    assert_eq!(events.len(), 1, "{events:?}");
    assert_eq!(
        events[0].details,
        json!({"collection": "policies", "nodes": [tree.a1.to_string()], "nodeCount": 1, "rowCount": 1})
    );
}

/// R57: an included row counts: a project at A read with its tasks at A1 and A2 is one event
/// naming the request's collection; the primary row alone (at A) counts for nothing. A root
/// binding counts like any other.
pub(crate) async fn include_counts(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let tree = h.ancestor_tree().await;
    // A task below its project references it (R28): every node that reads a task reads it.
    h.readable("projects", json!([]), json!({"treeReads": "down-and-up"}))
        .await;
    h.readable(
        "tasks",
        json!([{"name": "project", "type": "LOOKUP", "reference": {"collection": "projects", "inverseName": "tasks"}}]),
        json!({}),
    )
    .await;
    let project = h.record_at("projects", tree.a, json!({"title": "p"}), json!({})).await;
    let link = json!({"project": {"data": {"type": "projects", "id": project}}});
    for node in [tree.a1, tree.a2, tree.a2] {
        h.record_at("tasks", node, json!({"title": "t"}), link.clone()).await;
    }
    let (reader, binding) = h.reader_at("reader@b.example.com", tree.a).await;
    let (status, body, _) = h.read_bound(binding, reader, &format!("projects/{project}")).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(h.events(ANCESTOR_READ).await.is_empty(), "a row at A alone");

    let (status, body, _) = h
        .read_bound(binding, reader, &format!("projects/{project}?include=tasks"))
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["included"].as_array().unwrap().len(), 3, "{body}");
    let events = h.events(ANCESTOR_READ).await;
    assert_eq!(events.len(), 1, "{events:?}");
    assert_eq!(
        events[0].details,
        json!({"collection": "projects", "nodes": sorted(&[tree.a1, tree.a2]), "nodeCount": 2, "rowCount": 3})
    );

    // The root's admin reads every row below the root: A's project and the three tasks.
    let (status, body) = h
        .get(
            &api_path(&h.b, &format!("projects/{project}?include=tasks")),
            &h.b,
            h.b.admin,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let events = h.events(ANCESTOR_READ).await;
    assert_eq!(events.len(), 2, "{events:?}");
    assert_eq!(
        events[1].details,
        json!({"collection": "projects", "nodes": sorted(&[tree.a, tree.a1, tree.a2]), "nodeCount": 3, "rowCount": 4})
    );
    assert_eq!(events[1].node, Some(tree.root));
}

/// R57: at most `audit.ancestor-reads.max-nodes` node ids, the smallest; `nodeCount` counts all.
pub(crate) async fn node_list_is_capped(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::with_settings(pool, connect, &[(core_authz::audit::ANCESTOR_READS_MAX_NODES, "1")]).await;
    let tree = h.ancestor_tree().await;
    h.readable("notes", json!([]), json!({})).await;
    for node in [tree.a1, tree.a2] {
        h.record_at("notes", node, json!({"title": "n"}), json!({})).await;
    }
    let (reader, binding) = h.reader_at("reader@b.example.com", tree.a).await;
    let (status, body, _) = h.read_bound(binding, reader, "notes").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let events = h.events(ANCESTOR_READ).await;
    assert_eq!(events.len(), 1, "{events:?}");
    let first = tree.a1.min(tree.a2);
    assert_eq!(
        events[0].details,
        json!({"collection": "notes", "nodes": [first.to_string()], "nodeCount": 2, "rowCount": 2})
    );
}

/// R58: with the ordinary lane closed (the tenant's stored audit bytes past the watermark), a
/// read below the node is `503` and sends no rows; a read of the node's own rows still answers.
pub(crate) async fn closed_lane_fails_the_read(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let tree = h.ancestor_tree().await;
    h.readable("notes", json!([]), json!({})).await;
    let own = h.record_at("notes", tree.a, json!({"title": "a"}), json!({})).await;
    h.record_at("notes", tree.a1, json!({"title": "a1"}), json!({})).await;
    let (reader, binding) = h.reader_at("reader@b.example.com", tree.a).await;
    let mut admin = h.tdb.admin().await;
    sqlx::query(
        "INSERT INTO audit_storage_usage (tenant_id, stored_bytes) VALUES ($1, $2) \
         ON CONFLICT (tenant_id) DO UPDATE SET stored_bytes = $2",
    )
    .bind(h.b.uuid())
    .bind(1_i64 << 50)
    .execute(&mut admin)
    .await
    .unwrap();
    drop(admin);
    // The pending pass reads the usage of a tenant with audited work: the lane closes at its next
    // pass, and the next read below A fails.
    let mut last = Value::Null;
    for _ in 0..100 {
        let (status, body, headers) = h.read_bound(binding, reader, "notes").await;
        if status == StatusCode::SERVICE_UNAVAILABLE {
            assert_eq!(body["errors"][0]["code"], "SERVICE_UNAVAILABLE", "{body}");
            assert!(body.get("data").is_none(), "{body}");
            assert!(headers.contains_key("retry-after"), "{headers:?}");
            let (status, body, _) = h.read_bound(binding, reader, &format!("notes/{own}")).await;
            assert_eq!(status, StatusCode::OK, "a row at A needs no audit: {body}");
            return;
        }
        assert_eq!(status, StatusCode::OK, "{body}");
        last = body;
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("the ordinary lane never closed: {last}");
}

/// R58: past the member limit the read is `429 AUDIT_LIMIT_EXCEEDED` with `Retry-After`.
pub(crate) async fn member_limit_is_429(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::with_settings(pool, connect, &[("audit.member.max-per-minute", "1")]).await;
    let tree = h.ancestor_tree().await;
    h.readable("notes", json!([]), json!({})).await;
    h.record_at("notes", tree.a1, json!({"title": "a1"}), json!({})).await;
    let (reader, binding) = h.reader_at("reader@b.example.com", tree.a).await;
    let mut last = Value::Null;
    for _ in 0..100 {
        let (status, body, headers) = h.read_bound(binding, reader, "notes").await;
        if status == StatusCode::TOO_MANY_REQUESTS {
            assert_eq!(body["errors"][0]["code"], "AUDIT_LIMIT_EXCEEDED", "{body}");
            assert!(body.get("data").is_none(), "{body}");
            assert!(headers.contains_key("retry-after"), "{headers:?}");
            return;
        }
        assert_eq!(status, StatusCode::OK, "{body}");
        last = body;
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("the member limit never answered: {last}");
}

/// R57 at A over A1 and A2 (`audit.spec.ts` "an ancestor read is audited").
pub(crate) async fn ancestor_read_is_audited(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    read_below_is_audited(&h).await;
}

/// R61: a document download, a file read, names the reader's node and assignment like every
/// other event (R56).
pub(crate) async fn file_read_audit_has_the_node(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let (_, stored) = super::documents::stored_invoice(&h).await;
    let path = format!("/{}/api/documents/{stored}/file", h.b.slug);
    let response = h.send(Method::GET, &path, &h.b, Some(h.b.admin), None).await;
    assert_eq!(response.status(), StatusCode::OK);
    let events = h.events("document.downloaded").await;
    assert_eq!(events.len(), 1, "{events:?}");
    let binding = kn_service::assertion::testing::default_binding(h.b.uuid(), h.b.admin);
    assert_eq!(events[0].node, Some(h.b.uuid()), "the admin reads at the root");
    assert_eq!(
        events[0].assignment,
        Some(binding.assignment),
        "through its root assignment"
    );
}
