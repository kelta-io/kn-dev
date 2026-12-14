//! Kn-dev spec p9/12 R30–R38, R58: an offboarding's export on the core process as `serve` wires
//! it, through its own job workers: what it holds (only the subtree, only the tenant), who
//! fetches it, its audits, its failure and retry, its erasure and the ledger's `records.erased`.

use std::io::Read as _;

use super::apply_prereqs::pat;
use super::node_admin::Tree;
use super::*;

const OFFBOARDINGS: &str = "org-node-offboardings";

fn start_body(node: Uuid) -> Value {
    json!({"data": {"type": OFFBOARDINGS,
        "relationships": {"orgNode": {"data": {"type": "org-nodes", "id": node}}}}})
}

/// A file answer: status, headers and bytes.
pub(super) struct File {
    pub(super) status: StatusCode,
    pub(super) headers: reqwest::header::HeaderMap,
    pub(super) bytes: Vec<u8>,
}

impl Harness {
    /// `GET`/`DELETE` of an export path as `user`, bound to `binding` (else its default), raw.
    pub(super) async fn export_call(
        &self,
        method: Method,
        path: &str,
        user: Uuid,
        binding: Option<kn_service::assertion::Binding>,
    ) -> File {
        let assertion = match binding {
            Some(binding) => self.running.signer.bound(binding).for_request(
                crate::AUDIENCE,
                self.b.uuid(),
                Some(user),
                method.as_str(),
                path,
            ),
            None => self
                .running
                .signer
                .for_request(crate::AUDIENCE, self.b.uuid(), Some(user), method.as_str(), path),
        };
        let response = self
            .http
            .request(method, self.running.url(path))
            .header(kn_service::assertion::HEADER, assertion)
            .send()
            .await
            .unwrap();
        File {
            status: response.status(),
            headers: response.headers().clone(),
            bytes: response.bytes().await.unwrap().to_vec(),
        }
    }

    /// Suspends `node` and starts its offboarding as `b`'s admin; the offboarding's id.
    pub(super) async fn offboard(&self, node: Uuid) -> Uuid {
        let body = json!({"data": {"type": "org-nodes", "id": node, "attributes": {"status": "SUSPENDED"}}});
        let (status, answer) = self
            .call(
                Method::PATCH,
                &api_path(&self.b, &format!("org-nodes/{node}")),
                &self.b,
                Some(self.b.admin),
                Some(body),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{answer}");
        let (status, answer) = self
            .call(
                Method::POST,
                &api_path(&self.b, OFFBOARDINGS),
                &self.b,
                Some(self.b.admin),
                Some(start_body(node)),
            )
            .await;
        assert_eq!(status, StatusCode::ACCEPTED, "{answer}");
        Uuid::parse_str(answer["data"]["id"].as_str().unwrap()).unwrap()
    }

    /// The offboarding's status once it leaves `EXPORTING`, and its error code.
    pub(super) async fn exported(&self, id: Uuid) -> (String, Option<String>) {
        for _ in 0..600 {
            let mut admin = self.tdb.admin().await;
            let row: (String, Option<String>) =
                sqlx::query_as("SELECT status, error_code FROM org_node_offboarding WHERE tenant_id = $1 AND id = $2")
                    .bind(self.b.uuid())
                    .bind(id)
                    .fetch_one(&mut admin)
                    .await
                    .unwrap();
            if row.0 != "EXPORTING" {
                return row;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!("the export never ended");
    }

    pub(super) fn export_path(&self, id: Uuid, rest: &str) -> String {
        api_path(&self.b, &format!("{OFFBOARDINGS}/{id}/export{rest}"))
    }

    /// The rows of every ndjson part whose name starts with `prefix`.
    async fn part_rows(&self, id: Uuid, manifest: &Value, prefix: &str) -> Vec<Value> {
        let mut rows = Vec::new();
        for part in manifest["parts"].as_array().unwrap() {
            let name = part["name"].as_str().unwrap();
            if part["kind"] != json!("ndjson") || !name.starts_with(prefix) {
                continue;
            }
            let n = part["n"].as_i64().unwrap();
            let file = self
                .export_call(
                    Method::GET,
                    &self.export_path(id, &format!("/parts/{n}")),
                    self.b.admin,
                    None,
                )
                .await;
            assert_eq!(file.status, StatusCode::OK);
            assert_eq!(
                crate::org_lifecycle::export::sha256(&file.bytes),
                part["sha256"].as_str().unwrap()
            );
            let mut text = String::new();
            flate2::read::MultiGzDecoder::new(&file.bytes[..])
                .read_to_string(&mut text)
                .unwrap();
            rows.extend(text.lines().map(|l| serde_json::from_str::<Value>(l).unwrap()));
        }
        rows
    }
}

/// R30–R35: the export holds the subtree's nodes and no other, the requester fetches the manifest
/// and parts with R35's headers, each fetch audited; another admin, a member and tenant `a` get
/// nothing; the list never shows a digest or a part.
#[sqlx::test(migrations = false)]
async fn export_holds_only_the_subtree_and_only_the_requester_fetches(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let tree = Tree::new(&h).await;
    let id = h.offboard(tree.north).await;
    assert_eq!(h.exported(id).await, ("EXPORTED".to_owned(), None));

    let file = h
        .export_call(Method::GET, &h.export_path(id, "/manifest"), h.b.admin, None)
        .await;
    assert_eq!(file.status, StatusCode::OK);
    for (name, value) in [
        ("cache-control", "no-store"),
        ("x-content-type-options", "nosniff"),
        ("content-type", "application/json"),
    ] {
        assert_eq!(file.headers.get(name).unwrap(), value, "{name}");
    }
    assert!(
        file.headers["content-disposition"]
            .to_str()
            .unwrap()
            .starts_with("attachment")
    );
    assert_eq!(
        file.headers["content-length"].to_str().unwrap(),
        file.bytes.len().to_string()
    );
    let manifest: Value = serde_json::from_slice(&file.bytes).unwrap();
    assert_eq!(manifest["formatVersion"], json!(1), "{manifest}");
    assert_eq!(manifest["node"], json!(tree.north), "{manifest}");
    // R32: the stored bytes are RFC 8785's form of themselves.
    assert_eq!(core_vault::seal::jcs(&manifest).unwrap().as_bytes(), &file.bytes[..]);

    let nodes = h.part_rows(id, &manifest, "nodes").await;
    let ids: Vec<&str> = nodes.iter().map(|n| n["id"].as_str().unwrap()).collect();
    assert!(ids.contains(&tree.north.to_string().as_str()), "{ids:?}");
    assert!(ids.contains(&tree.north_1.to_string().as_str()), "{ids:?}");
    assert!(!ids.contains(&tree.south.to_string().as_str()), "{ids:?}");
    assert!(!ids.contains(&h.b.uuid().to_string().as_str()), "{ids:?}");
    let assignments = h.part_rows(id, &manifest, "assignments").await;
    assert!(
        assignments
            .iter()
            .all(|a| a["relationships"]["orgNode"]["data"]["id"] != json!(tree.south)),
        "{assignments:?}"
    );

    let downloads = h.events("org-node.export-downloaded").await;
    assert!(
        downloads.iter().any(|e| e.details["part"] == json!("manifest")),
        "{downloads:?}"
    );

    // R35: nobody else; a member is refused by R22 first.
    let other = h
        .export_call(Method::GET, &h.export_path(id, "/manifest"), tree.lead, None)
        .await;
    assert!(
        matches!(other.status, StatusCode::NOT_FOUND | StatusCode::FORBIDDEN),
        "{}",
        other.status
    );
    let member = h
        .export_call(Method::GET, &h.export_path(id, "/manifest"), tree.member, None)
        .await;
    assert!(
        matches!(member.status, StatusCode::NOT_FOUND | StatusCode::FORBIDDEN),
        "{}",
        member.status
    );
    let assertion = h.running.signer.for_request(
        crate::AUDIENCE,
        h.a.uuid(),
        Some(h.a.admin),
        "GET",
        &api_path(&h.a, &format!("{OFFBOARDINGS}/{id}/export/manifest")),
    );
    let foreign = h
        .http
        .get(
            h.running
                .url(&api_path(&h.a, &format!("{OFFBOARDINGS}/{id}/export/manifest"))),
        )
        .header(kn_service::assertion::HEADER, assertion)
        .send()
        .await
        .unwrap();
    assert_eq!(foreign.status(), StatusCode::NOT_FOUND);
    let missing = h
        .export_call(Method::GET, &h.export_path(id, "/parts/99999"), h.b.admin, None)
        .await;
    assert_eq!(missing.status, StatusCode::NOT_FOUND);

    let (status, body) = h
        .get(&api_path(&h.b, &format!("{OFFBOARDINGS}/{id}")), &h.b, h.b.admin)
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let attributes = body["data"]["attributes"].as_object().unwrap();
    assert!(
        attributes.keys().all(|k| !k.contains("sha256") && !k.contains("part")),
        "{body}"
    );
    assert_eq!(h.events("org-node.export-ready").await.len(), 1);
}

/// R58: a PAT cannot fetch or erase (`403 OFFBOARDING_NEEDS_SESSION`).
#[sqlx::test(migrations = false)]
async fn a_pat_cannot_fetch_or_erase(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let tree = Tree::new(&h).await;
    let id = h.offboard(tree.north).await;
    assert_eq!(h.exported(id).await.0, "EXPORTED");
    for (method, rest) in [
        (Method::GET, "/manifest"),
        (Method::GET, "/parts/1"),
        (Method::DELETE, ""),
    ] {
        let (status, body) = pat(&h, method, &h.export_path(id, rest), &h.b, h.b.admin, None).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
        assert_eq!(body["errors"][0]["code"], json!("OFFBOARDING_NEEDS_SESSION"), "{body}");
    }
}

/// R37: an early erase only after the purge (`409` before); after it, the parts go, the ledger
/// drains in `records.erased` batches, and the manifest is `404`.
#[sqlx::test(migrations = false)]
async fn early_erase_only_after_the_purge(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::with_settings(pool, connect, &[("retention.batch-size", "2")]).await;
    let tree = Tree::new(&h).await;
    let id = h.offboard(tree.north).await;
    assert_eq!(h.exported(id).await.0, "EXPORTED");
    let early = h
        .export_call(Method::DELETE, &h.export_path(id, ""), h.b.admin, None)
        .await;
    assert_eq!(early.status, StatusCode::CONFLICT);

    // The purge is a later step: stand in for its end and its ledger.
    let mut admin = h.tdb.admin().await;
    sqlx::query(
        "UPDATE org_node_offboarding SET status = 'PURGED', purged_at = now() WHERE tenant_id = $1 AND id = $2",
    )
    .bind(h.b.uuid())
    .bind(id)
    .execute(&mut admin)
    .await
    .unwrap();
    for collection in ["cases", "cases", "cases", "notes"] {
        sqlx::query(
            "INSERT INTO org_node_purged_record (tenant_id, offboarding_id, collection, record_id) VALUES ($1, $2, $3, $4)",
        )
        .bind(h.b.uuid())
        .bind(id)
        .bind(collection)
        .bind(Uuid::now_v7())
        .execute(&mut admin)
        .await
        .unwrap();
    }
    drop(admin);

    let other = h
        .export_call(Method::DELETE, &h.export_path(id, ""), tree.lead, None)
        .await;
    assert!(
        matches!(other.status, StatusCode::NOT_FOUND | StatusCode::FORBIDDEN),
        "{}",
        other.status
    );
    let erase = h
        .export_call(Method::DELETE, &h.export_path(id, ""), h.b.admin, None)
        .await;
    assert_eq!(erase.status, StatusCode::NO_CONTENT);
    let gone = h
        .export_call(Method::GET, &h.export_path(id, "/manifest"), h.b.admin, None)
        .await;
    assert_eq!(gone.status, StatusCode::NOT_FOUND);

    let mut admin = h.tdb.admin().await;
    let (parts, ledger): (i64, i64) = sqlx::query_as(
        "SELECT (SELECT count(*) FROM org_node_export_part WHERE tenant_id = $1 AND offboarding_id = $2), \
                (SELECT count(*) FROM org_node_purged_record WHERE tenant_id = $1 AND offboarding_id = $2)",
    )
    .bind(h.b.uuid())
    .bind(id)
    .fetch_one(&mut admin)
    .await
    .unwrap();
    assert_eq!((parts, ledger), (0, 0));
    drop(admin);
    let erased = h.events("org-node.export-erased").await;
    assert_eq!(erased.len(), 1);
    assert_eq!(erased[0].details["reason"], json!("requested"));
    assert_eq!(erased[0].details["records"], json!(4));
}

/// R34: a failed export restarts from nothing on the requester's `PATCH`.
#[sqlx::test(migrations = false)]
async fn a_failed_export_restarts_from_nothing(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let tree = Tree::new(&h).await;
    let id = h.offboard(tree.north).await;
    assert_eq!(h.exported(id).await.0, "EXPORTED");
    let mut admin = h.tdb.admin().await;
    sqlx::query(
        "UPDATE org_node_offboarding SET status = 'EXPORT_FAILED', error_code = 'EXPORT_BUSY' \
         WHERE tenant_id = $1 AND id = $2",
    )
    .bind(h.b.uuid())
    .bind(id)
    .execute(&mut admin)
    .await
    .unwrap();
    drop(admin);
    let body = json!({"data": {"type": OFFBOARDINGS, "id": id, "attributes": {"status": "EXPORTING"}}});
    let (status, answer) = h
        .call(
            Method::PATCH,
            &api_path(&h.b, &format!("{OFFBOARDINGS}/{id}")),
            &h.b,
            Some(h.b.admin),
            Some(body),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(h.exported(id).await, ("EXPORTED".to_owned(), None));
    assert_eq!(h.events("org-node.export-ready").await.len(), 2);
}
