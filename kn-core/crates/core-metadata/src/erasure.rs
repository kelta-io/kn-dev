//! Erasure, retention and legal hold (kn-dev spec p10/08): the pure parts of the erasure operation
//! (a field's effective action, the anonymizing body, the erasure set's walk) and the pieces the
//! write pipeline and the jobs share (the hold check, the history and search removal).
//!
//! A security path (`.github/security-paths.yaml`): it decides what is destroyed for good and what
//! is protected from it. There is no hold cache or registry (rule 3): the hold check reads the
//! `legal_hold` rows through the transaction, so a hold is in force from its commit on every pod.

use std::collections::{BTreeMap, BTreeSet};

use core_formula::{CompiledFormula, Environment};
use core_model::{Collection, ErasureAction, Field, Origin};
use sea_query::{Alias, Expr, ExprTrait as _, Order, PostgresQueryBuilder, Query};
use sea_query_sqlx::SqlxBinder as _;
use serde_json::{Map, Value};
use sqlx::{Postgres, QueryBuilder, Row as _};
use uuid::Uuid;

use crate::error::WriteError;
use crate::formulas::{CollectionFormulas, FormulaOptions};
use crate::store::{Record, Tx, on_conn};

/// `409`: a held record is deleted, or updated while its hold freezes updates (R31, R32).
pub const RECORD_ON_HOLD: &str = "RECORD_ON_HOLD";
/// `409`: an update sets a field an erasure cleared (R37).
pub const RECORD_ERASED: &str = "RECORD_ERASED";
/// The permission that places holds and may write a frozen record (R29, R32).
pub const MANAGE_LEGAL_HOLDS: &str = "MANAGE_LEGAL_HOLDS";
/// The setting of the upward walk's depth (R30).
pub const HOLD_MAX_DEPTH: &str = "legal-hold.max-depth";
/// The default of [`HOLD_MAX_DEPTH`].
pub const DEFAULT_HOLD_DEPTH: u64 = 5;

/// The system fields no erasure touches (R3), besides the audit fields.
const UNTOUCHED: [&str; 4] = [
    "id",
    "tenantId",
    core_model::tree::ORG_NODE_FIELD,
    core_model::tree::ERASED_AT_FIELD,
];

/// What an erasure does to `field` (R1, R2): its `erasureAction`, else `clear` for a classified
/// field and `keep` for any other. A `secret` is always cleared.
pub fn effective_action(field: &Field) -> ErasureAction {
    if field.spec.classification == Some(core_model::Classification::Secret) {
        return ErasureAction::Clear;
    }
    match field.spec.erasure_action {
        Some(action) => action,
        None if field.spec.classification.is_some() => ErasureAction::Clear,
        None => ErasureAction::Keep,
    }
}

/// The `fields` write checks of R1-R3 over the stored row `after`: `erasureReplacement` only with
/// `replace` and only on a string-storage type (`400 VALIDATION_FAILED` at it), `keep` never on a
/// `secret` (`400` at `erasureAction`), and a `required` field whose effective action is `clear`
/// without a replacement is `400 ERASURE_REQUIRED_FIELD` at `erasureAction` (`meta.field`).
pub fn field_problems(entry: Option<&core_catalogs::FieldTypeEntry>, after: &Record) -> Vec<crate::error::FieldError> {
    use crate::definitions::{flag, invalid, text};
    use crate::error::FieldError;
    let class = text(after, "classification").and_then(core_model::Classification::parse);
    let action = text(after, "erasureAction");
    let replacement = text(after, "erasureReplacement");
    let mut errors = Vec::new();
    if let Some(action) = action
        && !matches!(action, "clear" | "replace" | "keep")
    {
        errors.push(invalid("erasureAction", "erasureAction is clear, replace or keep"));
        return errors;
    }
    if replacement.is_some() && action != Some("replace") {
        errors.push(invalid(
            "erasureReplacement",
            "erasureReplacement needs erasureAction replace",
        ));
    }
    if action == Some("replace") {
        let stringy = entry.is_none_or(|e| {
            matches!(
                e.storage_type,
                Some(core_catalogs::StorageType::String | core_catalogs::StorageType::Text)
            ) && !e.config().many
        });
        match replacement {
            _ if !stringy => errors.push(invalid(
                "erasureAction",
                "replace is allowed on a string or text field only",
            )),
            None | Some("") => errors.push(invalid("erasureReplacement", "replace needs an erasureReplacement")),
            Some(r) if r.chars().count() > 200 => {
                errors.push(invalid(
                    "erasureReplacement",
                    "erasureReplacement is at most 200 characters",
                ));
            }
            Some(r) => {
                let sample = r.replace("{id}", &Uuid::nil().to_string());
                if let Some(max) = after.get("maxLength").and_then(Value::as_u64)
                    && sample.chars().count() as u64 > max
                {
                    errors.push(invalid(
                        "erasureReplacement",
                        "erasureReplacement is longer than the field's maxLength",
                    ));
                }
            }
        }
    }
    let secret = class == Some(core_model::Classification::Secret);
    if secret && action == Some("keep") {
        errors.push(invalid(
            "erasureAction",
            "A secret field is always cleared; it cannot be kept",
        ));
    }
    // R3: a `replace` is the replacement a required field needs, a secret's included (R2 refuses
    // only `keep` on a secret).
    let clears =
        action != Some("replace") && (secret || action == Some("clear") || (action.is_none() && class.is_some()));
    if clears && flag(after, "required") {
        let mut error = FieldError::new(
            "erasureAction",
            "ERASURE_REQUIRED_FIELD",
            "A required field cannot be cleared by an erasure: choose erasureAction replace, or drop required",
        );
        if let Some(name) = text(after, "name") {
            error.meta.insert("field".into(), Value::String(name.to_owned()));
        }
        errors.push(error);
    }
    errors
}

/// Whether an erasure may touch `field` at all: a stored value of the collection's own, never an
/// audit stamp, the id, the node, `erasedAt`, a companion (cleared with its parent) or a value the
/// platform computes (R3).
fn touchable(field: &Field) -> bool {
    !field.audit
        && field.companion_of.is_none()
        && !UNTOUCHED.contains(&field.name())
        && !field.entry.computed
        && field.spec.formula.is_none()
        && field.spec.rollup.is_none()
        && field.spec.auto_number.is_none()
}

/// The settings a [`surfaces`] report names as bounding a surface that keeps data (R26, R39).
pub const RETAINED_BY: [&str; 4] = [
    "flows.log-retention.max-age-days",
    "notify.log-retention.max-age-days",
    "documents.retention.max-age-days",
    "events.stream.kelta-records.max-age-ms",
];

/// The report's `surfaces` for a run (R26, R39): what the platform erased, what it only announced
/// and what a retention setting still bounds. Names and settings, never a value.
pub fn surfaces(mode: Mode, attachments_go: bool, user_subject: bool) -> Value {
    let erased = |note: &str| serde_json::json!({"state": "erased", "note": note});
    let announced = |note: &str| serde_json::json!({"state": "announced", "note": note});
    let retained = |by: &str| serde_json::json!({"state": "retained", "retainedBy": by});
    serde_json::json!({
        "record": erased(match mode {
            Mode::Anonymize => "personal fields cleared or replaced",
            Mode::Delete => "rows deleted",
        }),
        "history": erased("erased fields removed from every version"),
        "search": erased("documents, retries and coverage removed"),
        "files": if attachments_go { announced("kn-files deletes the attachments") } else {
            serde_json::json!({"state": "retained", "retainedBy": "request attachments keep"}) },
        "events": retained("events.stream.kelta-records.max-age-ms"),
        "modules": announced("records.erased published for a module's own store"),
        "audit": if user_subject { erased("personal members redacted to their commitments") } else {
            serde_json::json!({"state": "retained", "retainedBy": "ids and field names only"}) },
        "emailLog": retained("notify.log-retention.max-age-days"),
        "flowRuns": retained("flows.log-retention.max-age-days"),
        "generatedDocuments": retained("documents.retention.max-age-days"),
        "exports": retained("documents.retention.max-age-days"),
    })
}

/// The text a `replace` writes for record `id` (R2): `{id}` is the record id.
pub fn replacement(field: &Field, id: Uuid) -> Option<String> {
    field
        .spec
        .erasure_replacement
        .as_ref()
        .map(|r| r.replace("{id}", &id.to_string()))
}

/// One field an anonymizing write sets.
#[derive(Clone, Debug, PartialEq)]
pub struct Erased {
    /// The field's name.
    pub name: String,
    /// The field's id in history, for a user collection.
    pub id: Option<Uuid>,
    /// `clear` or `replace`.
    pub action: ErasureAction,
}

/// The fields an erasure of a record of `collection` changes: every touchable field whose effective
/// action is not `keep`, in field order.
pub fn erased_fields(collection: &Collection) -> Vec<Erased> {
    collection
        .fields
        .iter()
        .filter(|f| touchable(f))
        .filter_map(|f| match effective_action(f) {
            ErasureAction::Keep => None,
            action => Some(Erased {
                name: f.name().to_owned(),
                id: f.id,
                action,
            }),
        })
        .collect()
}

/// The body of the anonymizing write (R12): each erased field `null` or its replacement, each
/// companion `null`, and `erasedAt` at `now`. A `replace` with no replacement text clears.
pub fn anonymize_body(collection: &Collection, id: Uuid, now: &str) -> Record {
    let mut body = Map::new();
    for erased in erased_fields(collection) {
        let Some(field) = collection.field(&erased.name) else {
            continue;
        };
        let value = match erased.action {
            ErasureAction::Replace => replacement(field, id).map_or(Value::Null, Value::String),
            _ => Value::Null,
        };
        body.insert(erased.name.clone(), value);
        for companion in collection
            .fields
            .iter()
            .filter(|c| c.companion_of.as_deref() == Some(&erased.name))
        {
            body.insert(companion.name().to_owned(), Value::Null);
        }
    }
    body.insert(
        core_model::tree::ERASED_AT_FIELD.to_owned(),
        Value::String(now.to_owned()),
    );
    body
}

/// The fields of an update `body` an erasure cleared or replaced on `before`, which the update sets
/// to anything but its current value (R37). Empty when the record is not erased.
pub fn refused_on_erased(collection: &Collection, before: &Record, body: &Record) -> Vec<String> {
    if before.get(core_model::tree::ERASED_AT_FIELD).is_none_or(Value::is_null) {
        return Vec::new();
    }
    erased_fields(collection)
        .into_iter()
        .filter(|f| body.get(&f.name).is_some_and(|v| before.get(&f.name) != Some(v)))
        .map(|f| f.name)
        .collect()
}

/// One active legal hold, as the check reads it (R28).
#[derive(Clone, Debug)]
pub struct Hold {
    /// `name`.
    pub name: String,
    /// What it holds.
    pub scope: HoldScope,
    /// `freezeUpdates`.
    pub freeze: bool,
}

/// What a hold holds (R28, R30).
#[derive(Clone, Debug)]
pub enum HoldScope {
    /// One record and what references it.
    Subject {
        /// Its collection's name.
        collection: String,
        /// Its id.
        id: Uuid,
    },
    /// A collection's records, those where `condition` is true when it has one.
    Collection {
        /// The collection's name.
        collection: String,
        /// The boolean formula over the collection's fields.
        condition: Option<String>,
    },
}

const ACTIVE_HOLDS: &str = "SELECT name, scope_type, subject_collection, subject_id, collection, condition, freeze_updates \
     FROM legal_hold WHERE tenant_id = $1 AND status = 'ACTIVE' AND (expires_at IS NULL OR expires_at > now()) \
     ORDER BY placed_at, id";

/// The tenant's active holds (R30): one probe through the transaction, no cache.
pub async fn active_holds(tx: &mut Tx<'_, '_>) -> Result<Vec<Hold>, WriteError> {
    use sqlx::Row as _;
    let Some(tenant) = tx.tenant() else {
        return Ok(Vec::new());
    };
    let query = sqlx::query(ACTIVE_HOLDS).bind(tenant.as_uuid());
    let rows = on_conn!(tx, |conn| query.fetch_all(conn).await)?;
    let mut holds = Vec::with_capacity(rows.len());
    for row in rows {
        let name: String = row.try_get(0)?;
        let scope_type: String = row.try_get(1)?;
        let scope = if scope_type == "subject" {
            let collection: Option<String> = row.try_get(2)?;
            let id: Option<String> = row.try_get(3)?;
            match (collection, id.and_then(|i| i.parse::<Uuid>().ok())) {
                (Some(collection), Some(id)) => HoldScope::Subject { collection, id },
                _ => continue,
            }
        } else {
            let Some(collection): Option<String> = row.try_get(4)? else {
                continue;
            };
            HoldScope::Collection {
                collection,
                condition: row.try_get::<Option<String>, _>(5)?.filter(|c| !c.trim().is_empty()),
            }
        };
        holds.push(Hold {
            name,
            scope,
            freeze: row.try_get(6)?,
        });
    }
    Ok(holds)
}

/// One reference field of a user collection: `child.column` holds the id of a `parent` record.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Edge {
    /// The collection that holds the reference.
    pub child: String,
    /// Its column.
    pub column: String,
    /// The field's name.
    pub field: String,
    /// The collection it points at.
    pub parent: String,
    /// `MASTER_DETAIL`, else a lookup.
    pub master_detail: bool,
}

const EDGES: &str = "SELECT c.name, coalesce(f.column_name, ''), f.name, f.reference_target, f.type = 'MASTER_DETAIL' \
     FROM field f JOIN collection c ON c.tenant_id = f.tenant_id AND c.id = f.collection_id \
     WHERE f.tenant_id = $1 AND c.system_collection IS NOT TRUE AND coalesce(f.active, true) \
       AND f.type IN ('LOOKUP', 'MASTER_DETAIL') AND f.reference_target IS NOT NULL \
     ORDER BY c.name, f.name";

/// Every reference field of the tenant's user collections: the graph both the upward hold walk and
/// the downward erasure set follow.
pub async fn edges(tx: &mut Tx<'_, '_>) -> Result<Vec<Edge>, WriteError> {
    use sqlx::Row as _;
    let Some(tenant) = tx.tenant() else {
        return Ok(Vec::new());
    };
    let query = sqlx::query(EDGES).bind(tenant.as_uuid());
    let rows = on_conn!(tx, |conn| query.fetch_all(conn).await)?;
    rows.iter()
        .map(|row| {
            Ok(Edge {
                child: row.try_get(0)?,
                column: row.try_get(1)?,
                field: row.try_get(2)?,
                parent: row.try_get(3)?,
                master_detail: row.try_get(4)?,
            })
        })
        .collect::<Result<_, sqlx::Error>>()
        .map_err(Into::into)
}

/// The ids `column` of record `id` of `collection` holds, as the one parent id it names.
async fn parent_of(tx: &mut Tx<'_, '_>, collection: &str, column: &str, id: Uuid) -> Result<Option<Uuid>, WriteError> {
    let Some(tenant) = tx.tenant() else { return Ok(None) };
    let Tx::Tenant(inner) = tx else { return Ok(None) };
    let table = inner
        .user_table(collection)
        .map_err(|e| WriteError::Internal(e.to_string()))?;
    let mut select = Query::select();
    select
        .column(Alias::new(column))
        .from(table.table_ref())
        .and_where(Expr::col(Alias::new("tenant_id")).eq(tenant.as_uuid()))
        .and_where(Expr::col(Alias::new("id")).eq(id));
    let (text, values) = select.build_sqlx(PostgresQueryBuilder);
    let row = QueryBuilder::<Postgres>::with_arguments(text, values)
        .build()
        .fetch_optional(inner.conn())
        .await
        .map_err(|e| WriteError::Internal(e.to_string()))?;
    Ok(row.and_then(|row| row.try_get::<Option<Uuid>, _>(0).ok().flatten()))
}

/// Whether a subject hold on `subject` holds `(collection, id)`: the record is the subject, or
/// reaches it following reference fields upward, a child to its parent, to `depth` (R30).
async fn reaches(
    tx: &mut Tx<'_, '_>,
    edges: &[Edge],
    collection: &str,
    id: Uuid,
    subjects: &BTreeSet<(String, Uuid)>,
    depth: u64,
) -> Result<Option<(String, Uuid)>, WriteError> {
    let mut frontier = vec![(collection.to_owned(), id)];
    let mut seen: BTreeSet<(String, Uuid)> = BTreeSet::new();
    for _ in 0..=depth {
        let mut next = Vec::new();
        for node in frontier {
            if !seen.insert(node.clone()) {
                continue;
            }
            if subjects.contains(&node) {
                return Ok(Some(node));
            }
            for edge in edges.iter().filter(|e| e.child == node.0) {
                if let Some(parent) = parent_of(tx, &edge.child, &edge.column, node.1).await? {
                    next.push((edge.parent.clone(), parent));
                }
            }
        }
        if next.is_empty() {
            break;
        }
        frontier = next;
    }
    Ok(None)
}

/// The first active hold that holds `record` of `collection` (R30), or none. A system collection's
/// records are never held. `settings` evaluates a collection hold's condition and bounds the walk.
pub async fn matching(
    tx: &mut Tx<'_, '_>,
    collection: &Collection,
    record: &Record,
    settings: &kn_settings::Settings,
) -> Result<Option<Hold>, WriteError> {
    if collection.origin != Origin::User {
        return Ok(None);
    }
    let holds = active_holds(tx).await?;
    if holds.is_empty() {
        return Ok(None);
    }
    let id = record
        .get("id")
        .and_then(Value::as_str)
        .and_then(|i| i.parse::<Uuid>().ok());
    // A collection hold, with or without a condition.
    for hold in &holds {
        let HoldScope::Collection {
            collection: held,
            condition,
        } = &hold.scope
        else {
            continue;
        };
        if held != collection.name() {
            continue;
        }
        match condition {
            None => return Ok(Some(hold.clone())),
            Some(condition) => {
                let options = FormulaOptions::resolve(settings, tx.tenant()).await?;
                if condition_true(collection, record, condition, &options)? {
                    return Ok(Some(hold.clone()));
                }
            }
        }
    }
    // A subject hold: the record, or what it references upward.
    let subjects: BTreeMap<(String, Uuid), &Hold> = holds
        .iter()
        .filter_map(|h| match &h.scope {
            HoldScope::Subject { collection, id } => Some(((collection.clone(), *id), h)),
            HoldScope::Collection { .. } => None,
        })
        .collect();
    if subjects.is_empty() {
        return Ok(None);
    }
    let Some(id) = id else { return Ok(None) };
    let keys: BTreeSet<(String, Uuid)> = subjects.keys().cloned().collect();
    let max_depth = match tx.tenant() {
        Some(tenant) => settings.tenant(tenant).await.map_or(DEFAULT_HOLD_DEPTH, |view| {
            view.u64_or(HOLD_MAX_DEPTH, DEFAULT_HOLD_DEPTH)
        }),
        None => DEFAULT_HOLD_DEPTH,
    };
    let graph = edges(tx).await?;
    Ok(reaches(tx, &graph, collection.name(), id, &keys, max_depth)
        .await?
        .and_then(|key| subjects.get(&key).map(|h| (*h).clone())))
}

/// What the active holds hold, as the history retention job needs it (R33).
#[derive(Clone, Debug, Default)]
pub struct HeldSet {
    /// The collections a collection hold names (with or without a condition: history keeps the
    /// whole collection, which preserves more than the hold requires and never less).
    pub collections: Vec<String>,
    /// The subjects of the subject holds and every record below them, to `legal-hold.max-depth`
    /// over every reference field.
    pub records: Vec<Uuid>,
}

/// The most records one subject walk collects for the history job; past it the job fails and
/// retries rather than delete a version of a record that may be held.
pub const HELD_SET_MAX: usize = 1_000_000;

/// The records and collections the tenant's active holds hold (R33), for a job that works on rows
/// without loading their records. `Err(WriteError::Internal)` when a walk passes [`HELD_SET_MAX`].
pub async fn held_set(tx: &mut Tx<'_, '_>, settings: &kn_settings::Settings) -> Result<HeldSet, WriteError> {
    let holds = active_holds(tx).await?;
    let mut held = HeldSet::default();
    let mut roots: Vec<(String, Uuid)> = Vec::new();
    for hold in &holds {
        match &hold.scope {
            HoldScope::Collection { collection, .. } => {
                if !held.collections.contains(collection) {
                    held.collections.push(collection.clone());
                }
            }
            HoldScope::Subject { collection, id } => roots.push((collection.clone(), *id)),
        }
    }
    if roots.is_empty() {
        return Ok(held);
    }
    let depth = match tx.tenant() {
        Some(tenant) => settings.tenant(tenant).await.map_or(DEFAULT_HOLD_DEPTH, |view| {
            view.u64_or(HOLD_MAX_DEPTH, DEFAULT_HOLD_DEPTH)
        }),
        None => DEFAULT_HOLD_DEPTH,
    };
    let graph = edges(tx).await?;
    let mut seen: BTreeSet<Uuid> = roots.iter().map(|(_, id)| *id).collect();
    let mut frontier: BTreeMap<String, Vec<Uuid>> = BTreeMap::new();
    for (collection, id) in roots {
        frontier.entry(collection).or_default().push(id);
    }
    for _ in 0..depth {
        let mut next: BTreeMap<String, Vec<Uuid>> = BTreeMap::new();
        for (parent, ids) in &frontier {
            for edge in graph.iter().filter(|e| &e.parent == parent) {
                for id in referencers(tx, edge, ids, i64::try_from(HELD_SET_MAX).unwrap_or(i64::MAX)).await? {
                    if seen.insert(id) {
                        next.entry(edge.child.clone()).or_default().push(id);
                    }
                }
                if seen.len() > HELD_SET_MAX {
                    return Err(WriteError::Internal(
                        "the legal holds reach more records than history retention can list".to_owned(),
                    ));
                }
            }
        }
        if next.is_empty() {
            break;
        }
        frontier = next;
    }
    held.records = seen.into_iter().collect();
    Ok(held)
}

/// A hold's condition over the stored record: true, or not (false, null and an evaluation error are
/// "does not hold": a hold with a broken condition must not freeze a whole collection by accident,
/// and its creation compiled it).
pub fn condition_true(
    collection: &Collection,
    record: &Record,
    condition: &str,
    options: &FormulaOptions,
) -> Result<bool, WriteError> {
    let formulas = CollectionFormulas::compile(collection, options.limits)
        .map_err(|_| WriteError::Internal("a hold's collection formulas do not compile".to_owned()))?;
    let Ok(program): Result<CompiledFormula, _> = crate::rules::compile(&formulas, condition, options.limits) else {
        return Ok(false);
    };
    let root = "_kn_hold".to_owned();
    let formulas = formulas.with_roots(vec![(root.clone(), program)]);
    let environment = Environment::new(&jiff::Timestamp::now().to_string(), &options.time_zone)
        .map_err(|_| WriteError::Internal("invalid formula request environment".to_owned()))?;
    let requested = BTreeSet::from([root.clone()]);
    let results = formulas.evaluate(record, Some(&requested), |_| true, &environment, options.limits);
    Ok(results.values.get(&root) == Some(&Value::Bool(true)))
}

/// The ids of the records below `parents` of collection `parent` that the walk follows: each
/// referencing record of `edge.child` whose `edge.column` is among `parents`.
pub async fn referencers(
    tx: &mut Tx<'_, '_>,
    edge: &Edge,
    parents: &[Uuid],
    limit: i64,
) -> Result<Vec<Uuid>, WriteError> {
    let Some(tenant) = tx.tenant() else {
        return Ok(Vec::new());
    };
    let Tx::Tenant(inner) = tx else { return Ok(Vec::new()) };
    let table = inner
        .user_table(&edge.child)
        .map_err(|e| WriteError::Internal(e.to_string()))?;
    let mut select = Query::select();
    select
        .column(Alias::new("id"))
        .from(table.table_ref())
        .and_where(Expr::col(Alias::new("tenant_id")).eq(tenant.as_uuid()))
        .and_where(Expr::col(Alias::new(edge.column.as_str())).is_in(parents.iter().copied()))
        .order_by(Alias::new("id"), Order::Asc)
        .limit(u64::try_from(limit).unwrap_or(0));
    let (text, values) = select.build_sqlx(PostgresQueryBuilder);
    let rows = QueryBuilder::<Postgres>::with_arguments(text, values)
        .build()
        .fetch_all(inner.conn())
        .await
        .map_err(|e| WriteError::Internal(e.to_string()))?;
    Ok(rows.iter().filter_map(|row| row.try_get::<Uuid, _>(0).ok()).collect())
}

/// What a rule says about a reference field (R24).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rule {
    /// The referencing record joins the set.
    Include,
    /// The referencing record stays out of it.
    Exclude,
}

/// Whether `edge` is followed from a record of its parent into the erasure set: its rule when it
/// has one, else a `MASTER_DETAIL` child belongs and a lookup does not (R20).
pub fn follows(edge: &Edge, rules: &BTreeMap<(String, String), Rule>) -> bool {
    match rules.get(&(edge.child.clone(), edge.field.clone())) {
        Some(Rule::Include) => true,
        Some(Rule::Exclude) => false,
        None => edge.master_detail,
    }
}

/// One record of an erasure set, with its distance from the subject (children sort before
/// parents: the execute walks the set by descending depth).
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Member {
    /// Distance from the subject.
    pub depth: u32,
    /// Its collection.
    pub collection: String,
    /// Its id.
    pub id: Uuid,
}

/// Why a walk stopped short.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SetError {
    /// More records than `erasure.max-set-size` (R20).
    TooLarge,
}

/// The erasure set of `subject` (R20): the subject, then every record that references the set
/// through an edge [`follows`] says to follow, transitively to `max_depth`, at most `max_size`
/// records. Members are in discovery order; a record is in the set once.
pub async fn erasure_set(
    tx: &mut Tx<'_, '_>,
    subject: (&str, Uuid),
    rules: &BTreeMap<(String, String), Rule>,
    max_depth: u32,
    max_size: usize,
) -> Result<Result<Vec<Member>, SetError>, WriteError> {
    let graph = edges(tx).await?;
    let mut members = vec![Member {
        depth: 0,
        collection: subject.0.to_owned(),
        id: subject.1,
    }];
    let mut seen: BTreeSet<(String, Uuid)> = BTreeSet::from([(subject.0.to_owned(), subject.1)]);
    let mut frontier: BTreeMap<String, Vec<Uuid>> = BTreeMap::from([(subject.0.to_owned(), vec![subject.1])]);
    for depth in 1..=max_depth {
        let mut next: BTreeMap<String, Vec<Uuid>> = BTreeMap::new();
        for (parent, ids) in &frontier {
            for edge in graph.iter().filter(|e| &e.parent == parent && follows(e, rules)) {
                let room = i64::try_from(max_size.saturating_sub(members.len()) + 1).unwrap_or(i64::MAX);
                for id in referencers(tx, edge, ids, room).await? {
                    if seen.insert((edge.child.clone(), id)) {
                        members.push(Member {
                            depth,
                            collection: edge.child.clone(),
                            id,
                        });
                        next.entry(edge.child.clone()).or_default().push(id);
                        if members.len() > max_size {
                            return Ok(Err(SetError::TooLarge));
                        }
                    }
                }
            }
        }
        if next.is_empty() {
            break;
        }
        frontier = next;
    }
    Ok(Ok(members))
}

/// R14, R45: the history and search rows of `ids` of `collection`, removed in the caller's
/// transaction. `fields` is `None` for a delete (every version and every search row of the
/// records go) and the erased fields' history keys and field ids for an anonymize: those keys leave
/// every snapshot and `changedFields`, and the search rows of those fields go. The retry rows go
/// either way, so no reindex brings a value back.
pub async fn remove_history_and_search(
    tx: &mut Tx<'_, '_>,
    collection: &Collection,
    ids: &[Uuid],
    fields: Option<(&[String], &[Uuid])>,
) -> Result<(), WriteError> {
    let Some(tenant) = tx.tenant() else { return Ok(()) };
    let Some(identity) = &collection.identity else {
        return Ok(());
    };
    let tenant = tenant.as_uuid();
    match fields {
        None => {
            let versions = sqlx::query(
                "DELETE FROM data_record_version WHERE tenant_id = $1 AND collection_id = $2 AND record_id = ANY($3)",
            )
            .bind(tenant)
            .bind(identity.id)
            .bind(ids);
            on_conn!(tx, |conn| versions.execute(conn).await)?;
            let search = sqlx::query(
                "DELETE FROM kn_data.search_document WHERE tenant_id = $1 AND collection_id = $2 AND record_id = ANY($3)",
            )
            .bind(tenant)
            .bind(identity.id)
            .bind(ids);
            on_conn!(tx, |conn| search.execute(conn).await)?;
        }
        Some((keys, field_ids)) => {
            let versions = sqlx::query(
                "UPDATE data_record_version SET snapshot = snapshot - $4::text[], changed_fields = changed_fields - $4::text[] \
                 WHERE tenant_id = $1 AND collection_id = $2 AND record_id = ANY($3) \
                   AND (snapshot ?| $4::text[] OR changed_fields ?| $4::text[])",
            )
            .bind(tenant)
            .bind(identity.id)
            .bind(ids)
            .bind(keys);
            on_conn!(tx, |conn| versions.execute(conn).await)?;
            let search = sqlx::query(
                "DELETE FROM kn_data.search_document WHERE tenant_id = $1 AND collection_id = $2 \
                 AND record_id = ANY($3) AND field_id = ANY($4)",
            )
            .bind(tenant)
            .bind(identity.id)
            .bind(ids)
            .bind(field_ids);
            on_conn!(tx, |conn| search.execute(conn).await)?;
        }
    }
    let retry =
        sqlx::query("DELETE FROM search_retry WHERE tenant_id = $1 AND collection_id = $2 AND record_id = ANY($3)")
            .bind(tenant)
            .bind(identity.id)
            .bind(ids);
    on_conn!(tx, |conn| retry.execute(conn).await)?;
    Ok(())
}

/// The history keys and field ids of `erased` fields of `collection` (R14): a field's history key
/// is its id, a companion's `<id>#<suffix>`.
pub fn history_keys(collection: &Collection, erased: &[Erased]) -> (Vec<String>, Vec<Uuid>) {
    let mut keys = Vec::new();
    let mut ids = Vec::new();
    for field in erased {
        let Some(id) = field.id else { continue };
        keys.push(id.to_string());
        ids.push(id);
        for companion in collection
            .fields
            .iter()
            .filter(|c| c.companion_of.as_deref() == Some(&field.name))
        {
            if let Some(suffix) = companion
                .name()
                .strip_prefix(&field.name)
                .and_then(|s| s.strip_prefix('_'))
            {
                keys.push(crate::history::data::companion_key(id, suffix));
            }
        }
    }
    (keys, ids)
}

/// What an erasure does to a record (R11).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    /// Clears the personal fields, keeps the row.
    Anonymize,
    /// Deletes the row.
    Delete,
}

impl Mode {
    /// The stored and event name.
    pub fn as_str(self) -> &'static str {
        match self {
            Mode::Anonymize => "anonymize",
            Mode::Delete => "delete",
        }
    }
}

/// What one `erase` did, R25's outcomes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// Done as asked.
    Erased,
    /// A delete the collection does not allow (a ledger) anonymized instead (R44).
    AnonymizedInstead,
    /// Already anonymized or gone.
    SkippedAlready,
    /// An active hold named so holds it (R30).
    Held(String),
    /// A seal rule refuses it (R43).
    Sealed,
    /// A pending approval locks it (R11).
    Locked,
    /// A record outside the set references it with a restrict reference (R20).
    BlockedInUse,
    /// The record may not be erased: a user who holds a platform-admin grant, is a service user or is
    /// the requester (R18).
    Failed,
}

impl Outcome {
    /// The `erasure_request_item.outcome` text.
    pub fn as_str(&self) -> &'static str {
        match self {
            Outcome::Erased => "erased",
            Outcome::AnonymizedInstead => "anonymized-instead",
            Outcome::SkippedAlready => "skipped-already",
            Outcome::Held(_) => "held",
            Outcome::Sealed => "sealed",
            Outcome::Locked => "locked",
            Outcome::BlockedInUse => "blocked-in-use",
            Outcome::Failed => "failed",
        }
    }
}

/// The request and policy an erasure's tombstone names (R16).
#[derive(Clone, Copy, Debug, Default)]
pub struct Cause<'a> {
    /// The erasure request.
    pub request: Option<Uuid>,
    /// The retention policy's name.
    pub policy: Option<&'a str>,
    /// The seal-rule override permissions the request's confirmer held on this collection (R43): a
    /// delete erasure of a sealed record passes a rule whose `overrideBy` is among them.
    pub overrides: Option<&'a BTreeSet<String>>,
}

/// The tombstone of an erasure (R16): the p10/17 row with the mode, the erased field names and
/// the cause. A delete's own row (written by the delete) gets the proof; an anonymize writes one.
/// Idempotent by the unique index.
pub async fn tombstone(
    tx: &mut Tx<'_, '_>,
    collection: &Collection,
    id: Uuid,
    node: Option<Uuid>,
    mode: &str,
    fields: &[String],
    cause: Cause<'_>,
) -> Result<(), WriteError> {
    let Some(tenant) = tx.tenant() else { return Ok(()) };
    let query = if mode == "anonymize" || mode == "anonymized-instead" {
        sqlx::query(
            "INSERT INTO record_tombstone (id, tenant_id, collection, record_id, node_id, erasure_mode, erased_fields, request_id, policy) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9) ON CONFLICT DO NOTHING",
        )
        .bind(Uuid::now_v7())
        .bind(tenant.as_uuid())
        .bind(collection.name())
        .bind(id)
        .bind(node)
        .bind(mode)
        .bind(serde_json::json!(fields))
        .bind(cause.request)
        .bind(cause.policy.map(str::to_owned))
    } else {
        sqlx::query(
            "UPDATE record_tombstone SET erasure_mode = $4, erased_fields = $5, request_id = $6, policy = $7 \
             WHERE tenant_id = $1 AND collection = $2 AND record_id = $3 AND erasure_mode IS NULL",
        )
        .bind(tenant.as_uuid())
        .bind(collection.name())
        .bind(id)
        .bind(mode)
        .bind(serde_json::json!(fields))
        .bind(cause.request)
        .bind(cause.policy.map(str::to_owned))
    };
    on_conn!(tx, |conn| query.execute(conn).await)?;
    Ok(())
}

pub mod hooks;

#[cfg(test)]
mod tests;
