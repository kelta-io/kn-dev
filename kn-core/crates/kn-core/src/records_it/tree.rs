//! The org tree kn-dev spec p9/03's record tests share: two regions under the root, `a` and
//! `b`, and a team `a1` under `a`. The record routes bind the node [`Harness::bind`] names.

use super::*;

/// The nodes of [`Harness::tree`].
pub(super) struct Tree {
    pub(super) root: Uuid,
    pub(super) a: Uuid,
    pub(super) a1: Uuid,
    pub(super) b: Uuid,
}

impl Harness {
    /// The record routes' requests bind `node`; `None` is the root.
    pub(super) fn bind(&self, node: Option<Uuid>) {
        self.rules.lock().unwrap().node = node;
    }

    /// The reach's array bound K the gate uses; `None` is the setting's default.
    pub(super) fn reach_max(&self, max: Option<u64>) {
        self.rules.lock().unwrap().reach_max = max;
    }

    /// A record of system collection `kind` created through the pipeline at the root, committed.
    pub(super) async fn root_create(&self, kind: &str, body: Value) -> Uuid {
        let actor = self.actor();
        let request = Request::testing(&actor, None, None);
        let collection = self.pipeline.registry().get(kind).unwrap();
        let mut tx = self
            .db
            .begin_tenant(&self.scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
        let written = self
            .pipeline
            .create(&mut Tx::Tenant(&mut tx), &request, collection, record(body))
            .await
            .unwrap();
        let id = id_of(&written.record);
        self.commit(tx, written.pending, false).await;
        id
    }

    /// `_define` of `name` with `fields` and the extra attributes `extra` (`treeScope`,
    /// `treeReads`, `uniqueConstraints`), committed with the echo, or the refusal.
    pub(super) async fn define_with(
        &self,
        name: &str,
        fields: Value,
        extra: Value,
    ) -> Result<(), core_metadata::WriteError> {
        let actor = self.actor();
        let request = Request::testing(&actor, None, None);
        let mut attributes =
            json!({"name": name, "idPrefix": crate::testing::test_prefix(name), "displayName": name, "fields": fields});
        for (key, value) in extra.as_object().unwrap() {
            attributes[key] = value.clone();
        }
        let body = json!({"data": {"type": define::RESOURCE_TYPE, "attributes": attributes}});
        let mut tx = self
            .db
            .begin_tenant(&self.scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
        let mut defined = define::define(&self.pipeline, &mut Tx::Tenant(&mut tx), &request, &body).await?;
        let pending = std::mem::take(&mut defined.pending);
        self.commit(tx, pending, true).await;
        Ok(())
    }

    /// Collection `name`'s definition row updated with `body` (its tree settings), committed with
    /// echo; the refusal as it is.
    pub(super) async fn retree(&self, name: &str, body: Value) -> Result<(), core_metadata::WriteError> {
        let mut admin = self.tdb.admin().await;
        let id: Uuid = sqlx::query_scalar("SELECT id FROM collection WHERE tenant_id = $1 AND name = $2")
            .bind(self.scope.id().as_uuid())
            .bind(name)
            .fetch_one(&mut admin)
            .await
            .unwrap();
        drop(admin);
        let actor = self.actor();
        let request = Request::testing(&actor, None, None);
        let collections = self.pipeline.registry().get(COLLECTIONS).unwrap();
        let mut tx = self
            .db
            .begin_tenant(&self.scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
        let written = self
            .pipeline
            .update(&mut Tx::Tenant(&mut tx), &request, collections, id, record(body))
            .await?;
        self.commit(tx, written.pending, true).await;
        Ok(())
    }

    /// A node of `node_type` under `parent`.
    pub(super) async fn node(&self, name: &str, node_type: &str, parent: Uuid) -> Uuid {
        let body = json!({"name": name, "nodeType": node_type, "parent": parent.to_string()});
        self.root_create(core_org_tree::NODES, body).await
    }

    /// The types `region` (under the root) and `team` (under a region), and [`Tree`]'s nodes.
    pub(super) async fn tree(&self) -> Tree {
        for (name, parents) in [("region", json!(["root"])), ("team", json!(["region"]))] {
            let body = json!({"name": name, "displayName": name, "allowedParents": parents});
            self.root_create(core_org_tree::TYPES, body).await;
        }
        let root = self.scope.id().as_uuid();
        let a = self.node("A", "region", root).await;
        let a1 = self.node("A1", "team", a).await;
        let b = self.node("B", "region", root).await;
        for node in [a, a1, b] {
            crate::testing::learn("org", node);
        }
        Tree { root, a, a1, b }
    }

    /// A record of `collection` placed at `node` by a root request: its id.
    pub(super) async fn at(&self, collection: &str, node: Uuid, attributes: Value) -> String {
        self.at_linked(collection, node, attributes, &[]).await
    }

    /// [`Self::at`] with references `(field, target type, id)`.
    pub(super) async fn at_linked(
        &self,
        collection: &str,
        node: Uuid,
        attributes: Value,
        links: &[(&str, &str, Option<&str>)],
    ) -> String {
        let bound = self.rules.lock().unwrap().node.take();
        let node = node.to_string();
        let mut all = vec![("orgNode", "org-nodes", Some(node.as_str()))];
        all.extend_from_slice(links);
        let data = self.create_document(collection, linked(attributes, &all)).await;
        self.bind(bound);
        data["id"].as_str().unwrap().to_owned()
    }

    /// The `name` of every record of `collection` the bound node lists.
    pub(super) async fn names(&self, collection: &str) -> BTreeSet<String> {
        let (status, body) = self
            .call(Method::GET, &format!("{collection}?page[size]=100"), None)
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        body["data"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| r["attributes"]["name"].as_str().unwrap().to_owned())
            .collect()
    }

    /// The node record `id` of `collection` sits at, read by the root.
    pub(super) async fn node_of(&self, collection: &str, id: &str) -> Value {
        let bound = self.rules.lock().unwrap().node.take();
        let (status, body) = self.call(Method::GET, &format!("{collection}/{id}"), None).await;
        self.bind(bound);
        assert_eq!(status, StatusCode::OK, "{body}");
        related(&body["data"], "orgNode").clone()
    }

    /// The `(code, pointer)` of every error of `body`.
    pub(super) fn errors_of(body: &Value) -> Vec<(String, String)> {
        body["errors"]
            .as_array()
            .map(|errors| {
                errors
                    .iter()
                    .map(|e| {
                        (
                            e["code"].as_str().unwrap_or_default().to_owned(),
                            e["source"]["pointer"].as_str().unwrap_or_default().to_owned(),
                        )
                    })
                    .collect()
            })
            .unwrap_or_default()
    }
}

/// `names` as a set.
pub(super) fn set<const N: usize>(names: [&str; N]) -> BTreeSet<String> {
    names.into_iter().map(str::to_owned).collect()
}
