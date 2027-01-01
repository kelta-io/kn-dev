//! Kn-dev spec p9/12 R30–R38, R58: an offboarding's export on the core process as `serve` wires
//! it, through its own job workers: what it holds (only the subtree, only the tenant), who
//! fetches it, its audits, its failure and retry, its erasure and the ledger's `records.erased`.

use futures::StreamExt;
use std::io::Read as _;

use super::apply_prereqs::pat;
use super::node_admin::Tree;
use super::vault::platform_value;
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
        crate::testing::parse_any(answer["data"]["id"].as_str().unwrap()).unwrap()
    }

    /// The offboarding's status once it leaves `EXPORTING`, and its error code.
    pub(super) async fn exported(&self, id: Uuid) -> (String, Option<String>) {
        for _ in 0..1_800 {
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
    let prefixes = h.registry.prefixes();
    let ids: Vec<Uuid> = nodes
        .iter()
        .map(|node| prefixes.stored("org-nodes", node["id"].as_str().unwrap()).unwrap())
        .collect();
    assert!(ids.contains(&tree.north), "{ids:?}");
    assert!(ids.contains(&tree.north_1), "{ids:?}");
    assert!(!ids.contains(&tree.south), "{ids:?}");
    assert!(!ids.contains(&h.b.uuid()), "{ids:?}");
    let assignments = h.part_rows(id, &manifest, "assignments").await;
    let excluded_node = prefixes.wire("org-nodes", &tree.south.to_string());
    assert!(
        assignments
            .iter()
            .all(|a| a["relationships"]["orgNode"]["data"]["id"] != json!(excluded_node)),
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
    let mut published = h
        .nats
        .client()
        .subscribe(format!("kelta.record.erased.{}.>", h.b.uuid()))
        .await
        .unwrap();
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

    // R47, R54: each `records.erased` is what kn-files' consumer reads (`consumer::received`):
    // the subject's tenant token, the `X-Tenant-Id` header and the envelope's `tenantId` agree,
    // the message id is the event id, the payload's collection is the subject's, 1–500 ids.
    let tenant = h.b.uuid().to_string();
    let mut named = Vec::new();
    let mut rows = Vec::new();
    while named.len() < 4 {
        let Ok(Some(message)) = tokio::time::timeout(Duration::from_secs(15), published.next()).await else {
            break;
        };
        let subject = message.subject.to_string();
        let envelope: Value = serde_json::from_slice(&message.payload).unwrap();
        let header = |name: &str| -> Option<String> {
            message
                .headers
                .as_ref()
                .and_then(|headers| headers.get(name))
                .map(|value| value.as_str().to_owned())
        };
        let rest = subject.strip_prefix("kelta.record.erased.").unwrap().to_owned();
        let (token, collection) = rest.split_once('.').unwrap();
        assert_eq!(token, tenant, "{subject}");
        assert_eq!(
            header(kn_nats::headers::TENANT_ID).as_deref(),
            Some(tenant.as_str()),
            "{subject}"
        );
        assert_eq!(
            header(kn_nats::headers::ORG_NODE_ID).map(Value::String),
            Some(envelope["orgNodeId"].clone()),
            "{envelope}"
        );
        if let Some(message_id) = header(kn_nats::headers::MSG_ID) {
            assert_eq!(json!(message_id), envelope["eventId"], "{envelope}");
        }
        assert_eq!(envelope["eventType"], json!("records.erased"), "{envelope}");
        assert_eq!(envelope["tenantId"], json!(tenant), "{envelope}");
        assert!(
            envelope["eventId"]
                .as_str()
                .is_some_and(|e| crate::testing::parse_any(e).is_ok()),
            "{envelope}"
        );
        let payload = &envelope["payload"];
        assert_eq!(payload["collection"], json!(collection), "{envelope}");
        assert_eq!(payload["offboarding"], json!(id), "{envelope}");
        let ids = payload["ids"].as_array().unwrap();
        assert!((1..=500).contains(&ids.len()), "{envelope}");
        for record in ids {
            assert!(
                record.as_str().is_some_and(|r| crate::testing::parse_any(r).is_ok()),
                "{envelope}"
            );
            named.push((collection.to_owned(), record.as_str().unwrap().to_owned()));
        }
        rows.push(envelope);
    }
    named.sort();
    named.dedup();
    assert_eq!(named.len(), 4, "each erased record named once: {rows:?}");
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

impl Harness {
    /// Runs the scheduled job `org-node-export-expiry` now in tenant `b`: its output.
    async fn run_export_expiry(&self) -> Value {
        let (status, body) = self
            .get(
                &format!(
                    "/{}/api/scheduled-jobs?filter[name][eq]=org-node-export-expiry",
                    self.b.slug
                ),
                &self.b,
                self.b.admin,
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let job = body["data"][0]["id"].as_str().unwrap().to_owned();
        let run = json!({"data": {"type": "job-runs", "relationships": {
            "scheduledJob": {"data": {"type": "scheduled-jobs", "id": job}}}}});
        let (status, created) = self
            .call(
                Method::POST,
                &format!("/{}/api/job-runs", self.b.slug),
                &self.b,
                Some(self.b.admin),
                Some(run),
            )
            .await;
        assert_eq!(status, StatusCode::CREATED, "{created}");
        let run: Uuid = created["data"]["id"].as_str().unwrap().parse().unwrap();
        for _ in 0..600 {
            let mut admin = self.tdb.admin().await;
            let row: (String, Option<Value>) = sqlx::query_as("SELECT status, output FROM job_run WHERE id = $1")
                .bind(run)
                .fetch_one(&mut admin)
                .await
                .unwrap();
            if matches!(row.0.as_str(), "SUCCEEDED" | "FAILED") {
                assert_eq!(row.0, "SUCCEEDED", "{:?}", row.1);
                return row.1.unwrap_or(Value::Null);
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        panic!("the export expiry never ended");
    }

    async fn parts_of(&self, id: Uuid) -> i64 {
        let mut admin = self.tdb.admin().await;
        sqlx::query_scalar("SELECT count(*) FROM org_node_export_part WHERE tenant_id = $1 AND offboarding_id = $2")
            .bind(self.b.uuid())
            .bind(id)
            .fetch_one(&mut admin)
            .await
            .unwrap()
    }

    async fn offboarding_sql(&self, sql: &'static str, id: Uuid) {
        let mut admin = self.tdb.admin().await;
        sqlx::query(sql)
            .bind(self.b.uuid())
            .bind(id)
            .execute(&mut admin)
            .await
            .unwrap();
    }
}

/// R34: the tenant's held exports past `org-tree.exports.max-tenant-bytes` fail the export,
/// which holds nothing.
#[sqlx::test(migrations = false)]
async fn tenant_cap_fails_the_export(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::with_settings(pool, connect, &[("org-tree.exports.max-tenant-bytes", "1048576")]).await;
    let tree = Tree::new(&h).await;
    // South's export, grown to the cap.
    let held = h.offboard(tree.south).await;
    assert_eq!(h.exported(held).await.0, "EXPORTED");
    h.offboarding_sql(
        "UPDATE org_node_export_part SET bytes = decode(repeat('00', 1048576), 'hex') \
         WHERE tenant_id = $1 AND offboarding_id = $2 AND n = (SELECT max(n) FROM org_node_export_part \
           WHERE tenant_id = $1 AND offboarding_id = $2)",
        held,
    )
    .await;
    let id = h.offboard(tree.north).await;
    let (status, code) = h.exported(id).await;
    assert_eq!(status, "EXPORT_FAILED");
    assert_eq!(code.as_deref(), Some("EXPORT_TOO_LARGE"));
    assert_eq!(h.parts_of(id).await, 0, "a failed export holds nothing");
    let manifest = h
        .export_call(Method::GET, &h.export_path(id, "/manifest"), h.b.admin, None)
        .await;
    assert_eq!(manifest.status, StatusCode::NOT_FOUND);
}

/// R37: an export left unconfirmed past `unconfirmed-days` is cancelled by the hourly job,
/// `errorCode` `UNCONFIRMED`, its parts deleted and the cancel audited.
#[sqlx::test(migrations = false)]
async fn an_unconfirmed_export_is_cancelled(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    h.off_the_clock(&["org-node-export-expiry"]).await;
    let tree = Tree::new(&h).await;
    let stale = h.offboard(tree.north).await;
    assert_eq!(h.exported(stale).await.0, "EXPORTED");
    let fresh = h.offboard(tree.south).await;
    assert_eq!(h.exported(fresh).await.0, "EXPORTED");
    h.offboarding_sql(
        "UPDATE org_node_offboarding SET export_ready_at = now() - interval '31 days' WHERE tenant_id = $1 AND id = $2",
        stale,
    )
    .await;
    let output = h.run_export_expiry().await;
    assert_eq!(output["cancelled"], json!(1), "{output}");
    assert_eq!(
        h.exported(stale).await,
        ("CANCELLED".to_owned(), Some("UNCONFIRMED".to_owned()))
    );
    assert_eq!(h.parts_of(stale).await, 0);
    assert_eq!(h.exported(fresh).await.0, "EXPORTED", "a fresh export stays");
    assert!(h.parts_of(fresh).await > 0);
    let cancelled = h.events("org-node.offboarding-cancelled").await;
    assert_eq!(cancelled.len(), 1);
    assert_eq!(cancelled[0].details["reason"], json!("unconfirmed"));
    // The node stays suspended, its offboarding cleared.
    let mut admin = h.tdb.admin().await;
    let (status, offboarding): (String, Option<Uuid>) =
        sqlx::query_as("SELECT status, offboarding_id FROM org_node WHERE tenant_id = $1 AND id = $2")
            .bind(h.b.uuid())
            .bind(tree.north)
            .fetch_one(&mut admin)
            .await
            .unwrap();
    assert_eq!((status.as_str(), offboarding), ("SUSPENDED", None));
}

/// R37: the hourly job erases an export past its expiry, with no dry run, and drains its ledger;
/// R40: it enqueues again a scheduled purge whose job is gone.
#[sqlx::test(migrations = false)]
async fn expiry_job_erases_without_dry_run(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    h.off_the_clock(&["org-node-export-expiry"]).await;
    let tree = Tree::new(&h).await;
    let id = h.offboard(tree.north).await;
    assert_eq!(h.exported(id).await.0, "EXPORTED");
    // Stand in for a purge that ended 31 days ago, with a ledger.
    h.offboarding_sql(
        "UPDATE org_node_offboarding SET status = 'PURGED', purged_at = now() - interval '31 days', \
         export_expires_at = now() - interval '1 day' WHERE tenant_id = $1 AND id = $2",
        id,
    )
    .await;
    let mut admin = h.tdb.admin().await;
    for _ in 0..3 {
        sqlx::query(
            "INSERT INTO org_node_purged_record (tenant_id, offboarding_id, collection, record_id) VALUES ($1, $2, 'cases', $3)",
        )
        .bind(h.b.uuid())
        .bind(id)
        .bind(Uuid::now_v7())
        .execute(&mut admin)
        .await
        .unwrap();
    }
    drop(admin);
    // A scheduled purge of South whose job is gone.
    let south = h.offboard(tree.south).await;
    assert_eq!(h.exported(south).await.0, "EXPORTED");
    let manifest = h
        .export_call(Method::GET, &h.export_path(south, "/manifest"), h.b.admin, None)
        .await;
    assert_eq!(manifest.status, StatusCode::OK);
    let digest = crate::org_lifecycle::export::sha256(&manifest.bytes);
    let confirm = json!({"data": {"type": OFFBOARDINGS, "id": south,
        "attributes": {"status": "PURGE_SCHEDULED", "confirmExportSha256": digest}}});
    let (status, body) = h
        .call(
            Method::PATCH,
            &api_path(&h.b, &format!("{OFFBOARDINGS}/{south}")),
            &h.b,
            Some(h.b.admin),
            Some(confirm),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    h.offboarding_sql(
        "DELETE FROM job_queue WHERE tenant_id = $1 AND kind = 'core.org-node.purge' AND payload ->> 'offboardingId' = $2::text",
        south,
    )
    .await;

    let output = h.run_export_expiry().await;
    assert_eq!(output["erased"], json!(1), "{output}");
    assert_eq!(output["drained"], json!(3), "{output}");
    assert_eq!(output["resumed"], json!(1), "{output}");
    assert_eq!(
        output.get("dryRun").cloned().unwrap_or(json!(false)),
        json!(false),
        "{output}"
    );
    assert_eq!(h.parts_of(id).await, 0);
    let mut admin = h.tdb.admin().await;
    let (erased, ledger, jobs): (bool, i64, i64) = sqlx::query_as(
        "SELECT (SELECT export_erased_at IS NOT NULL FROM org_node_offboarding WHERE tenant_id = $1 AND id = $2), \
                (SELECT count(*) FROM org_node_purged_record WHERE tenant_id = $1 AND offboarding_id = $2), \
                (SELECT count(*) FROM job_queue WHERE tenant_id = $1 AND kind = 'core.org-node.purge' \
                   AND payload ->> 'offboardingId' = $3::text)",
    )
    .bind(h.b.uuid())
    .bind(id)
    .bind(south)
    .fetch_one(&mut admin)
    .await
    .unwrap();
    assert_eq!((erased, ledger, jobs), (true, 0, 1));
    let events = h.events("org-node.export-erased").await;
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].details["reason"], json!("expired"));
}

/// R30: a transaction that held an id when the offboarding started keeps the export waiting;
/// past `quiesce-timeout-ms` the export fails `EXPORT_BUSY`, and the requester's retry passes
/// once it ended.
#[sqlx::test(migrations = false)]
async fn quiesce_timeout_is_export_busy(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::with_settings(pool, connect, &[("org-tree.offboarding.quiesce-timeout-ms", "1000")]).await;
    let tree = Tree::new(&h).await;
    // A writer that holds a transaction id across the start.
    let mut holder = h.tdb.admin().await;
    sqlx::query("BEGIN").execute(&mut holder).await.unwrap();
    sqlx::query("SELECT pg_current_xact_id()")
        .execute(&mut holder)
        .await
        .unwrap();
    let id = h.offboard(tree.north).await;
    assert_eq!(
        h.exported(id).await,
        ("EXPORT_FAILED".to_owned(), Some("EXPORT_BUSY".to_owned()))
    );
    assert_eq!(h.parts_of(id).await, 0);
    sqlx::query("COMMIT").execute(&mut holder).await.unwrap();
    drop(holder);
    // Transaction ids are the server's, not the database's: another test's long transaction (a
    // template's provisioning) also holds the retry's quiesce, so the retry waits the default.
    let (status, body) = platform_value(&h, "org-tree.offboarding.quiesce-timeout-ms", json!(60_000)).await;
    assert!(status.is_success(), "{status}: {body}");
    let retry = json!({"data": {"type": OFFBOARDINGS, "id": id, "attributes": {"status": "EXPORTING"}}});
    let (status, body) = h
        .call(
            Method::PATCH,
            &api_path(&h.b, &format!("{OFFBOARDINGS}/{id}")),
            &h.b,
            Some(h.b.admin),
            Some(retry),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(h.exported(id).await, ("EXPORTED".to_owned(), None));
}

/// R33, R39: a requester who may offboard but not read users gets an export whose `users`
/// content has fewer `rows` than `stored`; it is fetched, `complete` is false, and the confirm
/// is `409 EXPORT_INCOMPLETE` naming the gap.
#[sqlx::test(migrations = false)]
async fn a_user_part_without_manage_users_is_incomplete(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let tree = Tree::new(&h).await;
    let t = &h.b;
    let (status, body) = h.post(t, t.admin, "profiles", json!({"name": "Offboarder"})).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let profile = crate::testing::parse_any(body["data"]["id"].as_str().unwrap()).unwrap();
    for permission in ["API_ACCESS", "OFFBOARD_ORG_NODES", "MANAGE_ORG_TREE", "VIEW_SETUP"] {
        let grant = json!({"profileId": profile, "permissionName": permission});
        let (status, body) = h.post(t, t.admin, "profile-system-permissions", grant).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
    }
    let requester = h.user(t, "offboarder@tenant-b.example.com", "Offboarder").await;
    let suspend = json!({"data": {"type": "org-nodes", "id": tree.north, "attributes": {"status": "SUSPENDED"}}});
    let (status, body) = h
        .call(
            Method::PATCH,
            &api_path(t, &format!("org-nodes/{}", tree.north)),
            t,
            Some(t.admin),
            Some(suspend),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let mut started = (StatusCode::IM_A_TEAPOT, Value::Null);
    for _ in 0..200 {
        started = h
            .call(
                Method::POST,
                &api_path(t, OFFBOARDINGS),
                t,
                Some(requester),
                Some(start_body(tree.north)),
            )
            .await;
        if started.0 == StatusCode::ACCEPTED {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(started.0, StatusCode::ACCEPTED, "{}", started.1);
    let id = crate::testing::parse_any(started.1["data"]["id"].as_str().unwrap()).unwrap();
    assert_eq!(h.exported(id).await.0, "EXPORTED");
    let file = h
        .export_call(Method::GET, &h.export_path(id, "/manifest"), requester, None)
        .await;
    assert_eq!(file.status, StatusCode::OK);
    let manifest: Value = serde_json::from_slice(&file.bytes).unwrap();
    assert_eq!(manifest["complete"], json!(false), "{manifest}");
    let users = manifest["contents"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["part"] == json!("users"))
        .unwrap()
        .clone();
    assert!(
        users["rows"].as_i64().unwrap() < users["stored"].as_i64().unwrap(),
        "{manifest}"
    );
    let digest = crate::org_lifecycle::export::sha256(&file.bytes);
    let confirm = json!({"data": {"type": OFFBOARDINGS, "id": id,
        "attributes": {"status": "PURGE_SCHEDULED", "confirmExportSha256": digest}}});
    let (status, body) = h
        .call(
            Method::PATCH,
            &api_path(t, &format!("{OFFBOARDINGS}/{id}")),
            t,
            Some(requester),
            Some(confirm),
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["errors"][0]["code"], json!("EXPORT_INCOMPLETE"), "{body}");
    let gaps = body["errors"][0]["meta"]["gaps"].to_string();
    assert!(gaps.contains("users"), "{body}");
    assert_eq!(h.exported(id).await.0, "EXPORTED", "nothing scheduled");
}

/// Starts `node`'s offboarding as `requester` (already suspended), once its grants reached the
/// process; the offboarding's id.
async fn start_as(h: &Harness, requester: Uuid, node: Uuid) -> Uuid {
    let t = &h.b;
    let mut started = (StatusCode::IM_A_TEAPOT, Value::Null);
    for _ in 0..200 {
        started = h
            .call(
                Method::POST,
                &api_path(t, OFFBOARDINGS),
                t,
                Some(requester),
                Some(start_body(node)),
            )
            .await;
        if started.0 == StatusCode::ACCEPTED {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(started.0, StatusCode::ACCEPTED, "{}", started.1);
    crate::testing::parse_any(started.1["data"]["id"].as_str().unwrap()).unwrap()
}

/// Suspends `node` as `b`'s admin.
async fn suspend(h: &Harness, node: Uuid) {
    let t = &h.b;
    let body = json!({"data": {"type": "org-nodes", "id": node, "attributes": {"status": "SUSPENDED"}}});
    let (status, answer) = h
        .call(
            Method::PATCH,
            &api_path(t, &format!("org-nodes/{node}")),
            t,
            Some(t.admin),
            Some(body),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{answer}");
}

/// R30 (p9/06 R3, R4): the export acts through the requester's assignment. A requester who loses
/// its root assignment while the export runs ends it at the next hop: `EXPORT_FAILED`,
/// `ORG_CONTEXT_ENDED`, nothing held.
#[sqlx::test(migrations = false)]
async fn ends_when_the_requester_loses_its_root_assignment(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::with_settings(pool, connect, &[("org-tree.offboarding.quiesce-timeout-ms", "60000")]).await;
    let tree = Tree::new(&h).await;
    let t = &h.b;
    let requester = h
        .user(t, "requester@tenant-b.example.com", "System Administrator")
        .await;
    suspend(&h, tree.north).await;
    // A writer that holds a transaction id across the start keeps the export in its quiesce.
    let mut holder = h.tdb.admin().await;
    sqlx::query("BEGIN").execute(&mut holder).await.unwrap();
    sqlx::query("SELECT pg_current_xact_id()")
        .execute(&mut holder)
        .await
        .unwrap();
    let id = start_as(&h, requester, tree.north).await;
    let root = h.root_of(t, requester).await;
    let (status, body) = h
        .change(t, t.admin, root, json!({"status": "SUSPENDED"}), json!({}))
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    sqlx::query("COMMIT").execute(&mut holder).await.unwrap();
    drop(holder);
    assert_eq!(
        h.exported(id).await,
        ("EXPORT_FAILED".to_owned(), Some("ORG_CONTEXT_ENDED".to_owned()))
    );
    assert_eq!(h.parts_of(id).await, 0, "a failed export holds nothing");
    let failed = h.events("org-node.export-failed").await;
    assert_eq!(failed.len(), 1, "{failed:?}");
}

/// R33: a field the requester's read leaves out makes its content incomplete: the content names
/// it in `hiddenFields`, `complete` is false, and the confirm is `409 EXPORT_INCOMPLETE` naming it.
#[sqlx::test(migrations = false)]
async fn a_masked_field_makes_it_incomplete(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let tree = Tree::new(&h).await;
    let t = &h.b;
    h.purge_collections(t).await;
    h.placed(t, "cases", tree.north, "inside", None).await;
    let (status, body) = h.post(t, t.admin, "profiles", json!({"name": "Offboarder"})).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let profile = crate::testing::parse_any(body["data"]["id"].as_str().unwrap()).unwrap();
    for permission in [
        "API_ACCESS",
        "OFFBOARD_ORG_NODES",
        "MANAGE_ORG_TREE",
        "MANAGE_USERS",
        "VIEW_SETUP",
    ] {
        let grant = json!({"profileId": profile, "permissionName": permission});
        let (status, body) = h.post(t, t.admin, "profile-system-permissions", grant).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
    }
    let collection = h.collection_id(t, "cases").await;
    let crud = json!({"profileId": profile, "collectionId": collection,
        "canCreate": true, "canRead": true, "canEdit": true, "canDelete": true});
    let (status, body) = h.post(t, t.admin, "profile-object-permissions", crud).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let mut admin = h.tdb.admin().await;
    let title: Uuid = sqlx::query_scalar("SELECT id FROM field WHERE collection_id = $1 AND name = 'title'")
        .bind(collection)
        .fetch_one(&mut admin)
        .await
        .unwrap();
    drop(admin);
    let hide = json!({"profileId": profile, "fieldId": title, "visibility": "HIDDEN"});
    let (status, body) = h.post(t, t.admin, "profile-field-permissions", hide).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let requester = h.user(t, "masked@tenant-b.example.com", "Offboarder").await;
    // The requester's bundle hides the title before the export reads.
    let path = format!("/{}/api/me/permissions", t.slug);
    let mut converged = false;
    for _ in 0..200 {
        let (status, body) = h.get(&path, t, requester).await;
        if status == StatusCode::OK
            && body["data"]["attributes"]["fieldPermissions"]["cases"]["title"] == json!("HIDDEN")
        {
            converged = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(converged, "the title never became hidden");
    suspend(&h, tree.north).await;
    let id = start_as(&h, requester, tree.north).await;
    assert_eq!(h.exported(id).await.0, "EXPORTED");
    let file = h
        .export_call(Method::GET, &h.export_path(id, "/manifest"), requester, None)
        .await;
    assert_eq!(file.status, StatusCode::OK);
    let manifest: Value = serde_json::from_slice(&file.bytes).unwrap();
    assert_eq!(manifest["complete"], json!(false), "{manifest}");
    let cases = manifest["contents"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["part"] == json!("records/cases"))
        .unwrap_or_else(|| panic!("no cases content: {manifest}"))
        .clone();
    assert_eq!(cases["rows"], cases["stored"], "{manifest}");
    assert_eq!(cases["hiddenFields"], json!(["title"]), "{manifest}");
    let digest = crate::org_lifecycle::export::sha256(&file.bytes);
    let confirm = json!({"data": {"type": OFFBOARDINGS, "id": id,
        "attributes": {"status": "PURGE_SCHEDULED", "confirmExportSha256": digest}}});
    let (status, body) = h
        .call(
            Method::PATCH,
            &api_path(t, &format!("{OFFBOARDINGS}/{id}")),
            t,
            Some(requester),
            Some(confirm),
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["errors"][0]["code"], json!("EXPORT_INCOMPLETE"), "{body}");
    let gaps = body["errors"][0]["meta"]["gaps"].to_string();
    assert!(gaps.contains("records/cases") && gaps.contains("title"), "{body}");
}
