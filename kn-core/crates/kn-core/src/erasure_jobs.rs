//! The erasure jobs (kn-dev spec p10/08): `core.retention.apply` (R8), `core.erasure.plan` (R20,
//! R21) and `core.erasure.execute` (R25). All three are scheduled-job types seeded as data and run
//! per tenant; the two request jobs sweep the tenant's requests (a request is its own queue: its
//! `status` and its `erasure_request_item` rows are the cursor), so a crash resumes where the last
//! committed batch stopped. Each record is erased by `Pipeline::erase` (R11), the only erasing
//! code, in a batch's own `TenantTx`.
//!
//! A security path (`.github/security-paths.yaml`).

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use core_api::RecordsState;
use core_authz::RecordGate;
use core_jobs::run::{TypeFailure, TypeHandler, TypeOutput, TypeRun};
use core_metadata::actor::PlatformWriter;
use core_metadata::erasure::{self, Cause, Mode, Outcome, Rule};
use core_metadata::pipeline::Request;
use core_metadata::store::{self, Tx};
use core_model::Collection;
use futures::FutureExt as _;
use futures::future::BoxFuture;
use kn_db::{NodeBinding, TenantScope, TenantTx};
use kn_nats::EventContext;
use kn_outbox::{PartitionKey, PendingReceipt, Subject};
use sea_query::ExprTrait as _;
use serde_json::{Value, json};
use uuid::Uuid;

type BoxError = Box<dyn std::error::Error + Send + Sync>;

/// The job types.
pub const RETENTION_TYPE: &str = "core.retention.apply";
/// See [`RETENTION_TYPE`].
pub const PLAN_TYPE: &str = "core.erasure.plan";
/// See [`RETENTION_TYPE`].
pub const EXECUTE_TYPE: &str = "core.erasure.execute";
/// The event a batch of erased records raises (R19): ids only.
const RECORDS_ERASED: &str = "records.erased";

/// The three handlers share one state.
#[derive(Clone)]
pub struct Erasure {
    records: RecordsState<RecordGate>,
}

impl Erasure {
    /// The handlers over the record routes' state.
    pub fn new(records: RecordsState<RecordGate>) -> Arc<Self> {
        Arc::new(Self { records })
    }

    /// The handler of `kind`.
    pub fn of(self: &Arc<Self>, kind: &'static str) -> Arc<Job> {
        Arc::new(Job {
            state: self.clone(),
            kind,
        })
    }

    async fn begin<'a>(&'a self, tenant: &TenantScope) -> Result<TenantTx<'a>, BoxError> {
        Ok(self
            .records
            .db()
            .begin_tenant(tenant, NodeBinding::root("kn-core:erasure_jobs"))
            .await?)
    }

    /// The tenant's active user collection `name`.
    async fn collection(&self, tx: &mut TenantTx<'_>, name: &str) -> Result<Option<Collection>, BoxError> {
        let registry = self.records.engine().pipeline().registry();
        for user in core_storage::definition::load_all(tx).await? {
            if user.active
                && user.name == name
                && let Ok(collection) = user.resolve(registry)
            {
                return Ok(Some(collection));
            }
        }
        Ok(None)
    }

    async fn commit(&self, tx: TenantTx<'_>, pending: Vec<PendingReceipt>) -> Result<(), BoxError> {
        self.records
            .engine()
            .pipeline()
            .emitter()
            .outbox()
            .commit(tx, pending)
            .await?;
        Ok(())
    }

    /// The `records.erased` event of one page of `ids` of `collection` (R19): no value, the mode,
    /// whether attachments go, and the cause.
    async fn event(
        &self,
        tx: &mut TenantTx<'_>,
        collection: &str,
        ids: &[Uuid],
        mode: &str,
        attachments: &str,
        cause: Cause<'_>,
    ) -> Result<Option<PendingReceipt>, BoxError> {
        if ids.is_empty() {
            return Ok(None);
        }
        let tenant = tx.tenant().to_string();
        let event = core_outbox::Event {
            subject: Subject::new(format!("kelta.record.erased.{tenant}.{collection}"))?,
            key: PartitionKey::new([tenant, collection.to_owned(), ids[0].to_string()]),
            event_type: RECORDS_ERASED,
            org_node: None,
            payload: {
                // Keys in the schema's order (kn-protocol `records-erased.v1`).
                let mut payload = serde_json::Map::new();
                payload.insert("collection".into(), json!(collection));
                payload.insert("ids".into(), json!(ids));
                payload.insert("mode".into(), json!(mode));
                // R15: attachments go for a delete, and for an anonymize that says `delete`.
                payload.insert("attachments".into(), json!(mode == "delete" || attachments == "delete"));
                if let Some(request) = cause.request {
                    payload.insert("request".into(), json!(request));
                }
                if let Some(policy) = cause.policy {
                    payload.insert("policy".into(), json!(policy));
                }
                Value::Object(payload)
            },
        };
        let emitter = self.records.engine().pipeline().emitter();
        Ok(Some(emitter.emit(tx, &EventContext::default(), event).await?))
    }

    /// Erases `ids` of `collection` in one transaction. Returns each id's outcome.
    async fn erase_page(
        &self,
        tenant: &TenantScope,
        collection: &Collection,
        ids: &[Uuid],
        mode: Mode,
        attachments: &str,
        cause: Cause<'_>,
    ) -> Result<Vec<(Uuid, Outcome)>, BoxError> {
        let pipeline = self.records.engine().pipeline();
        let request = Request::platform(PlatformWriter::ERASURE, None, None);
        let mut tx = self.begin(tenant).await?;
        let mut outcomes = Vec::with_capacity(ids.len());
        let mut done = Vec::new();
        // A delete a ledger turned into an anonymization (R44, R15) announces an anonymize.
        let mut instead = Vec::new();
        let mut pending = Vec::new();
        // Kn-dev spec p6/17 R33: a record whose signed document must be kept is not deleted.
        let deletes = mode == Mode::Delete && collection.erasure_delete_allowed;
        let mut forms = Vec::new();
        for id in ids {
            if deletes
                && crate::documents::store::kept(&mut tx, collection.name(), Some(*id))
                    .await?
                    .is_some()
            {
                outcomes.push((*id, Outcome::Held("keepUntil".to_owned())));
                continue;
            }
            let outcome = pipeline
                .erase(
                    &mut Tx::Tenant(&mut tx),
                    &request,
                    collection,
                    *id,
                    mode,
                    cause,
                    &mut pending,
                )
                .await?;
            match outcome {
                Outcome::Erased => done.push(*id),
                Outcome::AnonymizedInstead => instead.push(*id),
                _ => {}
            }
            // Its unsigned forms and their reviews go with either mode; a signed PDF stays.
            if matches!(outcome, Outcome::Erased | Outcome::AnonymizedInstead) {
                forms.extend(
                    crate::form_documents::store::delete_unsigned(&mut tx, collection.name(), Some(*id)).await?,
                );
            }
            outcomes.push((*id, outcome));
        }
        if let Some(queue) = pipeline.emitter().audit().filter(|_| !forms.is_empty()) {
            pending.extend(crate::form_documents::cascade::audit(queue, &mut tx, "erasure", None, forms).await?);
        }
        pending.extend(
            self.event(&mut tx, collection.name(), &done, mode.as_str(), attachments, cause)
                .await?,
        );
        pending.extend(
            self.event(
                &mut tx,
                collection.name(),
                &instead,
                Mode::Anonymize.as_str(),
                attachments,
                cause,
            )
            .await?,
        );
        // Kn-dev spec p11/02 R28.
        if !(done.is_empty() && instead.is_empty()) {
            crate::reports::runs::forget_results(&mut tx).await?;
        }
        self.commit(tx, pending).await?;
        Ok(outcomes)
    }
}

/// The most kept documents one report lists.
const MAX_KEPT: i64 = 500;

const PERSONAL: &[&str] = &["email", "username", "firstName", "lastName", "phone"];

impl Erasure {
    /// R18, R46: each user of `ids` anonymized (the one function p9/12 R49 runs: `status`
    /// `ANONYMIZED`, the personal attributes null, the personal rows and receipts gone), its audit
    /// rows redacted to their commitments, and a tombstone, all in one transaction. A user who holds
    /// a platform-admin grant, is `SERVICE` or is the requester is `failed`.
    async fn erase_users(
        &self,
        tenant: &TenantScope,
        request: Uuid,
        requester: Option<Uuid>,
        ids: &[Uuid],
    ) -> Result<Vec<(Uuid, Outcome)>, BoxError> {
        let pipeline = self.records.engine().pipeline();
        let collection = pipeline
            .registry()
            .get(core_model::kernel::USERS)
            .ok_or("users is not in the registry")?;
        let writer = Request::platform(PlatformWriter::ERASURE, None, None);
        let mut tx = self.begin(tenant).await?;
        let tenant_id = tx.tenant().as_uuid();
        let (mut outcomes, mut pending, mut rows_changed) = (Vec::new(), Vec::new(), 0_i64);
        for user in ids {
            let found: Option<(String, String, bool)> = sqlx::query_as(
                "SELECT u.user_type, u.status, EXISTS (SELECT 1 FROM platform_admin p \
                   WHERE p.grantee_tenant_id = u.tenant_id AND p.grantee_user_id = u.id AND p.revoked_at IS NULL) \
                 FROM platform_user u WHERE u.tenant_id = $1 AND u.id = $2 FOR UPDATE OF u",
            )
            .bind(tenant_id)
            .bind(user)
            .fetch_optional(tx.conn())
            .await?;
            let outcome = match found {
                None => Outcome::SkippedAlready,
                Some((_, status, _)) if status == "ANONYMIZED" => Outcome::SkippedAlready,
                Some((kind, _, admin)) if admin || kind == "SERVICE" || Some(*user) == requester => Outcome::Failed,
                Some(_) => {
                    let mut changes = core_metadata::store::Record::new();
                    changes.insert("status".into(), json!("ANONYMIZED"));
                    let mut names = Vec::new();
                    for field in PERSONAL {
                        if collection.own_field(field).is_some() {
                            changes.insert((*field).into(), Value::Null);
                            names.push((*field).to_owned());
                        }
                    }
                    let written = pipeline
                        .update(&mut Tx::Tenant(&mut tx), &writer, collection, *user, changes)
                        .await
                        .map_err(|e| format!("anonymizing a user: {e:?}"))?;
                    pending.extend(written.pending);
                    let inval = core_identity_data::users::principal_inval(*user).map_err(|e| e.to_string())?;
                    pending.push(
                        pipeline
                            .emitter()
                            .emit(&mut tx, &EventContext::default(), inval)
                            .await?,
                    );
                    // R46: the audit rows of this user keep their commitments and lose the members.
                    let (_, changed) = crate::audit_chain::cli::redact_in(&mut tx, tenant_id, *user, None).await?;
                    rows_changed += changed;
                    let cause = Cause {
                        request: Some(request),
                        policy: None,
                        overrides: None,
                    };
                    erasure::tombstone(
                        &mut Tx::Tenant(&mut tx),
                        collection,
                        *user,
                        None,
                        "anonymize",
                        &names,
                        cause,
                    )
                    .await?;
                    Outcome::Erased
                }
            };
            outcomes.push((*user, outcome));
        }
        // Kn-dev spec p11/02 R28.
        if outcomes.iter().any(|(_, outcome)| matches!(outcome, Outcome::Erased)) {
            crate::reports::runs::forget_results(&mut tx).await?;
        }
        if rows_changed > 0
            && let Some(queue) = pipeline.emitter().audit()
        {
            let event = kn_audit::AuditEvent::builder("audit-row.redacted")
                .details(&kn_audit::details::AuditRowRedacted {
                    rows: u64::try_from(rows_changed).unwrap_or(0),
                    members: ["actorLogin", "clientIp", "userAgent", "targetName"]
                        .map(str::to_owned)
                        .to_vec(),
                })
                .build()?;
            pending.push(kn_audit::enqueue(queue, &mut tx, event).await?);
        }
        self.commit(tx, pending).await?;
        Ok(outcomes)
    }
}

/// One of the three job types' handler.
pub struct Job {
    state: Arc<Erasure>,
    kind: &'static str,
}

impl TypeHandler for Job {
    fn run<'a>(&'a self, run: TypeRun<'a>) -> BoxFuture<'a, Result<TypeOutput, TypeFailure>> {
        async move {
            let result = match self.kind {
                RETENTION_TYPE => self.state.retention(run.tenant).await,
                PLAN_TYPE => self.state.plan(run.tenant).await,
                _ => self.state.execute(run.tenant).await,
            };
            result.map_err(|e| TypeFailure::Transient(format!("{}: {e}", self.kind)))
        }
        .boxed()
    }
}

const OPEN: &str = "SELECT id, subject_collection, subject_id, mode, attachments FROM erasure_request \
     WHERE tenant_id = $1 AND status = $2 AND ($3::text IS NULL OR not_before IS NULL OR not_before <= $3::timestamptz) \
     ORDER BY created_at LIMIT 20 FOR UPDATE SKIP LOCKED";

type RequestRow = (Uuid, String, String, String, String);

impl Erasure {
    async fn rules(&self, tx: &mut TenantTx<'_>) -> Result<BTreeMap<(String, String), Rule>, BoxError> {
        let rows: Vec<(String, String, String)> = sqlx::query_as(
            "SELECT c.name, r.reference_field, r.action FROM erasure_rule r \
             JOIN collection c ON c.tenant_id = r.tenant_id AND c.id = r.collection_id WHERE r.tenant_id = $1",
        )
        .bind(tx.tenant().as_uuid())
        .fetch_all(tx.conn())
        .await?;
        Ok(rows
            .into_iter()
            .map(|(c, f, a)| ((c, f), if a == "include" { Rule::Include } else { Rule::Exclude }))
            .collect())
    }

    /// R20, R21: each `PLANNING` request's set, its items and counts; then `PLANNED`.
    pub async fn plan(&self, tenant: &TenantScope) -> Result<TypeOutput, BoxError> {
        let view = self.records.settings().tenant(tenant.id()).await.ok();
        let max_size = view
            .as_ref()
            .map_or(100_000, |v| v.u64_or("erasure.max-set-size", 100_000));
        let max_depth = view.as_ref().map_or(5, |v| v.u64_or("erasure.max-depth", 5));
        let mut planned = 0_u64;
        let mut failed = 0_u64;
        loop {
            let mut tx = self.begin(tenant).await?;
            let rows: Vec<RequestRow> = sqlx::query_as(OPEN)
                .bind(tx.tenant().as_uuid())
                .bind("PLANNING")
                .bind(None::<String>)
                .fetch_all(tx.conn())
                .await?;
            let Some((id, subject_collection, subject_id, mode, _)) = rows.into_iter().next() else {
                tx.commit().await?;
                break;
            };
            let rules = self.rules(&mut tx).await?;
            let subject = subject_id.parse::<Uuid>()?;
            // R18: a user is anonymized alone; its references are stamps and audit ids, kept.
            let set = if subject_collection == core_model::kernel::USERS {
                Ok(vec![erasure::Member {
                    depth: 0,
                    collection: subject_collection.clone(),
                    id: subject,
                }])
            } else {
                erasure::erasure_set(
                    &mut Tx::Tenant(&mut tx),
                    (&subject_collection, subject),
                    &rules,
                    u32::try_from(max_depth).unwrap_or(5),
                    usize::try_from(max_size).unwrap_or(100_000),
                )
                .await?
            };
            match set {
                Err(erasure::SetError::TooLarge) => {
                    sqlx::query(
                        "UPDATE erasure_request SET status = 'FAILED', finished_at = now(), updated_at = now(), \
                         counts = jsonb_build_object('errorCode', 'ERASURE_SET_TOO_LARGE') \
                         WHERE tenant_id = $1 AND id = $2",
                    )
                    .bind(tx.tenant().as_uuid())
                    .bind(id)
                    .execute(tx.conn())
                    .await?;
                    failed += 1;
                }
                Ok(members) => {
                    let mut per: BTreeMap<String, (u64, u64)> = BTreeMap::new();
                    let mut held_total = 0_u64;
                    let mut cache: BTreeMap<String, Option<Collection>> = BTreeMap::new();
                    for member in &members {
                        if !cache.contains_key(&member.collection) {
                            let found = self.collection(&mut tx, &member.collection).await?;
                            cache.insert(member.collection.clone(), found);
                        }
                        let entry = per.entry(member.collection.clone()).or_default();
                        entry.0 += 1;
                        if let (Some(Some(collection)), Some(settings)) =
                            (cache.get(&member.collection), Some(self.records.settings()))
                        {
                            // Kn-dev spec p6/17 R33: a kept document holds its record from a delete.
                            let kept = mode == "delete"
                                && collection.erasure_delete_allowed
                                && crate::documents::store::kept(&mut tx, collection.name(), Some(member.id))
                                    .await?
                                    .is_some();
                            let mut inner = Tx::Tenant(&mut tx);
                            if kept {
                                entry.1 += 1;
                                held_total += 1;
                            } else if let Some(record) = store::find(&mut inner, collection, member.id, false).await?
                                && erasure::matching(&mut inner, collection, &record, settings)
                                    .await?
                                    .is_some()
                            {
                                entry.1 += 1;
                                held_total += 1;
                            }
                        } else if member.collection != core_model::kernel::USERS {
                            continue;
                        }
                        sqlx::query(
                            "INSERT INTO erasure_request_item (id, tenant_id, request_id, collection, record_id, depth) \
                             VALUES ($1, $2, $3, $4, $5, $6) ON CONFLICT DO NOTHING",
                        )
                        .bind(Uuid::now_v7())
                        .bind(tx.tenant().as_uuid())
                        .bind(id)
                        .bind(&member.collection)
                        .bind(member.id)
                        .bind(i32::try_from(member.depth).unwrap_or(i32::MAX))
                        .execute(tx.conn())
                        .await?;
                    }
                    let collections: serde_json::Map<String, Value> = per
                        .into_iter()
                        .map(|(name, (records, held))| (name, json!({"records": records, "held": held})))
                        .collect();
                    sqlx::query(
                        "UPDATE erasure_request SET status = 'PLANNED', planned_at = now(), updated_at = now(), \
                         counts = $3 WHERE tenant_id = $1 AND id = $2 AND status = 'PLANNING'",
                    )
                    .bind(tx.tenant().as_uuid())
                    .bind(id)
                    .bind(json!({"total": members.len(), "held": held_total, "collections": collections}))
                    .execute(tx.conn())
                    .await?;
                    planned += 1;
                }
            }
            tx.commit().await?;
        }
        Ok(TypeOutput {
            output: json!({"status": "ok", "total": planned, "erased": failed}),
            dry_run: None,
        })
    }

    /// R25: each due `CONFIRMED` (and each resumable `RUNNING`) request, children first, in pages.
    pub async fn execute(&self, tenant: &TenantScope) -> Result<TypeOutput, BoxError> {
        let view = self.records.settings().tenant(tenant.id()).await.ok();
        let size = i64::try_from(view.as_ref().map_or(100, |v| v.u64_or("erasure.batch-size", 100))).unwrap_or(100);
        let now = jiff::Timestamp::now();
        let mut finished = 0_u64;
        for status in ["CONFIRMED", "RUNNING"] {
            let mut skip: BTreeSet<Uuid> = BTreeSet::new();
            loop {
                let mut tx = self.begin(tenant).await?;
                let rows: Vec<RequestRow> = sqlx::query_as(OPEN)
                    .bind(tx.tenant().as_uuid())
                    .bind(status)
                    .bind(Some(now.to_string()))
                    .fetch_all(tx.conn())
                    .await?;
                let Some((id, _, _, mode, attachments)) = rows.into_iter().find(|r| !skip.contains(&r.0)) else {
                    tx.commit().await?;
                    break;
                };
                // The compare-and-set CONFIRMED -> RUNNING (R25).
                sqlx::query(
                    "UPDATE erasure_request SET status = 'RUNNING', started_at = coalesce(started_at, now()), \
                     updated_at = now() WHERE tenant_id = $1 AND id = $2 AND status = 'CONFIRMED'",
                )
                .bind(tx.tenant().as_uuid())
                .bind(id)
                .execute(tx.conn())
                .await?;
                // R43: the permissions the confirmer's override stands on, per collection.
                let (held, requester): (Value, Option<Uuid>) = sqlx::query_as(
                    "SELECT override_permissions, requested_by FROM erasure_request WHERE tenant_id = $1 AND id = $2",
                )
                .bind(tx.tenant().as_uuid())
                .bind(id)
                .fetch_one(tx.conn())
                .await?;
                let permissions: BTreeMap<String, BTreeSet<String>> = held
                    .as_object()
                    .map(|object| {
                        object
                            .iter()
                            .map(|(collection, names)| {
                                let names = names.as_array().into_iter().flatten().filter_map(Value::as_str);
                                (collection.clone(), names.map(str::to_owned).collect())
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                // One collection's next page, deepest first.
                let page: Vec<(String, Uuid)> = sqlx::query_as(
                    "SELECT collection, record_id FROM erasure_request_item WHERE tenant_id = $1 AND request_id = $2 \
                     AND outcome IS NULL ORDER BY depth DESC, collection, record_id LIMIT $3",
                )
                .bind(tx.tenant().as_uuid())
                .bind(id)
                .bind(size)
                .fetch_all(tx.conn())
                .await?;
                if page.is_empty() {
                    self.finish(&mut tx, id).await?;
                    tx.commit().await?;
                    finished += 1;
                    continue;
                }
                tx.commit().await?;
                let wanted = if mode == "delete" {
                    Mode::Delete
                } else {
                    Mode::Anonymize
                };
                let first = page[0].0.clone();
                let ids: Vec<Uuid> = page.iter().filter(|(c, _)| *c == first).map(|(_, i)| *i).collect();
                let mut read = self.begin(tenant).await?;
                let collection = self.collection(&mut read, &first).await?;
                read.commit().await?;
                let outcomes = match collection {
                    _ if first == core_model::kernel::USERS => self.erase_users(tenant, id, requester, &ids).await?,
                    Some(collection) => {
                        let cause = Cause {
                            request: Some(id),
                            policy: None,
                            overrides: permissions.get(first.as_str()),
                        };
                        self.erase_page(tenant, &collection, &ids, wanted, &attachments, cause)
                            .await?
                    }
                    // The collection is gone: its records went with it.
                    None => ids.iter().map(|i| (*i, Outcome::SkippedAlready)).collect(),
                };
                let mut tx = self.begin(tenant).await?;
                for (record, outcome) in outcomes {
                    sqlx::query(
                        "UPDATE erasure_request_item SET outcome = $5, at = now(), updated_at = now() \
                         WHERE tenant_id = $1 AND request_id = $2 AND collection = $3 AND record_id = $4",
                    )
                    .bind(tx.tenant().as_uuid())
                    .bind(id)
                    .bind(&first)
                    .bind(record)
                    .bind(outcome.as_str())
                    .execute(tx.conn())
                    .await?;
                }
                tx.commit().await?;
                skip.clear();
            }
        }
        Ok(TypeOutput {
            output: json!({"status": "ok", "total": finished, "erased": finished}),
            dry_run: None,
        })
    }

    /// R25: the request's end state from its items, and the audit of it (the hook's effect is the
    /// write path of a person; the job's write is audited here in the same transaction).
    async fn finish(&self, tx: &mut TenantTx<'_>, id: Uuid) -> Result<(), BoxError> {
        let rows: Vec<(String, i64)> = sqlx::query_as(
            "SELECT coalesce(outcome, 'failed'), count(*) FROM erasure_request_item \
             WHERE tenant_id = $1 AND request_id = $2 GROUP BY 1",
        )
        .bind(tx.tenant().as_uuid())
        .bind(id)
        .fetch_all(tx.conn())
        .await?;
        let counts: serde_json::Map<String, Value> = rows.iter().map(|(k, n)| (k.clone(), json!(n))).collect();
        let total: i64 = rows.iter().map(|(_, n)| n).sum();
        let done: i64 = rows
            .iter()
            .filter(|(k, _)| matches!(k.as_str(), "erased" | "anonymized-instead" | "skipped-already"))
            .map(|(_, n)| n)
            .sum();
        let status = if done == total { "COMPLETED" } else { "PARTIAL" };
        // R26, R39: the report names every surface and its bound.
        let (mode, attachments, subject): (String, String, String) = sqlx::query_as(
            "SELECT mode, attachments, subject_collection FROM erasure_request WHERE tenant_id = $1 AND id = $2",
        )
        .bind(tx.tenant().as_uuid())
        .bind(id)
        .fetch_one(tx.conn())
        .await?;
        let mode = if mode == "delete" {
            Mode::Delete
        } else {
            Mode::Anonymize
        };
        let mut surfaces = erasure::surfaces(
            mode,
            mode == Mode::Delete || attachments == "delete",
            subject == core_model::kernel::USERS,
        );
        // Kn-dev spec p6/17 R33: the signed PDFs that stay, each with the day it may go.
        let kept = crate::documents::store::kept_of_erasure(tx, id, MAX_KEPT).await?;
        if !kept.is_empty() {
            surfaces["generatedDocuments"]["kept"] = kept
                .into_iter()
                .map(|(document, until, zone)| {
                    json!({"id": crate::documents::wire(document), "keepUntil": crate::documents::read::day(until, &zone)})
                })
                .collect();
        }
        sqlx::query(
            "UPDATE erasure_request SET status = $3, finished_at = now(), updated_at = now(), \
             counts = counts || jsonb_build_object('total', $4::bigint, 'erased', $5::bigint, 'outcomes', $6::jsonb), \
             surfaces = $7::jsonb \
             WHERE tenant_id = $1 AND id = $2 AND status = 'RUNNING'",
        )
        .bind(tx.tenant().as_uuid())
        .bind(id)
        .bind(status)
        .bind(total)
        .bind(done)
        .bind(Value::Object(counts))
        .bind(surfaces)
        .execute(tx.conn())
        .await?;
        Ok(())
    }
}

const POLICIES: &str = "SELECT p.id, c.name, p.name, p.basis_field, p.retain_days, p.condition, p.action, p.attachments \
     FROM retention_policy p JOIN collection c ON c.tenant_id = p.tenant_id AND c.id = p.collection_id \
     WHERE p.tenant_id = $1 AND p.active ORDER BY c.name, p.name";

type PolicyRow = (Uuid, String, String, String, i32, Option<String>, String, String);

impl Erasure {
    /// R8: every active policy's expired records, at most `retention.batch-size` ×
    /// `retention.max-batches` per policy, each through the erase operation. In dry-run
    /// (`retention.policies.dry-run`) the run counts and erases nothing.
    pub async fn retention(&self, tenant: &TenantScope) -> Result<TypeOutput, BoxError> {
        let view = self.records.settings().tenant(tenant.id()).await.ok();
        let get = |key: &str, default: u64| view.as_ref().map_or(default, |v| v.u64_or(key, default));
        let batch = i64::try_from(get("retention.batch-size", 1000)).unwrap_or(200);
        let batches = get("retention.max-batches", 20);
        let dry = view
            .as_ref()
            .is_none_or(|v| v.get_or::<bool>("retention.policies.dry-run", true));
        let now = jiff::Timestamp::now();
        let mut tx = self.begin(tenant).await?;
        let policies: Vec<PolicyRow> = sqlx::query_as(POLICIES)
            .bind(tx.tenant().as_uuid())
            .fetch_all(tx.conn())
            .await?;
        tx.commit().await?;
        let mut report = Vec::new();
        let mut remaining = false;
        for (_, collection_name, name, basis, days, condition, action, attachments) in policies {
            let mut read = self.begin(tenant).await?;
            let Some(collection) = self.collection(&mut read, &collection_name).await? else {
                read.commit().await?;
                continue;
            };
            read.commit().await?;
            let cutoff = now
                .checked_sub(jiff::SignedDuration::from_hours(i64::from(days) * 24))
                .map_err(|e| e.to_string())?;
            let Some(column) = collection.field(&basis).map(|f| f.column.clone()) else {
                continue;
            };
            let mode = if action == "delete" {
                Mode::Delete
            } else {
                Mode::Anonymize
            };
            let mut counts: BTreeMap<&'static str, u64> = BTreeMap::new();
            let mut matched = 0_u64;
            let mut last = Uuid::nil();
            let mut exhausted = 0_u64;
            'pages: for _ in 0..batches {
                let mut tx = self.begin(tenant).await?;
                let table = tx.user_table(&collection_name)?;
                let mut select = sea_query::Query::select();
                select
                    .column(sea_query::Alias::new("id"))
                    .from(table.table_ref())
                    .and_where(sea_query::Expr::col(sea_query::Alias::new("tenant_id")).eq(tx.tenant().as_uuid()))
                    .and_where(
                        sea_query::Expr::col(sea_query::Alias::new(column.as_str()))
                            .lt(sea_query::Expr::val(cutoff.to_string()).cast_as(sea_query::Alias::new("timestamptz"))),
                    )
                    .and_where(sea_query::Expr::col(sea_query::Alias::new("id")).gt(last));
                if mode == Mode::Anonymize {
                    select.and_where(sea_query::Expr::col(sea_query::Alias::new("erased_at")).is_null());
                }
                select
                    .order_by(sea_query::Alias::new("id"), sea_query::Order::Asc)
                    .limit(u64::try_from(batch).unwrap_or(0));
                let (text, values) = sea_query_sqlx::SqlxBinder::build_sqlx(&select, sea_query::PostgresQueryBuilder);
                let candidate_rows = sqlx::QueryBuilder::<sqlx::Postgres>::with_arguments(text, values)
                    .build()
                    .fetch_all(tx.conn())
                    .await?;
                let candidates: Vec<Uuid> = candidate_rows
                    .iter()
                    .filter_map(|row| sqlx::Row::try_get::<Uuid, _>(row, 0).ok())
                    .collect();
                let mut ids = Vec::new();
                for id in &candidates {
                    let keep = match &condition {
                        None => true,
                        Some(condition) => {
                            match store::find(&mut Tx::Tenant(&mut tx), &collection, *id, false).await? {
                                Some(record) => {
                                    let options = core_metadata::formulas::FormulaOptions::resolve(
                                        self.records.settings(),
                                        Some(tenant.id()),
                                    )
                                    .await?;
                                    erasure::condition_true(&collection, &record, condition, &options)?
                                }
                                None => false,
                            }
                        }
                    };
                    if keep {
                        ids.push(*id);
                    }
                }
                tx.commit().await?;
                let Some(next) = candidates.last().copied() else {
                    break 'pages;
                };
                last = next;
                matched += ids.len() as u64;
                if !dry && !ids.is_empty() {
                    let cause = Cause {
                        request: None,
                        policy: Some(&name),
                        overrides: None,
                    };
                    for (_, outcome) in self
                        .erase_page(tenant, &collection, &ids, mode, &attachments, cause)
                        .await?
                    {
                        *counts.entry(outcome.as_str()).or_default() += 1;
                    }
                }
                if i64::try_from(candidates.len()).unwrap_or(0) < batch {
                    break 'pages;
                }
                exhausted += 1;
            }
            if exhausted >= batches {
                remaining = true;
            }
            report.push(json!({
                "collection": collection_name,
                "policy": name,
                "matched": matched,
                "erased": counts.get("erased").copied().unwrap_or(0),
                "deleted": if mode == Mode::Delete { counts.get("erased").copied().unwrap_or(0) } else { 0 },
                "anonymized": if mode == Mode::Anonymize {
                    counts.get("erased").copied().unwrap_or(0) + counts.get("anonymized-instead").copied().unwrap_or(0)
                } else { counts.get("anonymized-instead").copied().unwrap_or(0) },
                "held": counts.get("held").copied().unwrap_or(0),
                "sealed": counts.get("sealed").copied().unwrap_or(0),
                "locked": counts.get("locked").copied().unwrap_or(0),
                "failed": 0,
            }));
        }
        Ok(TypeOutput {
            output: json!({
                "dryRun": dry,
                "cutoff": now.to_string(),
                "policies": report,
                "remaining": remaining,
            }),
            dry_run: Some(dry),
        })
    }
}
