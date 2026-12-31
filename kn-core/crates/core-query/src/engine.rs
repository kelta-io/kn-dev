//! The record engine (spec p1/08): resolves a collection for a request (C21), runs a list, a
//! `GET` and the writes in the request's `TenantTx`, and maps database errors by kind (C23).
//! Every statement runs in the transaction it is given; the caller commits.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use core_metadata::history::{self, Change, RecordAccess, Version, Window, data};
use core_metadata::messages::render;
use core_metadata::protection::{Protected, Sealed};
use core_metadata::store::{self, Record, Tx};
use core_metadata::{FieldError, Pipeline, Request, WriteError, Written};
use core_model::{AuthorizationVersion, Collection, Origin};
use core_storage::UserCollections;
use core_storage::definition::{self, UserCollection};
use kn_db::{DbError, TenantTx};
use serde_json::{Map, Value};
use sqlx::{Postgres, QueryBuilder};
use uuid::Uuid;

use crate::aggregate;
use crate::cascade;
use crate::constraint::{self, Kind};
use crate::error::EngineError;
use crate::get::{self, Lookup};
use crate::grammar::{Condition, ListQuery};
use crate::include;
use crate::pagination::Page;
use crate::scope::ReadScope;
use crate::sql::{self, Source};

/// The `STALE_WRITE` detail (R30).
pub const STALE_WRITE: &str = "This record was modified since you opened it. Reload the latest version and try again.";

/// Where a request reads its collection's definition from (C21).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fresh {
    /// The user-collection registry; a name it does not know is read from the database.
    Registry,
    /// The database, in the request's transaction: a retry. `lock` reads the `collection` row
    /// `FOR SHARE` (a write retry), so no DDL commits a third version under it.
    Database {
        /// `FOR SHARE`.
        lock: bool,
    },
}

/// The definition a user collection was resolved from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Definition {
    /// The `collection` row.
    pub id: Uuid,
    /// Its `current_version`.
    pub version: i32,
}

/// A collection resolved for one request.
#[derive(Clone, Debug)]
pub struct Resolved {
    /// The collection.
    pub collection: Collection,
    /// The definition of a user collection; `None` for a system collection.
    pub definition: Option<Definition>,
}

/// One cursor page of a list (kn-dev spec ops/db-query-load C2).
#[derive(Clone, Debug)]
pub struct CursorPage {
    /// The records of the page, served fields only.
    pub records: Vec<Record>,
    /// Each record's ciphertext, for the response projection (spec p2/21 Annex B).
    pub sealed: Vec<Sealed>,
    /// The position after the page's last row, when a next row may exist.
    pub next: Option<crate::cursor::After>,
}

/// One page of a list.
#[derive(Clone, Debug)]
pub struct Listed {
    /// The records of the page, served fields only.
    pub records: Vec<Record>,
    /// Each record's ciphertext, in the same order (spec p2/21 Annex B).
    pub sealed: Vec<Sealed>,
    /// The count of every matching record.
    pub total: u64,
}

/// One page of a list read without a count (kn-dev spec p3/06 C9).
#[derive(Clone, Debug)]
pub struct Ahead {
    /// The records of the page, served fields only.
    pub records: Vec<Record>,
    /// Each record's ciphertext, in the same order.
    pub sealed: Vec<Sealed>,
    /// Whether a later page holds any record.
    pub more: bool,
}

/// One page of versions.
#[derive(Clone, Debug)]
pub struct VersionPage {
    /// The versions of the page, as the reader may see them.
    pub versions: Vec<Version>,
    /// The count of every matching version.
    pub total: u64,
}

/// A record on a user collection's history routes (spec p2/30 → Read, step 2).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HistoryRecord {
    /// The live row, inside the caller's scope.
    Live,
    /// A deleted record's versions, for an all-row reader.
    Deleted,
}

/// How a delete runs.
#[derive(Clone, Copy, Debug, Default)]
pub struct DeleteOptions<'a> {
    /// The request's `If-Match` (R30).
    pub if_match: Option<&'a str>,
    /// `?confirmDestructive=true`: a delete guard's confirmation (spec p1/07).
    pub confirmed: bool,
    /// `query.cascade.max-records` (C22).
    pub cascade_max: u64,
    /// The caller's row scope for `delete` (spec p2/25 → Writes); empty for every row.
    pub conditions: &'a [Condition],
}

/// One complete tenant metadata snapshot, published atomically with authorization policies.
#[derive(Clone, Debug)]
pub struct MetadataSnapshot {
    /// Its durable revision/fingerprint; each resolved collection carries this stamp.
    pub version: AuthorizationVersion,
    /// User definitions from the same repeatable snapshot as the compiler inputs.
    pub collections: BTreeMap<String, Arc<UserCollection>>,
}

impl MetadataSnapshot {
    /// Inverse relationships derived solely from this same immutable metadata bundle.
    pub fn to_many(&self, name: &str) -> Vec<core_model::ToMany> {
        Engine::to_many_in(self.collections.values(), name)
    }

    /// The rollups reading `name`, from the same bundle (spec p2/27).
    pub fn rollups(&self, name: &str) -> Vec<core_model::ChildRollup> {
        Engine::rollups_in(self.collections.values(), name)
    }
}

/// Read-only typed access to the usable authorization bundle's served metadata. There is no
/// request-side loader; absence is an authorization refusal until lifecycle resynchronizes.
pub trait CollectionSnapshotSource: std::fmt::Debug + Send + Sync {
    /// The currently usable complete metadata bundle for this tenant.
    fn snapshot(&self, tenant: kn_db::TenantId) -> Option<Arc<MetadataSnapshot>>;
}

/// The record engine.
#[derive(Clone, Debug)]
pub struct Engine {
    pipeline: Pipeline,
    users: UserCollections,
    authorized_metadata: Option<Arc<dyn CollectionSnapshotSource>>,
    cascade: Option<Arc<dyn cascade::CascadeAuthority>>,
}

/// The ETag of a record (R29): `"` + base64url without padding of `updatedAt` as served + `"`.
pub fn etag(record: &Record) -> Option<String> {
    use base64::Engine as _;
    let updated = record.get("updatedAt")?.as_str()?;
    Some(format!(
        "\"{}\"",
        base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(updated)
    ))
}

/// The first step of a write (spec p2/21 Annex B): an API caller's package server-only value is
/// discarded, and every protected value leaves the body.
fn split(request: &Request<'_>, collection: &Collection, body: &mut Record) -> Protected {
    if request.actor.is_api_caller() {
        for name in collection.package_server_only() {
            body.remove(&name);
        }
    }
    Protected::split(collection, body)
}

/// `record` without its server-only fields (C19).
pub fn served(collection: &Collection, mut record: Record) -> Record {
    for name in collection.server_only() {
        record.remove(&name);
    }
    record
}

/// The read scope of a history read (spec p2/24 §5.4): a row outside it answers as a missing
/// record, and a key shows by the identity it had at write time.
struct Scoped<'s>(&'s ReadScope);

impl RecordAccess for Scoped<'_> {
    fn can_read(&self, _collection: &Collection, id: Uuid) -> bool {
        !self.0.excludes(id)
    }

    fn shows(&self, field_ids: Option<&serde_json::Map<String, Value>>, name: &str) -> bool {
        // Kn-dev spec p11/02 R23, R25: a version holds the whole value, which is not served.
        if self.0.reduced(name).is_some() {
            return false;
        }
        if name == "id" || !self.0.restricts_identities() {
            return true;
        }
        field_ids
            .and_then(|ids| ids.get(name))
            .and_then(Value::as_str)
            .and_then(|id| Uuid::try_parse(id).ok())
            .is_some_and(|id| self.0.admits_identity(id))
    }

    fn shows_current(&self, name: &str) -> bool {
        self.0.admits_field(name) && self.0.reduced(name).is_none()
    }

    fn restricts(&self) -> bool {
        self.0.restricts_identities()
    }

    fn strip(&self, collection: &Collection, snapshot: &mut serde_json::Map<String, Value>) {
        if collection.name() == core_model::kernel::FIELDS && !self.0.governance() {
            snapshot.remove("formula");
            snapshot.remove("picklist");
        }
    }

    fn project(&self, version: &mut Version) {
        if !self.0.admits_field("updatedAt") {
            version.created_at = String::new();
        }
        if !self.0.admits_field("updatedBy") {
            version.changed_by = None;
            version.changed_via = None;
            version.changed_by_hidden = true;
        }
    }
}

/// One page's rows of a history read.
fn window(page: &Page) -> Window {
    Window {
        size: page.size,
        skip: page.offset(),
    }
}

/// Which side of a diff (spec p1/03 → History contract).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DiffTarget {
    /// A version number.
    Version(i64),
    /// The record as stored (`to=current`).
    Current,
}

/// A history read's error: a missing record or version is `404`, a database error is a read's.
fn history_error(collection: &Collection, raw: &str, version: Option<i64>, error: WriteError) -> EngineError {
    match error {
        WriteError::NotFound => match version {
            Some(version) => EngineError::VersionNotFound {
                collection: collection.name().to_owned(),
                id: raw.to_owned(),
                version: version.to_string(),
            },
            None => not_found(collection, raw),
        },
        WriteError::Database(e) => read_error(collection, DbError::from(e)),
        WriteError::Db(e) => read_error(collection, e),
        other => EngineError::Write(other),
    }
}

/// A record id from the path: a malformed id names no record (R5).
pub fn record_id(collection: &Collection, raw: &str) -> Result<Uuid, EngineError> {
    // Kn-dev spec p10/09 R21, R26, R30: the codec runs before any lookup.
    collection
        .prefixes
        .stored_or_bare(collection.name(), raw)
        .map_err(|problem| bad_id(collection, raw, &problem))
}

/// A path id that is no wire id of `collection` (kn-dev spec p10/09 R21).
pub(crate) fn bad_id(collection: &Collection, raw: &str, problem: &core_model::IdProblem) -> EngineError {
    EngineError::RecordIdInvalid {
        collection: collection.name().to_owned(),
        id: raw.to_owned(),
        reason: problem.reason(),
        expected: problem.expected().map(|prefix| prefix.to_string()),
    }
}

fn not_found(collection: &Collection, id: &str) -> EngineError {
    EngineError::RecordNotFound {
        collection: collection.name().to_owned(),
        id: id.to_owned(),
    }
}

/// A database error of a read (C23). A data or operator error is a grammar defect (R14a).
pub(crate) fn read_error(collection: &Collection, error: DbError) -> EngineError {
    match constraint::kind(&error) {
        Kind::Timeout => EngineError::Timeout,
        Kind::Busy => EngineError::Busy(error.to_string()),
        Kind::StaleDefinition if collection.origin == Origin::User => {
            EngineError::StaleDefinition(collection.name().to_owned())
        }
        _ => {
            tracing::error!(collection = collection.name(), %error, "record read failed: a defect");
            EngineError::internal(error)
        }
    }
}

/// What a write was, for the error mapping.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Write {
    /// A create.
    Insert,
    /// An update.
    Update,
    /// A delete.
    Delete,
}

/// A failed write (C23): the pipeline's own refusals as they are, database errors by kind.
pub(crate) fn write_error(
    collection: &Collection,
    write: Write,
    body: &Record,
    id: Option<&str>,
    error: WriteError,
) -> EngineError {
    let db = match error {
        WriteError::NotFound => return not_found(collection, id.unwrap_or_default()),
        WriteError::Database(e) => DbError::from(e),
        WriteError::Db(e) => e,
        other => return EngineError::Write(other),
    };
    // Kn-dev spec p9/12 R27: the freeze trigger refused a row of the write (a cascade's too).
    if let DbError::OrgNodeOffboarding { offboarding } = &db {
        return EngineError::Write(WriteError::frozen(offboarding, None));
    }
    // Kn-dev spec p10/04 R3: a ledger trigger refused a row of the write.
    if let DbError::Ledger(refusal) = &db {
        return EngineError::Write(WriteError::ledger_refusal(*refusal));
    }
    match constraint::kind(&db) {
        Kind::Timeout => EngineError::Timeout,
        Kind::Busy => EngineError::Busy(db.to_string()),
        Kind::StaleDefinition if collection.origin == Origin::User => {
            EngineError::StaleDefinition(collection.name().to_owned())
        }
        Kind::Unique(name) => match constraint::unique_key(collection, &name) {
            Some(fields) => EngineError::UniqueViolation {
                collection: collection.name().to_owned(),
                key: fields.into_iter().map(|f| (f.to_owned(), text(body.get(f)))).collect(),
            },
            None => defect(collection, &format!("unmapped unique constraint {name}")),
        },
        Kind::Exclusion(name) => match constraint::range_key(collection, &name) {
            Some(key) => EngineError::RangeOverlap {
                collection: collection.name().to_owned(),
                fields: key.fields().into_iter().map(str::to_owned).collect(),
                from: key.from.clone(),
                to: key.to.clone(),
                to_sent: body.get(&key.to).is_some_and(|v| !v.is_null()),
            },
            // Kn-dev spec p10/11 R7: published sets of one (field, selector) never overlap in time.
            None if collection.name() == "field-definition-sets" && name == "field_definition_set_period" => {
                EngineError::RangeOverlap {
                    collection: collection.name().to_owned(),
                    fields: ["field", "selector", "effectiveFrom", "effectiveTo"]
                        .into_iter()
                        .map(str::to_owned)
                        .collect(),
                    from: "effectiveFrom".to_owned(),
                    to: "effectiveTo".to_owned(),
                    to_sent: body.get("effectiveTo").is_some_and(|v| !v.is_null()),
                }
            }
            None => defect(collection, &format!("unmapped exclusion constraint {name}")),
        },
        Kind::ForeignKey(_) if write == Write::Delete => EngineError::ReferencedRecord {
            collection: collection.name().to_owned(),
            id: id.unwrap_or_default().to_owned(),
        },
        Kind::ForeignKey(name) => match constraint::reference_field(collection, &name) {
            Some(field) => {
                let target = collection.field(field).and_then(|f| f.target()).unwrap_or_default();
                let value = collection.prefixes.wire(target, &text(body.get(field)));
                EngineError::Write(WriteError::Validation(vec![FieldError::new(
                    field,
                    "reference",
                    render(
                        "reference",
                        &[("value", &value), ("collection", target), ("field", field)],
                    ),
                )]))
            }
            None => defect(collection, &format!("unmapped foreign key {name}")),
        },
        _ => defect(collection, &db.to_string()),
    }
}

fn defect(collection: &Collection, cause: &str) -> EngineError {
    tracing::error!(collection = collection.name(), cause, "record write failed: a defect");
    EngineError::internal(cause)
}

/// A value as text, for a detail.
fn text(value: Option<&Value>) -> String {
    match value {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Null) | None => String::new(),
        Some(other) => other.to_string(),
    }
}

/// The include queries of one request, in its transaction.
struct IncludeFetch<'t, 'c> {
    tx: &'t mut TenantTx<'c>,
    sealed: include::SealedResources,
}

impl include::Fetch for IncludeFetch<'_, '_> {
    fn fetch<'a>(
        &'a mut self,
        query: include::Query<'a>,
    ) -> futures::future::BoxFuture<'a, Result<Vec<Record>, EngineError>> {
        Box::pin(async move {
            let level = query.level;
            let collection = &level.target;
            let Some(scope) = level.scope.as_ref() else {
                return Ok(Vec::new());
            };
            let source = Source::of(self.tx, collection).map_err(|e| read_error(collection, e))?;
            let view = scope.view(collection);
            let select = sql::related(&source, &view, query.column, &query.ids, scope, query.limit);
            let found = rows(self.tx, collection, &select)
                .await
                .map_err(|e| read_error(collection, e))?;
            let (records, sealed) = decode_sealed(&view, &found)?;
            for (record, sealed) in records.iter().zip(sealed).filter(|(_, sealed)| !sealed.is_empty()) {
                if let Some(id) = record.get("id").and_then(Value::as_str) {
                    self.sealed
                        .insert((collection.name().to_owned(), id.to_owned()), sealed);
                }
            }
            Ok(records)
        })
    }
}

/// Runs a select that answers one JSON text per row.
pub(crate) async fn rows(
    tx: &mut TenantTx<'_>,
    collection: &Collection,
    select: &sea_query::SelectStatement,
) -> Result<Vec<String>, DbError> {
    let (text, values) = sql::build(select);
    QueryBuilder::<Postgres>::with_arguments(text, values)
        .build_query_scalar::<String>()
        .persistent(!unnamed(collection))
        .fetch_all(tx.conn())
        .await
        .map_err(DbError::from)
}

/// Kn-dev spec p9/03 R22: a `node` collection's list, count and include statements are sent
/// unnamed, for every binding, so no cached generic plan freezes one reach's estimate for another.
pub(crate) fn unnamed(collection: &Collection) -> bool {
    collection.origin == core_model::Origin::User && collection.tree.scope == core_model::TreeScope::Node
}

fn decode(collection: &Collection, rows: &[String]) -> Result<Vec<Record>, EngineError> {
    rows.iter()
        .map(|row| {
            store::to_record(collection, row)
                .map(|r| served(collection, r))
                .map_err(EngineError::internal)
        })
        .collect()
}

/// [`decode`], with each row's ciphertext (spec p2/21 Annex B).
fn decode_sealed(collection: &Collection, rows: &[String]) -> Result<(Vec<Record>, Vec<Sealed>), EngineError> {
    let records = decode(collection, rows)?;
    let sealed = rows
        .iter()
        .map(|row| Sealed::of_row(collection, row).map_err(EngineError::internal))
        .collect::<Result<_, _>>()?;
    Ok((records, sealed))
}

impl Engine {
    /// An engine writing through `pipeline`, with the user collections of `users`.
    pub fn new(pipeline: Pipeline, users: UserCollections) -> Self {
        Self {
            pipeline,
            users,
            authorized_metadata: None,
            cascade: None,
        }
    }

    /// Uses `authority` to judge an API caller's cascades (spec p2/25 → Cascades). `main()` wires
    /// it; an engine without one denies them.
    #[must_use]
    pub fn with_cascade_authority(mut self, authority: Arc<dyn cascade::CascadeAuthority>) -> Self {
        self.cascade = Some(authority);
        self
    }

    /// The ring the response projection opens with; the pipeline seals with the same one.
    pub fn field_keys(&self) -> Option<&Arc<core_protection::FieldKeys>> {
        self.pipeline.field_keys()
    }

    /// Uses the authorization controller's immutable served metadata. The service wires this
    /// once; this is not an operator setting or a request-side cache-fill path.
    #[must_use]
    pub fn with_metadata_source(mut self, source: Arc<dyn CollectionSnapshotSource>) -> Self {
        self.authorized_metadata = Some(source);
        self
    }

    /// Bridge a setup-permission metadata-only read to the same installed authorization
    /// bundle and the durable revision visible in its tenant RR transaction. Framework
    /// engines without an authorization source retain their existing trusted test seam.
    pub async fn verify_setup_snapshot(
        &self,
        tx: &mut TenantTx<'_>,
        evidence: Option<&dyn core_metadata::UserAuthorization>,
    ) -> Result<(), EngineError> {
        let Some(source) = &self.authorized_metadata else {
            return Ok(());
        };
        let unavailable = || EngineError::Busy("authorization metadata snapshot unavailable".to_owned());
        let snapshot = source.snapshot(tx.tenant()).ok_or_else(unavailable)?;
        let evidence = evidence.ok_or_else(unavailable)?;
        if evidence.tenant() != tx.tenant() || evidence.authorization_version() != snapshot.version {
            return Err(unavailable());
        }
        let revision: Option<i64> = sqlx::query_scalar("SELECT revision FROM authz_revision WHERE tenant_id = $1")
            .bind(tx.tenant().as_uuid())
            .fetch_optional(tx.conn())
            .await
            .map_err(EngineError::internal)?;
        if revision.and_then(|revision| u64::try_from(revision).ok()) != Some(snapshot.version.generation) {
            return Err(unavailable());
        }
        Ok(())
    }

    /// A request-local engine/pipeline clone with verified immutable user evidence.
    #[must_use]
    pub fn with_user_authorization(&self, evidence: Option<Arc<dyn core_metadata::UserAuthorization>>) -> Self {
        Self {
            pipeline: self.pipeline.with_user_authorization(evidence),
            ..self.clone()
        }
    }

    /// A request-local clone whose write carries the route's input-only values (spec p3/05 C3).
    #[must_use]
    pub fn with_input_only(&self, input: Arc<core_metadata::InputOnly>) -> Self {
        Self {
            pipeline: self.pipeline.with_input_only(input),
            ..self.clone()
        }
    }

    /// The module bindings a write to user collection `name` of `tenant` may run, from the
    /// cached definitions (kn-dev spec p4/11 → Before the transaction): its own, and for a delete
    /// every before-delete hook of the tenant, since a `MASTER_DETAIL` cascade runs its
    /// children's. A superset is harmless: the list only says which code to have compiled.
    pub fn bindings(&self, tenant: kn_db::TenantId, name: &str, delete: bool) -> Vec<core_model::ModuleBinding> {
        let snapshot = self.users.snapshot();
        let mut found: Vec<core_model::ModuleBinding> = snapshot
            .get(tenant, name)
            .map(|collection| collection.extensions.clone())
            .unwrap_or_default();
        if delete {
            for collection in snapshot.of(tenant) {
                found.extend(
                    collection
                        .extensions
                        .iter()
                        .filter(|binding| binding.on_event("beforeDelete"))
                        .cloned(),
                );
            }
        }
        found.sort_by(|a, b| a.sha256.cmp(&b.sha256));
        found.dedup_by(|a, b| a.sha256 == b.sha256 && a.install == b.install);
        found
    }

    /// The write pipeline.
    pub fn pipeline(&self) -> &Pipeline {
        &self.pipeline
    }

    /// Step 5: the collection `name` of the transaction's tenant (R2, C1, C21): a system
    /// collection (kernel or package), else an active user collection. A platform resource is
    /// no tenant collection.
    pub async fn resolve(&self, tx: &mut TenantTx<'_>, name: &str, fresh: Fresh) -> Result<Resolved, EngineError> {
        let registry = self.pipeline.registry();
        let authorized = self
            .authorized_metadata
            .as_ref()
            .map(|source| {
                source
                    .snapshot(tx.tenant())
                    .ok_or_else(|| EngineError::Busy("authorization snapshot unavailable".into()))
            })
            .transpose()?;
        if let Some(collection) = registry.get(name) {
            if collection.origin == Origin::Platform {
                return Err(EngineError::CollectionNotFound(name.to_owned()));
            }
            let mut collection = collection.clone();
            collection.authorization_version = authorized.as_ref().map(|snapshot| snapshot.version);
            collection.prefixes = Arc::new(self.prefixes_of(tx.tenant(), registry, authorized.as_deref(), None));
            return Ok(Resolved {
                collection,
                definition: None,
            });
        }
        let from_database = |error: DbError| match constraint::kind(&error) {
            Kind::Timeout => EngineError::Timeout,
            Kind::Busy => EngineError::Busy(error.to_string()),
            _ => EngineError::internal(error),
        };
        let user = match fresh {
            Fresh::Registry => match &authorized {
                Some(snapshot) => snapshot.collections.get(name).map(|user| (**user).clone()),
                None => match self.users.get(tx.tenant(), name) {
                    Some(user) => Some((*user).clone()),
                    // Framework users retain C21; the authorization source never fills here.
                    None => definition::load_by_name(tx, name, false).await.map_err(from_database)?,
                },
            },
            Fresh::Database { lock } => definition::load_by_name(tx, name, lock).await.map_err(from_database)?,
        };
        let Some(user) = user.filter(|c| c.active) else {
            return Err(EngineError::CollectionNotFound(name.to_owned()));
        };
        let mut collection = user
            .resolve(registry)
            .map_err(|problems| EngineError::internal(problems.join("; ")))?;
        // Spec p2/03 → Inverse name contract, item 7: the to-many relationships the tenant's
        // reference fields give this collection, from the user-collection registry (rule 3).
        collection.to_many = match &authorized {
            Some(snapshot) => snapshot.to_many(name),
            None => self.to_many(tx.tenant(), name),
        };
        // Spec p2/27: a retry after a stale definition must meet a rollup added since, or its
        // write would skip maintenance and leave the value wrong for good.
        collection.rollups = match (fresh, &authorized) {
            (Fresh::Database { .. }, _) => definition::rollups_reading(tx, name).await.map_err(from_database)?,
            (Fresh::Registry, Some(snapshot)) => snapshot.rollups(name),
            (Fresh::Registry, None) => Self::rollups_in(self.users.snapshot().of(tx.tenant()), name),
        };
        collection.authorization_version = authorized.as_ref().map(|snapshot| snapshot.version);
        // Kn-dev spec p10/05 R2, R26: the reference data its formulas may read.
        if let Some(data) = self.pipeline.host_data(tx.tenant()).await {
            collection.host_data = data.slot();
        }
        // Kn-dev spec p10/09 R10, R14, R15: the same authorized metadata bundle supplies the
        // reference targets' prefixes (p2/14). The collection's own is the one just read.
        collection.prefixes = Arc::new(self.prefixes_of(tx.tenant(), registry, authorized.as_deref(), Some(&user)));
        Ok(Resolved {
            collection,
            definition: Some(Definition {
                id: user.id,
                version: user.version,
            }),
        })
    }

    /// The wire id (kn-dev spec p10/09 R14) of the stored id `id` of `collection`, a system collection
    /// or one of `tenant`'s user collections, read from the registries as they are now (no
    /// transaction: a frame or an event is made where none is open). An id that is no UUID and a
    /// collection with no prefix keep their text.
    pub fn wire_id(&self, tenant: kn_db::TenantId, collection: &str, id: &str) -> String {
        let system = self.pipeline().registry().prefixes();
        if system.prefix_of(collection).is_some() {
            return system.wire(collection, id);
        }
        let snapshot = self.users.snapshot();
        let prefix = snapshot
            .of(tenant)
            .find(|user| user.active && user.name == collection)
            .and_then(|user| user.id_prefix.clone());
        match prefix {
            Some(prefix) => core_model::Prefixes::of([(collection, prefix.as_str())]).wire(collection, id),
            None => id.to_owned(),
        }
    }

    /// The system and user collection prefixes from the same metadata used for resolution.
    fn prefixes_of(
        &self,
        tenant: kn_db::TenantId,
        registry: &core_model::SystemCollectionRegistry,
        authorized: Option<&MetadataSnapshot>,
        own: Option<&UserCollection>,
    ) -> core_model::Prefixes {
        let mut table = (**registry.prefixes()).clone();
        let mut add = |user: &UserCollection| {
            if user.active
                && let Some(prefix) = user.id_prefix.as_deref()
            {
                table.insert(&user.name, prefix);
            }
        };
        if let Some(snapshot) = authorized {
            for user in snapshot.collections.values() {
                add(user);
            }
        } else {
            // Framework users without an authorization source retain the legacy registry.
            for user in self.users.snapshot().of(tenant) {
                add(user);
            }
        }
        if let Some(own) = own {
            add(own);
        }
        table
    }

    /// The to-many relationships of user collection `name` of `tenant`: each active reference
    /// field of an active user collection that targets it with an `inverseName`, in name order.
    fn to_many(&self, tenant: kn_db::TenantId, name: &str) -> Vec<core_model::ToMany> {
        let snapshot = self.users.snapshot();
        Self::to_many_in(snapshot.of(tenant), name)
    }

    /// The rollups of active user collections reading `name`, in parent and field order.
    fn rollups_in<'a>(
        collections: impl Iterator<Item = &'a Arc<UserCollection>>,
        name: &str,
    ) -> Vec<core_model::ChildRollup> {
        let mut found: Vec<core_model::ChildRollup> = collections
            .filter(|parent| parent.active)
            .flat_map(|parent| {
                parent.fields.iter().filter_map(move |field| {
                    let spec = field.attributes.rollup.as_ref()?;
                    (field.active && spec.child_collection == name).then(|| core_model::ChildRollup {
                        parent: parent.name.clone(),
                        field: field.name.clone(),
                        spec: spec.clone(),
                    })
                })
            })
            .collect();
        found.sort_by(|a, b| (&a.parent, &a.field).cmp(&(&b.parent, &b.field)));
        found
    }

    fn to_many_in<'a>(
        collections: impl Iterator<Item = &'a Arc<UserCollection>>,
        name: &str,
    ) -> Vec<core_model::ToMany> {
        let mut found: Vec<core_model::ToMany> = collections
            .filter(|child| child.active)
            .flat_map(|child| {
                child.fields.iter().filter_map(move |field| {
                    let inverse = field.attributes.inverse_name.as_ref()?;
                    (field.active && field.reference_target.as_deref() == Some(name)).then(|| core_model::ToMany {
                        name: inverse.clone(),
                        child: child.name.clone(),
                        field: field.name.clone(),
                    })
                })
            })
            .collect();
        found.sort();
        found
    }

    /// Steps 5–8 of the include contract (spec p2/03): [`include::run`] over `plan` with this
    /// engine's statements in `tx`, the request's read snapshot.
    pub async fn include(
        &self,
        tx: &mut TenantTx<'_>,
        plan: &include::Plan,
        primary: &Collection,
        data: &[Record],
        max_resources: u64,
    ) -> Result<include::Included, EngineError> {
        let mut fetch = IncludeFetch {
            tx,
            sealed: include::SealedResources::new(),
        };
        let mut included = include::run(plan, primary, data, max_resources, &mut fetch).await?;
        included.sealed = fetch.sealed;
        Ok(included)
    }

    /// The records of `collection` with one of `ids` that `scope` admits, in one statement: an
    /// include's to-one level (kn-dev spec p8/40 R45). One that is missing is outside the scope or
    /// gone.
    pub async fn by_ids(
        &self,
        tx: &mut TenantTx<'_>,
        collection: &Collection,
        scope: &ReadScope,
        ids: &[Uuid],
    ) -> Result<Vec<Record>, EngineError> {
        let source = Source::of(tx, collection).map_err(|e| read_error(collection, e))?;
        let view = scope.view(collection);
        let select = sql::related(&source, &view, "id", ids, scope, None);
        let found = rows(tx, collection, &select)
            .await
            .map_err(|e| read_error(collection, e))?;
        decode(&view, &found)
    }

    /// The aggregate (spec p2/03 → Aggregate contract): one statement over every matching row,
    /// read through `scope`. More than `max_groups` groups is [`EngineError::AggregateTooLarge`].
    pub async fn aggregate(
        &self,
        tx: &mut TenantTx<'_>,
        collection: &Collection,
        query: &aggregate::AggregateQuery,
        scope: &ReadScope,
        max_groups: u64,
        avg_scale: u32,
    ) -> Result<Vec<aggregate::Group>, EngineError> {
        // Kn-dev spec p2/43 R7: too many buckets is refused before any row is read.
        let parameter = if query.bucket.is_some() {
            "timeBucket"
        } else {
            "groupBy"
        };
        if query.bucket.as_ref().is_some_and(|b| b.thresholds.is_none()) {
            return Err(EngineError::AggregateTooLarge {
                limit: max_groups,
                parameter,
            });
        }
        let source = Source::of(tx, collection).map_err(|e| read_error(collection, e))?;
        let select = aggregate::select(&source, collection, query, scope, max_groups);
        let found = rows(tx, collection, &select)
            .await
            .map_err(|e| read_error(collection, e))?;
        aggregate::groups(collection, query, &found, max_groups, avg_scale)
            .map_err(EngineError::internal)?
            .ok_or(EngineError::AggregateTooLarge {
                limit: max_groups,
                parameter,
            })
    }

    /// The id of `collection`'s `collections` row in the transaction's tenant (the aggregate's
    /// `collection` relationship).
    pub async fn collection_id(&self, tx: &mut TenantTx<'_>, collection: &Collection) -> Result<String, EngineError> {
        let collections = self
            .pipeline
            .registry()
            .get(core_model::kernel::COLLECTIONS)
            .ok_or_else(|| EngineError::internal("no collections collection"))?;
        let found = store::find_by(
            &mut Tx::Tenant(tx),
            collections,
            "name",
            &Value::String(collection.name().to_owned()),
        )
        .await
        .map_err(|e| match e {
            WriteError::Database(e) => read_error(collection, DbError::from(e)),
            WriteError::Db(e) => read_error(collection, e),
            other => EngineError::internal(other),
        })?;
        found
            .first()
            .and_then(|r| r.get("id"))
            .and_then(Value::as_str)
            .map(str::to_owned)
            .ok_or_else(|| EngineError::internal(format!("no collections row for {}", collection.name())))
    }

    /// C21: after the main statement, the definition the request ran on must still be current.
    pub async fn check_definition(&self, tx: &mut TenantTx<'_>, resolved: &Resolved) -> Result<(), EngineError> {
        let Some(definition) = resolved.definition else {
            return Ok(());
        };
        let version = definition::version(tx, definition.id)
            .await
            .map_err(|e| read_error(&resolved.collection, e))?;
        if version == Some(definition.version) {
            Ok(())
        } else {
            Err(EngineError::StaleDefinition(resolved.collection.name().to_owned()))
        }
    }

    /// A list (R8–R18): the count, then the page unless it starts past the count (R9). In a
    /// read snapshot both come from one snapshot (C30).
    pub async fn list(
        &self,
        tx: &mut TenantTx<'_>,
        collection: &Collection,
        query: &ListQuery,
        page: &Page,
    ) -> Result<Listed, EngineError> {
        let source = Source::of(tx, collection).map_err(|e| read_error(collection, e))?;
        let (text, values) = sql::build(&sql::count(&source, query));
        let total: i64 = QueryBuilder::<Postgres>::with_arguments(text, values)
            .build_query_scalar()
            .persistent(!unnamed(collection))
            .fetch_one(tx.conn())
            .await
            .map_err(|e| read_error(collection, DbError::from(e)))?;
        let total = u64::try_from(total).unwrap_or_default();
        if page.is_past(total) {
            return Ok(Listed {
                records: Vec::new(),
                sealed: Vec::new(),
                total,
            });
        }
        let found = rows(tx, collection, &sql::page(&source, collection, query, page))
            .await
            .map_err(|e| read_error(collection, e))?;
        let (records, sealed) = decode_sealed(collection, &found)?;
        Ok(Listed { records, sealed, total })
    }

    /// Whether a bound walk of `query` stopped at `query.hierarchy.max-depth` with readable rows
    /// beyond it (kn-dev spec p2/42 R14: `meta.truncated`). No walk: `false`, and no query runs.
    pub async fn truncated(
        &self,
        tx: &mut TenantTx<'_>,
        collection: &Collection,
        query: &ListQuery,
    ) -> Result<bool, EngineError> {
        let mut walks = crate::hierarchy::walks(&query.filters).peekable();
        if walks.peek().is_none() {
            return Ok(false);
        }
        let source = Source::of(tx, collection).map_err(|e| read_error(collection, e))?;
        for (walk, bound) in walks {
            let (text, values) = crate::hierarchy::build(&crate::hierarchy::truncated(&source, walk, bound));
            // Kn-dev spec p9/05 R3: the walk's probe is sent unnamed, as the list is.
            let beyond: bool = QueryBuilder::<Postgres>::with_arguments(text, values)
                .build_query_scalar()
                .persistent(!unnamed(collection))
                .fetch_one(tx.conn())
                .await
                .map_err(|e| read_error(collection, DbError::from(e)))?;
            if beyond {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// One page of `query` without a count (kn-dev spec p3/06 C9): one row more than the page
    /// holds is read and tells whether a later page has any.
    pub async fn list_ahead(
        &self,
        tx: &mut TenantTx<'_>,
        collection: &Collection,
        query: &ListQuery,
        page: &Page,
    ) -> Result<Ahead, EngineError> {
        let source = Source::of(tx, collection).map_err(|e| read_error(collection, e))?;
        let found = rows(tx, collection, &sql::page_ahead(&source, collection, query, page))
            .await
            .map_err(|e| read_error(collection, e))?;
        let (mut records, mut sealed) = decode_sealed(collection, &found)?;
        let size = usize::try_from(page.size).unwrap_or(usize::MAX);
        let more = records.len() > size;
        records.truncate(size);
        sealed.truncate(size);
        Ok(Ahead { records, sealed, more })
    }

    /// One cursor page of `query` (kn-dev spec ops/db-query-load C1–C4): no count; the page's
    /// records and the cursor after its last row when a next row may exist.
    pub async fn list_after(
        &self,
        tx: &mut TenantTx<'_>,
        collection: &Collection,
        query: &ListQuery,
        cursor: &crate::cursor::CursorOrder,
        after: Option<&crate::cursor::After>,
        size: u64,
    ) -> Result<CursorPage, EngineError> {
        use sqlx::Row as _;
        let source = Source::of(tx, collection).map_err(|e| read_error(collection, e))?;
        let select = sql::cursor_page(&source, collection, query, cursor, after, size);
        let (text, values) = sql::build(&select);
        let found = QueryBuilder::<Postgres>::with_arguments(text, values)
            .build()
            .persistent(!unnamed(collection))
            .fetch_all(tx.conn())
            .await
            .map_err(|e| read_error(collection, DbError::from(e)))?;
        let size = usize::try_from(size).unwrap_or(usize::MAX);
        let more = found.len() > size;
        let mut json = Vec::with_capacity(found.len().min(size));
        let mut created = Vec::with_capacity(found.len().min(size));
        for row in found.iter().take(size) {
            let decoded = |e: sqlx::Error| read_error(collection, DbError::from(e));
            json.push(row.try_get::<String, _>(0).map_err(decoded)?);
            created.push(if cursor.has_created_at() {
                Some(row.try_get::<String, _>(1).map_err(decoded)?)
            } else {
                None
            });
        }
        let (records, sealed) = decode_sealed(collection, &json)?;
        let next = if more {
            let last = records
                .last()
                .and_then(|r| r.get("id"))
                .and_then(Value::as_str)
                .and_then(|id| Uuid::parse_str(id).ok());
            match last {
                Some(id) => Some(crate::cursor::After {
                    created_at: created.pop().flatten(),
                    id,
                }),
                None => return Err(EngineError::internal("a cursor page's last row has no id")),
            }
        } else {
            None
        };
        Ok(CursorPage { records, sealed, next })
    }

    /// `GET` by id, or by display field (R5, R6), of a record `scope` admits: one outside it
    /// is not found.
    pub async fn get(
        &self,
        tx: &mut TenantTx<'_>,
        collection: &Collection,
        raw: &str,
        scope: &ReadScope,
    ) -> Result<Record, EngineError> {
        self.get_sealed(tx, collection, raw, scope)
            .await
            .map(|(record, _)| record)
    }

    /// [`Engine::get`], with the record's ciphertext for the response projection (spec p2/21
    /// Annex B).
    pub async fn get_sealed(
        &self,
        tx: &mut TenantTx<'_>,
        collection: &Collection,
        raw: &str,
        scope: &ReadScope,
    ) -> Result<(Record, Sealed), EngineError> {
        let source = Source::of(tx, collection).map_err(|e| read_error(collection, e))?;
        // Spec p2/24 R14: through the scope's view, a hidden display field matches nothing, so
        // a guessed value answers as a missing record, and no hidden column is selected.
        let view = scope.view(collection);
        let mut select = match get::lookup(&view, raw) {
            Lookup::Id(id) => sql::by_id(&source, &view, id),
            Lookup::DisplayField(field, value) => sql::by_field(&source, &view, &field, &value),
            // Kn-dev spec p10/09 R21: nothing to look the segment up by is a malformed id.
            Lookup::Nothing => {
                return Err(match collection.prefixes.stored(collection.name(), raw) {
                    Err(problem @ core_model::IdProblem::Wire { .. }) => bad_id(collection, raw, &problem),
                    _ => not_found(collection, raw),
                });
            }
            Lookup::BadId(problem) => return Err(bad_id(collection, raw, &problem)),
        };
        sql::narrow(&mut select, scope);
        let found = rows(tx, collection, &select)
            .await
            .map_err(|e| read_error(collection, e))?;
        let (records, sealed) = decode_sealed(&view, &found)?;
        records
            .into_iter()
            .zip(sealed)
            .next()
            .ok_or_else(|| not_found(collection, raw))
    }

    /// Whether the record `id` exists and `scope` admits it: the realtime re-read of an event
    /// the in-memory check cannot decide (spec p2/02 → The per-event check), the list path's
    /// statement with the id as one more condition.
    pub async fn readable(
        &self,
        tx: &mut TenantTx<'_>,
        collection: &Collection,
        scope: &ReadScope,
        id: Uuid,
    ) -> Result<bool, EngineError> {
        let source = Source::of(tx, collection).map_err(|e| read_error(collection, e))?;
        let Some(field) = crate::grammar::query_field(collection, "id") else {
            return Ok(false);
        };
        let mut filters = scope.conditions().to_vec();
        filters.push(crate::grammar::Condition::Compare {
            field,
            op: crate::operator::Operator::Eq,
            value: crate::grammar::Typed::Uuid(id),
        });
        let query = ListQuery {
            filters,
            ..ListQuery::default()
        };
        let (text, values) = sql::build(&sql::count(&source, &query));
        // Kn-dev spec p9/05 R3: unnamed, so no cached plan carries one binding's reach.
        let count: i64 = QueryBuilder::<Postgres>::with_arguments(text, values)
            .build_query_scalar()
            .persistent(!unnamed(collection))
            .fetch_one(tx.conn())
            .await
            .map_err(|e| read_error(collection, DbError::from(e)))?;
        Ok(count > 0)
    }

    /// The records of `ids` that exist and `scope` admits, each with the JSON text of `column`
    /// when one is given: search's labels and second check of every hit (spec p2/32 §9.4 step
    /// 6), the list path's statement with the ids as one more condition. Only `id` and `column`
    /// are read.
    pub async fn labels(
        &self,
        tx: &mut TenantTx<'_>,
        collection: &Collection,
        scope: &ReadScope,
        ids: &[Uuid],
        column: Option<&str>,
    ) -> Result<Vec<(Uuid, Option<String>)>, EngineError> {
        use sea_query::{Alias, Expr, ExprTrait as _, Func};
        use sqlx::Row as _;
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        let source = Source::of(tx, collection).map_err(|e| read_error(collection, e))?;
        let mut select = sql::filtered_by(&source, scope.conditions());
        let t = |name: &str| Expr::col((Alias::new(sql::T), Alias::new(name)));
        select.expr(t("id"));
        if let Some(column) = column {
            select.expr(Func::cast_as(
                Func::cust(Alias::new("to_jsonb")).arg(t(column)),
                Alias::new("text"),
            ));
        }
        select.and_where(t("id").is_in(ids.iter().copied()));
        let (text, values) = sql::build(&select);
        // Kn-dev spec p9/05 R3: search's and the metrics' label re-read, unnamed.
        let rows = QueryBuilder::<Postgres>::with_arguments(text, values)
            .build()
            .persistent(!unnamed(collection))
            .fetch_all(tx.conn())
            .await
            .map_err(|e| read_error(collection, DbError::from(e)))?;
        rows.iter()
            .map(|row| {
                let id: Uuid = row.try_get(0)?;
                let label = if column.is_some() { row.try_get(1)? } else { None };
                Ok((id, label))
            })
            .collect::<Result<_, sqlx::Error>>()
            .map_err(|e| read_error(collection, DbError::from(e)))
    }

    /// `POST` (R19).
    pub async fn create(
        &self,
        tx: &mut TenantTx<'_>,
        request: &Request<'_>,
        collection: &Collection,
        mut body: Record,
    ) -> Result<Written, EngineError> {
        // Before any clone (spec p2/21 Annex B, step 1).
        let protected = split(request, collection, &mut body);
        let sent = body.clone();
        let mut written = self
            .pipeline
            .create_with(&mut Tx::Tenant(tx), request, collection, body, protected, &[])
            .await
            .map_err(|e| write_error(collection, Write::Insert, &sent, None, e))?;
        written.record = served(collection, written.record);
        Ok(written)
    }

    /// [`Engine::create`] under a given id: a bundle's seed record (kn-dev spec p2/36 R17).
    pub async fn create_identified(
        &self,
        tx: &mut TenantTx<'_>,
        request: &Request<'_>,
        collection: &Collection,
        mut body: Record,
        id: Uuid,
    ) -> Result<Written, EngineError> {
        let protected = split(request, collection, &mut body);
        let sent = body.clone();
        let mut written = self
            .pipeline
            .create_identified(&mut Tx::Tenant(tx), request, collection, body, protected, id)
            .await
            .map_err(|e| write_error(collection, Write::Insert, &sent, None, e))?;
        written.record = served(collection, written.record);
        Ok(written)
    }

    /// `PATCH` and `PUT` (R4, R21): locks the record, checks it against `conditions`, the caller's
    /// row scope for `edit`, so a foreign row answers as a missing one whatever `if_match` says
    /// (spec p2/25 C4), then `if_match` (R30, C5), then runs the stages.
    #[allow(clippy::too_many_arguments)]
    pub async fn update(
        &self,
        tx: &mut TenantTx<'_>,
        request: &Request<'_>,
        collection: &Collection,
        raw: &str,
        mut body: Record,
        if_match: Option<&str>,
        conditions: &[Condition],
    ) -> Result<Written, EngineError> {
        let id = record_id(collection, raw)?;
        // Before any clone (spec p2/21 Annex B, step 1).
        let protected = split(request, collection, &mut body);
        let sent = body.clone();
        let precondition = |stored: &Record| scoped_etag(stored, conditions, if_match);
        let mut written = self
            .pipeline
            .update_if(
                &mut Tx::Tenant(tx),
                request,
                collection,
                id,
                body,
                protected,
                &precondition,
            )
            .await
            .map_err(|e| write_error(collection, Write::Update, &sent, Some(raw), e))?;
        written.record = served(collection, written.record);
        Ok(written)
    }

    /// Fires a transition on record `raw` (kn-dev spec p10/01 R14 to R17): the record's update
    /// through every stage with the transition as its one writer of the bound field, and the
    /// transition record. `if_match` and `conditions` are an update's.
    #[allow(clippy::too_many_arguments)]
    pub async fn transition(
        &self,
        tx: &mut TenantTx<'_>,
        request: &Request<'_>,
        collection: &Collection,
        raw: &str,
        firing: &core_metadata::lifecycles::Firing,
        if_match: Option<&str>,
        conditions: &[Condition],
    ) -> Result<core_metadata::lifecycles::Fired, EngineError> {
        let id = record_id(collection, raw)?;
        let precondition = |stored: &Record| scoped_etag(stored, conditions, if_match);
        let mut fired = core_metadata::lifecycles::fire(
            &self.pipeline,
            &mut Tx::Tenant(tx),
            request,
            collection,
            id,
            firing,
            false,
            &precondition,
        )
        .await
        .map_err(|e| write_error(collection, Write::Update, &firing.fields, Some(raw), e))?;
        fired.written.record = served(collection, fired.written.record);
        Ok(fired)
    }

    /// The guards of `collection`'s lifecycles on the stored `record` (kn-dev spec p10/01 R19):
    /// each `(lifecycle, transition)` to whether it holds, a failing evaluation counting false.
    pub async fn transition_guards(
        &self,
        tenant: kn_db::TenantId,
        collection: &Collection,
        record: &Record,
    ) -> Result<std::collections::BTreeMap<(String, String), bool>, EngineError> {
        self.pipeline
            .guards(collection, Some(tenant), record)
            .await
            .map_err(|e| write_error(collection, Write::Update, &Record::new(), None, e))
    }

    /// The admission of a `PATCH` of `raw` with no body and no write: what [`Engine::update`]
    /// runs before its stages (the locked record, in `conditions` or a missing one, then the
    /// caller's admission and stage 1a; `Pipeline::admit_update`). The stored record.
    pub async fn admit_update(
        &self,
        tx: &mut TenantTx<'_>,
        request: &Request<'_>,
        collection: &Collection,
        raw: &str,
        conditions: &[Condition],
    ) -> Result<Record, EngineError> {
        let id = record_id(collection, raw)?;
        let precondition = |stored: &Record| scoped_etag(stored, conditions, None);
        self.pipeline
            .admit_update(&mut Tx::Tenant(tx), request, collection, id, &precondition)
            .await
            .map_err(|e| write_error(collection, Write::Update, &Record::new(), Some(raw), e))
    }

    /// Spec p2/30 → Read, step 2: the live row through `scope`. Outside a narrowed scope a
    /// foreign, a deleted and a never-existing id are one `404`, reached before any query of
    /// versions, so they cost the same statements (C9). An all-row reader goes on to a deleted
    /// record's versions, if it has any.
    pub async fn history_record(
        &self,
        tx: &mut TenantTx<'_>,
        collection: &Collection,
        collection_id: Uuid,
        raw: &str,
        scope: &ReadScope,
    ) -> Result<HistoryRecord, EngineError> {
        let id = record_id(collection, raw)?;
        if self.readable(tx, collection, scope, id).await? {
            return Ok(HistoryRecord::Live);
        }
        if !scope.is_all() {
            return Err(not_found(collection, raw));
        }
        let found = data::exists(&mut Tx::Tenant(tx), collection_id, id)
            .await
            .map_err(|e| history_error(collection, raw, None, e))?;
        if found {
            Ok(HistoryRecord::Deleted)
        } else {
            Err(not_found(collection, raw))
        }
    }

    /// `GET …/_history` (spec p1/03 → History contract; spec p2/30 → Read): one page of the
    /// record's versions, newest first, readable after the record is deleted. A user
    /// collection's live, readable row with none has an empty history, tracked or not; any other
    /// collection's record without versions is `404`.
    pub async fn history(
        &self,
        tx: &mut TenantTx<'_>,
        collection: &Collection,
        raw: &str,
        page: &Page,
        scope: &ReadScope,
    ) -> Result<VersionPage, EngineError> {
        let id = record_id(collection, raw)?;
        let Some(identity) = data::identity(collection) else {
            self.unowned(tx, collection, raw, id).await?;
            let (versions, total) = history::list(&mut Tx::Tenant(tx), collection, id, window(page), &Scoped(scope))
                .await
                .map_err(|e| history_error(collection, raw, None, e))?;
            return Ok(VersionPage { versions, total });
        };
        self.history_record(tx, collection, identity.id, raw, scope).await?;
        let (mut versions, total) = data::list(&mut Tx::Tenant(tx), identity.id, id, window(page))
            .await
            .map_err(|e| history_error(collection, raw, None, e))?;
        let admits = |name: &str| scope.admits_field(name);
        for version in &mut versions {
            data::project(collection, &admits, version);
            scope.omit_denied(&mut version.snapshot);
        }
        Ok(VersionPage { versions, total })
    }

    /// The history of a `sharing` collection is its shared rows' (kn-dev spec p11/02 R23): while a
    /// person owns a row, its versions answer as a missing record, to them too. The access stage
    /// cannot say it, since a history read names no row's owner.
    async fn unowned(
        &self,
        tx: &mut TenantTx<'_>,
        collection: &Collection,
        raw: &str,
        id: Uuid,
    ) -> Result<(), EngineError> {
        if collection.sharing.is_none() {
            return Ok(());
        }
        let row = store::find(&mut Tx::Tenant(tx), collection, id, false)
            .await
            .map_err(|e| history_error(collection, raw, None, e))?;
        match row {
            Some(row) if core_metadata::personal::is_personal(collection, &row) => Err(not_found(collection, raw)),
            _ => Ok(()),
        }
    }

    /// `GET /api/{collection}/_history` (spec p2/30 C15): one page of a user collection's
    /// versions, for an all-row reader; its caller refuses a narrowed scope. Without `updatedAt`
    /// or `createdAt` readable, the order does not follow the time either.
    pub async fn collection_history(
        &self,
        tx: &mut TenantTx<'_>,
        collection: &Collection,
        filter: &data::Filter,
        page: &Page,
        scope: &ReadScope,
    ) -> Result<VersionPage, EngineError> {
        let Some(identity) = data::identity(collection) else {
            return Err(not_found(collection, "_history"));
        };
        let by_time = scope.admits_field("updatedAt") && scope.admits_field("createdAt");
        let (mut versions, total) =
            data::list_collection(&mut Tx::Tenant(tx), identity.id, filter, by_time, window(page))
                .await
                .map_err(|e| history_error(collection, "_history", None, e))?;
        let admits = |name: &str| scope.admits_field(name);
        for version in &mut versions {
            data::project(collection, &admits, version);
            scope.omit_denied(&mut version.snapshot);
        }
        Ok(VersionPage { versions, total })
    }

    /// `GET …/_history/{version}`.
    pub async fn version(
        &self,
        tx: &mut TenantTx<'_>,
        collection: &Collection,
        raw: &str,
        version: i64,
        scope: &ReadScope,
    ) -> Result<Version, EngineError> {
        let id = record_id(collection, raw)?;
        let Some(identity) = data::identity(collection) else {
            self.unowned(tx, collection, raw, id).await?;
            return history::get(&mut Tx::Tenant(tx), collection, id, version, &Scoped(scope))
                .await
                .map_err(|e| history_error(collection, raw, Some(version), e));
        };
        self.history_record(tx, collection, identity.id, raw, scope).await?;
        self.data_version(tx, collection, identity.id, raw, version, scope)
            .await
    }

    /// Version `number` of a record [`Engine::history_record`] admitted, projected.
    async fn data_version(
        &self,
        tx: &mut TenantTx<'_>,
        collection: &Collection,
        collection_id: Uuid,
        raw: &str,
        number: i64,
        scope: &ReadScope,
    ) -> Result<Version, EngineError> {
        let id = record_id(collection, raw)?;
        let mut version = data::get(&mut Tx::Tenant(tx), collection_id, id, number)
            .await
            .map_err(|e| history_error(collection, raw, Some(number), e))?
            .ok_or_else(|| history_error(collection, raw, Some(number), WriteError::NotFound))?;
        data::project(collection, &|name| scope.admits_field(name), &mut version);
        scope.omit_denied(&mut version.snapshot);
        Ok(version)
    }

    /// `_diff` of a user collection (spec p2/30 → Read, step 5): both sides projected, then
    /// compared. `current` is the ordinary scoped read through the same snapshot builder.
    async fn data_diff(
        &self,
        tx: &mut TenantTx<'_>,
        collection: &Collection,
        collection_id: Uuid,
        raw: &str,
        (from, to): (i64, DiffTarget),
        scope: &ReadScope,
    ) -> Result<Vec<Change>, EngineError> {
        let record = self.history_record(tx, collection, collection_id, raw, scope).await?;
        let from = self
            .data_version(tx, collection, collection_id, raw, from, scope)
            .await?;
        let to = match to {
            DiffTarget::Version(n) => {
                self.data_version(tx, collection, collection_id, raw, n, scope)
                    .await?
                    .snapshot
            }
            DiffTarget::Current if record == HistoryRecord::Deleted => return Err(not_found(collection, raw)),
            DiffTarget::Current => {
                let row = self.get(tx, collection, raw, scope).await?;
                {
                    let mut snapshot = data::project_snapshot(
                        collection,
                        &|name| scope.admits_field(name),
                        data::snapshot(collection, &row),
                    );
                    scope.omit_denied(&mut snapshot);
                    snapshot
                }
            }
        };
        Ok(data::diff(collection, &from.snapshot, &to))
    }

    /// `GET …/_diff?from=…&to=…`: the tracked attributes that differ, in field order. A missing
    /// version names itself; `to=current` of a deleted record is the record's `404`.
    pub async fn diff(
        &self,
        tx: &mut TenantTx<'_>,
        collection: &Collection,
        raw: &str,
        from: i64,
        to: DiffTarget,
        scope: &ReadScope,
    ) -> Result<Vec<Change>, EngineError> {
        if let Some(identity) = data::identity(collection) {
            return self
                .data_diff(tx, collection, identity.id, raw, (from, to), scope)
                .await;
        }
        self.version(tx, collection, raw, from, scope).await?;
        let to = match to {
            DiffTarget::Version(n) => {
                self.version(tx, collection, raw, n, scope).await?;
                Some(n)
            }
            DiffTarget::Current => None,
        };
        let id = record_id(collection, raw)?;
        history::diff(&mut Tx::Tenant(tx), collection, id, from, to, &Scoped(scope))
            .await
            .map_err(|e| history_error(collection, raw, None, e))
    }

    /// `POST …/_revert`: writes version `version`'s snapshot as an ordinary update, as the
    /// caller (the pipeline's `revert`). Reverting to the current state writes nothing; a
    /// deleted record is `404` (no undelete, spec p1/03 Q12).
    pub async fn revert(
        &self,
        tx: &mut TenantTx<'_>,
        request: &Request<'_>,
        collection: &Collection,
        raw: &str,
        version: i64,
        scope: &ReadScope,
    ) -> Result<Written, EngineError> {
        let target = self.version(tx, collection, raw, version, scope).await?;
        let sent = history::revert_body(collection, &target.snapshot);
        let id = record_id(collection, raw)?;
        let mut written = self
            .pipeline
            .revert_snapshot(
                &mut Tx::Tenant(tx),
                request,
                collection,
                id,
                &target.snapshot,
                &|record| scoped_etag(record, scope.conditions(), None),
            )
            .await
            .map_err(|e| write_error(collection, Write::Update, &sent, Some(raw), e))?;
        written.record = served(collection, written.record);
        Ok(written)
    }

    /// `DELETE` (R22; `confirmed` is `?confirmDestructive=true` for a delete guard): locks the record and
    /// checks `if_match` (R30), then deletes what a
    /// `MASTER_DETAIL` cascade deletes with it and clears the `LOOKUP`s to every deleted
    /// record, each through the pipeline (C22), at most `cascade_max` records.
    pub async fn delete(
        &self,
        tx: &mut TenantTx<'_>,
        request: &Request<'_>,
        collection: &Collection,
        raw: &str,
        options: DeleteOptions<'_>,
    ) -> Result<Written, EngineError> {
        let DeleteOptions {
            if_match,
            confirmed,
            cascade_max,
            conditions,
        } = options;
        let id = record_id(collection, raw)?;
        let none = Record::new();
        // Kn-dev spec p9/03 R27: an ancestor's record is read-only, answered before the lock.
        core_metadata::placement::writable(&mut Tx::Tenant(tx), collection, id)
            .await
            .map_err(|e| write_error(collection, Write::Delete, &none, Some(raw), e))?;
        // Kn-dev spec ops/tenant-provisioning A5: the lock finds only the tenant's own rows.
        core_metadata::shared_rows::take_copy(&mut Tx::Tenant(tx), collection, id)
            .await
            .map_err(|e| write_error(collection, Write::Delete, &none, Some(raw), e))?;
        let stored = core_metadata::pipeline::locked(&mut Tx::Tenant(tx), collection, id)
            .await
            .map_err(|e| write_error(collection, Write::Delete, &none, Some(raw), e))?
            .ok_or_else(|| not_found(collection, raw))?;
        // Before `If-Match` and the cascade: neither `412` nor `CASCADE_TOO_LARGE` may answer for
        // a row outside the caller's scope (spec p2/25 C4).
        scoped_etag(&stored, conditions, if_match)
            .map_err(|e| write_error(collection, Write::Delete, &none, Some(raw), e))?;
        // A member is served as `resolve` serves it: the same bundle's to-many relationships
        // and stamp, which the cascade authority compares with the bundle's own entry.
        let authorized = self
            .authorized_metadata
            .as_ref()
            .map(|source| {
                source
                    .snapshot(tx.tenant())
                    .ok_or_else(|| EngineError::Busy("authorization snapshot unavailable".into()))
            })
            .transpose()?;
        let tenant = tx.tenant();
        let member_served = |member: &mut Collection| {
            member.to_many = match &authorized {
                Some(snapshot) => snapshot.to_many(member.name()),
                None => self.to_many(tenant, member.name()),
            };
            member.authorization_version = authorized.as_ref().map(|snapshot| snapshot.version);
        };
        let mut pending = cascade::run(
            &self.pipeline,
            self.cascade.as_deref(),
            tx,
            request,
            collection,
            id,
            cascade_max,
            &member_served,
        )
        .await?;
        let precondition = |stored: &Record| scoped_etag(stored, conditions, if_match);
        let mut written = self
            .pipeline
            .delete_if(&mut Tx::Tenant(tx), request, collection, id, confirmed, &precondition)
            .await
            .map_err(|e| write_error(collection, Write::Delete, &none, Some(raw), e))?;
        pending.append(&mut written.pending);
        written.pending = pending;
        written.record = served(collection, written.record);
        Ok(written)
    }
}

/// The row scope, then `If-Match`, in that order (spec p2/25 C4).
fn scoped_etag(stored: &Record, conditions: &[Condition], if_match: Option<&str>) -> Result<(), WriteError> {
    if !crate::scope::in_scope(stored, conditions) {
        return Err(WriteError::NotFound);
    }
    match_etag(stored, if_match)
}

/// R30: an `If-Match` that is absent, blank or `*` checks nothing; any other value must be the
/// stored record's ETag.
fn match_etag(stored: &Record, if_match: Option<&str>) -> Result<(), WriteError> {
    let Some(expected) = if_match.map(str::trim).filter(|v| !v.is_empty() && *v != "*") else {
        return Ok(());
    };
    if etag(stored).as_deref() == Some(expected) {
        Ok(())
    } else {
        Err(WriteError::Conflict {
            code: "STALE_WRITE",
            detail: STALE_WRITE.to_owned(),
            meta: Map::new(),
        })
    }
}

/// The served names of a sparse fieldset (spec p2/40 rule 9, A5): exactly the named fields
/// (`type` and `id` stay in every resource); `None` keeps everything.
pub fn keep(fields: Option<&BTreeSet<String>>, name: &str) -> bool {
    fields.is_none_or(|f| f.contains(name))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use serde_json::json;

    use super::*;

    /// R30: absent, blank and `*` pass; the current ETag passes; anything else is `STALE_WRITE`.
    #[test]
    fn if_match_rules() {
        let mut record = Record::new();
        record.insert("updatedAt".into(), json!("2026-03-01T10:00:00.123456Z"));
        let current = etag(&record).unwrap();
        for value in [None, Some(""), Some("  "), Some("*"), Some(current.as_str())] {
            assert!(match_etag(&record, value).is_ok(), "{value:?}");
        }
        let stale = match_etag(&record, Some("\"x\"")).unwrap_err();
        assert!(matches!(
            stale,
            WriteError::Conflict {
                code: "STALE_WRITE",
                ..
            }
        ));
    }
}
