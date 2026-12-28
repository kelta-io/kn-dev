//! Rollup summary fields (spec p2/27): a parent's stored aggregate of its master-detail children,
//! exact when the child's write commits.
//!
//! Stage 10c of the pipeline calls [`Pipeline::maintain_rollups`] for every create, update and
//! delete, in the child's transaction. It locks the parents, then aggregates in a **later
//! statement**: writes run in `READ COMMITTED`, so a statement that waits for a parent row keeps
//! the snapshot it began with and would miss a child committed during the wait. The recompute is
//! from the child rows, never a delta: it is what makes `MIN` and `MAX` work on a delete.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::time::Duration;

use core_catalogs::filter::Operator;
use core_catalogs::{Relationship, StorageType};
use core_model::{ChildRollup, Collection, Field, RollupCondition, RollupFunction, RollupSpec};
use core_storage::definition::{self, UserCollection, UserField};
use core_storage::engine;
use futures::{FutureExt as _, future::BoxFuture};
use kn_config::Live;
use kn_db::DdlOp;
use kn_outbox::PendingReceipt;
use serde_json::{Map, Value, json};
use sqlx::{Postgres, QueryBuilder, Row as _};
use uuid::Uuid;

use crate::definitions::{DEFINITIONS, flag, tenant_tx, text, uuid};
use crate::fields::tenant_catalog;
use crate::hooks::{
    DeleteEffect, DeleteGuard, EffectHook, HookContext, HooksBuilder, NormalizeHook, StoredRead, Trigger, ValidatorHook,
};
use crate::pipeline::{Pipeline, Request};
use crate::store::{self, Record, Tx, on_conn};
use crate::{FieldError, WriteError};

const NAME: &str = "rollups";
const COLLECTIONS: &str = "collections";
const FIELDS: &str = "fields";
/// `409 IN_USE`, as a reference guard answers (spec p2/08).
const IN_USE: &str = "IN_USE";
/// The rollup entries of the catalog: storage is data, so a field's column type never varies.
const ENTRIES: [&str; 4] = [
    "ROLLUP_SUMMARY",
    "ROLLUP_SUMMARY_DATE",
    "ROLLUP_SUMMARY_DATETIME",
    "ROLLUP_SUMMARY_MONEY",
];
/// The money rollup entry (kn-dev spec p10/03 R26).
const MONEY_ENTRY: &str = "ROLLUP_SUMMARY_MONEY";
/// Digits before the point of `numeric(28,10)`.
const INTEGER_DIGITS: usize = 18;
/// SQLSTATE `numeric_value_out_of_range`.
const OUT_OF_RANGE: &str = "22003";

/// The child's parents to recompute: `(parent collection, parent id)`, in lock order.
pub type Parents = BTreeSet<(String, Uuid)>;

/// Whether a write of `collection` from `before` to `after` can change a rollup (a create or a
/// delete always can; an update only through a field a rollup reads).
fn has_work(rollup: &ChildRollup, before: Option<&Record>, after: Option<&Record>) -> bool {
    match (before, after) {
        (Some(before), Some(after)) => rollup.spec.reads().any(|field| before.get(field) != after.get(field)),
        _ => true,
    }
}

/// The parents `before` and `after` name through the rollups watching `collection` that the write
/// can change, so a moved child recomputes both.
pub fn parents_of(collection: &Collection, before: Option<&Record>, after: Option<&Record>) -> Parents {
    let mut parents = Parents::new();
    for rollup in collection.rollups.iter().filter(|r| has_work(r, before, after)) {
        for record in [before, after].into_iter().flatten() {
            if let Some(id) = uuid(record, &rollup.spec.relationship_field) {
                parents.insert((rollup.parent.clone(), id));
            }
        }
    }
    parents
}

/// `value` with `%`, `_` and `\` matching themselves in a `LIKE` pattern.
fn escape_like(value: &str) -> String {
    value.replace('\\', "\\\\").replace('%', "\\%").replace('_', "\\_")
}

fn column(field: &Field) -> String {
    format!("c.{}", store::quote(&field.column))
}

fn child_field<'c>(child: &'c Collection, name: &str) -> Result<&'c Field, WriteError> {
    child
        .field(name)
        .ok_or_else(|| WriteError::Internal(format!("rollup reads unknown field {name} of {}", child.name())))
}

/// One condition of a filter, on the child row `c`.
fn push_condition(
    qb: &mut QueryBuilder<Postgres>,
    child: &Collection,
    condition: &RollupCondition,
) -> Result<(), WriteError> {
    let field = child_field(child, &condition.field)?;
    let name = column(field);
    let op = Operator::parse(&condition.op)
        .ok_or_else(|| WriteError::Internal(format!("rollup filter operator {}", condition.op)))?;
    let like = |qb: &mut QueryBuilder<Postgres>, lower: bool, pattern: String| {
        if lower {
            qb.push(format!("lower({name}) LIKE lower("));
            qb.push_bind(pattern);
            qb.push(")");
        } else {
            qb.push(format!("{name} LIKE "));
            qb.push_bind(pattern);
        }
    };
    let text = condition.value.as_str().unwrap_or_default();
    match op {
        Operator::IsNull => {
            let null = condition.value.as_bool().unwrap_or(true);
            qb.push(format!("{name} IS {}NULL", if null { "" } else { "NOT " }));
        }
        Operator::In => {
            qb.push("(FALSE");
            for value in condition.value.as_array().map(Vec::as_slice).unwrap_or_default() {
                qb.push(format!(" OR {name} = "));
                store::push_value(qb, field, value)?;
            }
            qb.push(")");
        }
        Operator::Eq | Operator::Neq | Operator::Gt | Operator::Gte | Operator::Lt | Operator::Lte => {
            let sign = match op {
                Operator::Eq => "=",
                Operator::Neq => "<>",
                Operator::Gt => ">",
                Operator::Gte => ">=",
                Operator::Lt => "<",
                _ => "<=",
            };
            qb.push(format!("{name} {sign} "));
            store::push_value(qb, field, &condition.value)?;
        }
        Operator::Contains => like(qb, false, format!("%{}%", escape_like(text))),
        Operator::Starts => like(qb, false, format!("{}%", escape_like(text))),
        Operator::Ends => like(qb, false, format!("%{}", escape_like(text))),
        Operator::IContains => like(qb, true, format!("%{}%", escape_like(text))),
        Operator::IStarts => like(qb, true, format!("{}%", escape_like(text))),
        Operator::IEnds => like(qb, true, format!("%{}", escape_like(text))),
        Operator::IEq => {
            qb.push(format!("lower({name}) = lower("));
            qb.push_bind(text.to_owned());
            qb.push(")");
        }
        Operator::ContainsAny | Operator::ContainsAll => {
            return Err(WriteError::Internal("a rollup filter reads single values".into()));
        }
        // No storage type's matrix row lists them, so the rollup's check refused them already.
        Operator::AncestorsOf | Operator::DescendantOf => {
            return Err(WriteError::Internal("a rollup filter has no tree operator".into()));
        }
    }
    Ok(())
}

/// The aggregate of `spec` over the joined child rows `c`, its value in the rollup's type.
fn push_aggregate(qb: &mut QueryBuilder<Postgres>, child: &Collection, spec: &RollupSpec) -> Result<(), WriteError> {
    let numeric = |field: &Field| format!("{}::numeric", column(field));
    let aggregated = spec.field.as_deref().map(|name| child_field(child, name)).transpose()?;
    let number = aggregated.is_some_and(|f| !matches!(f.storage(), StorageType::Date | StorageType::Datetime));
    let money = aggregated.is_some_and(|f| f.storage() == StorageType::Money);
    let (open, close) = match (spec.function, aggregated) {
        (RollupFunction::Count, _) | (_, None) => ("count(c.\"id\")".to_owned(), ""),
        // Kn-dev spec p10/03 R26: minor units, summed exactly, never through a rounding.
        (RollupFunction::Sum, Some(field)) if money => (format!("sum({})", column(field)), ""),
        (RollupFunction::Min, Some(field)) if money => (format!("min({})", column(field)), ""),
        (RollupFunction::Max, Some(field)) if money => (format!("max({})", column(field)), ""),
        (RollupFunction::Sum, Some(field)) => (format!("round(coalesce(sum({})", numeric(field)), ", 0), 10)"),
        (RollupFunction::Avg, Some(field)) => (format!("round(avg({})", numeric(field)), ", 10)"),
        (RollupFunction::Min, Some(field)) if number => (format!("round(min({})", numeric(field)), ", 10)"),
        (RollupFunction::Max, Some(field)) if number => (format!("round(max({})", numeric(field)), ", 10)"),
        (RollupFunction::Min, Some(field)) => (format!("min({})", column(field)), ""),
        (RollupFunction::Max, Some(field)) => (format!("max({})", column(field)), ""),
    };
    qb.push(open);
    qb.push(" FILTER (WHERE c.\"id\" IS NOT NULL");
    for condition in &spec.filter {
        qb.push(" AND ");
        push_condition(qb, child, condition)?;
    }
    qb.push(")");
    qb.push(close);
    Ok(())
}

/// The join of the parents `p` to their children `c`, each row of `c` of this tenant.
fn push_join(
    qb: &mut QueryBuilder<Postgres>,
    tx: &Tx<'_, '_>,
    child: &Collection,
    relationship: &str,
) -> Result<(), WriteError> {
    let link = child_field(child, relationship)?;
    qb.push(format!(
        " LEFT JOIN {} AS c ON {} = p.\"id\" AND c.\"tenant_id\" = ",
        store::table_of(tx, child)?,
        column(link)
    ));
    qb.push_bind(tenant(tx)?);
    Ok(())
}

fn tenant(tx: &Tx<'_, '_>) -> Result<Uuid, WriteError> {
    tx.tenant()
        .map(|tenant| tenant.as_uuid())
        .ok_or_else(|| WriteError::Internal("a rollup needs a tenant".into()))
}

/// The SQL type a rollup's text value is cast to.
fn cast(field: &Field) -> &'static str {
    match field.storage() {
        StorageType::Date => "date",
        StorageType::Datetime => "timestamptz",
        StorageType::Money => "bigint",
        _ => "numeric",
    }
}

/// Whether `value` (a `numeric` as text) has more integer digits than `numeric(28,10)` holds.
fn overflows(value: &str) -> bool {
    let digits = value.trim_start_matches('-').split('.').next().unwrap_or_default();
    digits.trim_start_matches('0').len() > INTEGER_DIGITS
}

/// The rollups of `parent` reading `child`, by relationship field.
fn watching<'p>(parent: &'p Collection, child: &str) -> BTreeMap<&'p str, Vec<(&'p Field, &'p RollupSpec)>> {
    let mut groups: BTreeMap<&str, Vec<(&Field, &RollupSpec)>> = BTreeMap::new();
    for field in &parent.fields {
        if let Some(spec) = field.spec.rollup.as_ref().filter(|spec| spec.child_collection == child) {
            groups
                .entry(spec.relationship_field.as_str())
                .or_default()
                .push((field, spec));
        }
    }
    groups
}

/// Step 5: every rollup of one relationship field for `ids`, one statement, grouped by parent.
/// A parent without children is still answered (the join is from the ids).
async fn aggregate(
    tx: &mut Tx<'_, '_>,
    child: &Collection,
    relationship: &str,
    rollups: &[(&Field, &RollupSpec)],
    ids: &[Uuid],
) -> Result<BTreeMap<Uuid, Vec<Option<String>>>, WriteError> {
    let mut qb = QueryBuilder::new("SELECT p.\"id\"");
    for (_, spec) in rollups {
        qb.push(", (");
        push_aggregate(&mut qb, child, spec)?;
        qb.push(")::text");
    }
    qb.push(" FROM unnest(");
    qb.push_bind(ids.to_vec());
    qb.push("::uuid[]) AS p(\"id\")");
    push_join(&mut qb, tx, child, relationship)?;
    qb.push(" GROUP BY p.\"id\"");
    let rows = on_conn!(tx, |conn| qb.build().fetch_all(conn).await)?;
    let mut values = BTreeMap::new();
    for row in rows {
        let id: Uuid = row.try_get(0).map_err(WriteError::from)?;
        let found: Result<Vec<Option<String>>, _> = (1..=rollups.len()).map(|index| row.try_get(index)).collect();
        values.insert(id, found.map_err(WriteError::from)?);
    }
    Ok(values)
}

/// The fixed currency of a money rollup field, `NULL` when the rollup has no value (a money
/// value is null as a whole).
fn push_currency(qb: &mut QueryBuilder<Postgres>, field: &Field, value: &Option<String>) {
    let code = match field.spec.money.as_ref().map(|money| &money.currency) {
        Some(core_model::MoneyCurrency::Fixed { code }) if value.is_some() => Some(code.clone()),
        _ => None,
    };
    qb.push("CAST(");
    qb.push_bind(code);
    qb.push("::text AS character(3))");
}

/// Step 6: writes `values` to the parent `id`, unless they are what it holds; the row after.
async fn write(
    tx: &mut Tx<'_, '_>,
    parent: &Collection,
    id: Uuid,
    fields: &[&Field],
    values: &[Option<String>],
) -> Result<Option<Record>, WriteError> {
    for (field, value) in fields.iter().zip(values) {
        let too_big = |value: &str| match field.storage() {
            StorageType::Money => value.parse::<i64>().is_err(),
            _ => overflows(value),
        };
        if value.as_deref().is_some_and(too_big) {
            return Err(WriteError::RollupOverflow(field.name().to_owned()));
        }
    }
    let push_new = |qb: &mut QueryBuilder<Postgres>, field: &Field, value: &Option<String>| {
        qb.push("CAST(");
        qb.push_bind(value.clone());
        qb.push(format!("::text AS {})", cast(field)));
    };
    let mut qb = QueryBuilder::new(format!("UPDATE {} AS t SET ", store::table_of(tx, parent)?));
    for (index, (field, value)) in fields.iter().zip(values).enumerate() {
        if index > 0 {
            qb.push(", ");
        }
        qb.push(format!("{} = ", store::quote(&field.column)));
        push_new(&mut qb, field, value);
        if field.storage() == StorageType::Money {
            qb.push(format!(", {} = ", store::quote(&store::currency_column(field))));
            push_currency(&mut qb, field, value);
        }
    }
    store::push_where(&mut qb, tx, parent)?;
    qb.push(" AND t.\"id\" = ");
    qb.push_bind(id);
    qb.push(" AND (FALSE");
    for (field, value) in fields.iter().zip(values) {
        qb.push(format!(" OR t.{} IS DISTINCT FROM ", store::quote(&field.column)));
        push_new(&mut qb, field, value);
        if field.storage() == StorageType::Money {
            qb.push(format!(
                " OR t.{} IS DISTINCT FROM ",
                store::quote(&store::currency_column(field))
            ));
            push_currency(&mut qb, field, value);
        }
    }
    qb.push(") RETURNING ");
    qb.push(store::row_json(parent));
    let row: Option<String> = on_conn!(tx, |conn| qb.build_query_scalar().fetch_optional(conn).await)?;
    row.map(|row| store::to_record(parent, &row)).transpose()
}

/// The parent's resolved definition, as the database has it now.
async fn parent_of(pipeline: &Pipeline, tx: &mut Tx<'_, '_>, name: &str) -> Result<Option<Collection>, WriteError> {
    let Some(user) = definition::load_by_name(tenant_tx(tx)?, name, false).await? else {
        return Ok(None);
    };
    user.resolve(pipeline.registry())
        .map(Some)
        .map_err(|problems| WriteError::Internal(problems.join("; ")))
}

impl Pipeline {
    /// Recomputes every rollup field of `parent` on every row (kn-dev spec p7/03 R13): an import
    /// leaves rollups alone while it writes, and this runs once after its last batch. One statement
    /// per field, no event, `updatedAt` untouched. Answers how many fields it rebuilt.
    pub async fn rebuild_rollups(&self, tx: &mut Tx<'_, '_>, parent: &Collection) -> Result<usize, WriteError> {
        let mut rebuilt = 0;
        for field in &parent.fields {
            let Some(spec) = &field.spec.rollup else { continue };
            let child = parent_of(self, tx, &spec.child_collection)
                .await?
                .ok_or_else(|| WriteError::Internal(format!("rollup {} names no collection", field.name())))?;
            backfill(tx, parent, &child, field, spec).await?;
            rebuilt += 1;
        }
        Ok(rebuilt)
    }

    /// Stage 10c, and the cascade's one recompute of its surviving parents: `parents` of `child`,
    /// locked in order, aggregated, and written where a value changed, one `record.updated` each.
    pub async fn maintain_rollups(
        &self,
        tx: &mut Tx<'_, '_>,
        request: &Request<'_>,
        child: &Collection,
        parents: Parents,
    ) -> Result<Vec<PendingReceipt>, WriteError> {
        if parents.is_empty() {
            return Ok(Vec::new());
        }
        // Step 4: every lock before any aggregate, one statement per parent, sorted.
        let mut definitions: BTreeMap<String, Option<Arc<Collection>>> = BTreeMap::new();
        let mut held: BTreeMap<String, BTreeMap<Uuid, Record>> = BTreeMap::new();
        for (name, id) in &parents {
            if !definitions.contains_key(name) {
                let parent = parent_of(self, tx, name).await?.map(Arc::new);
                definitions.insert(name.clone(), parent);
            }
            let Some(Some(parent)) = definitions.get(name) else {
                continue;
            };
            if let Some(record) = store::lock_no_key(tx, parent, *id).await? {
                held.entry(name.clone()).or_default().insert(*id, record);
            }
        }
        let mut pending = Vec::new();
        for (name, records) in held {
            let Some(Some(parent)) = definitions.get(&name) else {
                continue;
            };
            let ids: Vec<Uuid> = records.keys().copied().collect();
            let mut values: BTreeMap<Uuid, (Vec<&Field>, Vec<Option<String>>)> = BTreeMap::new();
            for (relationship, rollups) in watching(parent, child.name()) {
                let found = aggregate(tx, child, relationship, &rollups, &ids).await?;
                for (id, row) in found {
                    let entry = values.entry(id).or_default();
                    entry.0.extend(rollups.iter().map(|(field, _)| *field));
                    entry.1.extend(row);
                }
            }
            for (id, (fields, row)) in values {
                let Some(after) = write(tx, parent, id, &fields, &row).await? else {
                    continue;
                };
                let Some(before) = records.get(&id) else { continue };
                let written: Vec<String> = fields
                    .iter()
                    .map(|field| field.name().to_owned())
                    .filter(|name| before.get(name) != after.get(name))
                    .collect();
                pending.push(
                    self.emit_rollups(tx, request, parent, id, before, &after, &written)
                        .await?,
                );
            }
        }
        Ok(pending)
    }
}

/// `ROLLUP_INVALID`'s reason for a FORMULA `field` (kn-dev spec p8/16 C6).
pub const FORMULA_FIELD: &str = "A formula has no column; use a derived field";

/// `400 ROLLUP_INVALID` at `rollup`, with `meta.reason`.
fn invalid(reason: &str) -> FieldError {
    FieldError::new("rollup", "ROLLUP_INVALID", "Invalid rollup definition")
        .with_meta(Map::from_iter([("reason".to_owned(), json!(reason))]))
}

fn spec_of(record: &Record) -> Result<Option<RollupSpec>, Box<FieldError>> {
    record
        .get("rollup")
        .filter(|value| !value.is_null())
        .map(|value| serde_json::from_value(value.clone()))
        .transpose()
        .map_err(|_| Box::new(invalid("The definition does not fit rollup.v1")))
}

/// The attribute of a `field` row, for a prospective definition.
pub(crate) fn attribute(record: &Record) -> Option<RollupSpec> {
    spec_of(record).ok().flatten()
}

fn is_entry(record: &Record) -> bool {
    text(record, "fieldType").is_some_and(|key| ENTRIES.contains(&key))
}

/// Whether the entry `key` takes `function` over a field of `storage`.
fn fits(key: &str, function: RollupFunction, storage: Option<StorageType>) -> bool {
    let ordered = matches!(function, RollupFunction::Min | RollupFunction::Max);
    let number = matches!(
        storage,
        Some(StorageType::Integer | StorageType::Float | StorageType::Decimal)
    );
    match key {
        MONEY_ENTRY => {
            matches!(
                function,
                RollupFunction::Sum | RollupFunction::Min | RollupFunction::Max
            ) && storage == Some(StorageType::Money)
        }
        "ROLLUP_SUMMARY_DATE" => ordered && storage == Some(StorageType::Date),
        "ROLLUP_SUMMARY_DATETIME" => ordered && storage == Some(StorageType::Datetime),
        _ => function == RollupFunction::Count || number,
    }
}

/// A stored, active, single-valued field of `child` that is no rollup.
fn readable_field<'c>(child: &'c Collection, name: &str) -> Option<&'c Field> {
    child
        .field(name)
        .filter(|field| !field.entry.computed && !field.config().many && field.spec.rollup.is_none())
}

/// Whether `value` is an operand of `op` on `field`.
fn operand_fits(field: &Field, op: Operator, value: &Value) -> bool {
    let fits = |value: &Value| {
        let mut errors = Vec::new();
        crate::validate::check_value(field, value, &mut errors) && errors.is_empty()
    };
    match op {
        Operator::IsNull => value.is_boolean(),
        Operator::In => value
            .as_array()
            .is_some_and(|values| !values.is_empty() && values.iter().all(fits)),
        Operator::Eq | Operator::Neq | Operator::Gt | Operator::Gte | Operator::Lt | Operator::Lte => fits(value),
        _ => value.is_string(),
    }
}

fn filter_error(child: &Collection, condition: &RollupCondition) -> Option<FieldError> {
    let Some(field) = readable_field(child, &condition.field) else {
        return Some(invalid("A filter field is not a stored field of the child"));
    };
    let Some(op) = Operator::parse(&condition.op) else {
        return Some(invalid("A filter operator is not in the list grammar"));
    };
    if matches!(op, Operator::ContainsAny | Operator::ContainsAll) || !op.applies_to_column(field.storage(), false) {
        return Some(invalid("A filter operator does not apply to its field"));
    }
    (!operand_fits(field, op, &condition.value)).then(|| invalid("A filter value does not fit its field"))
}

/// The problem of `spec` on a field of entry `key` in `parent`, reading `child`.
fn definition_error(key: &str, parent: &UserCollection, child: &Collection, spec: &RollupSpec) -> Option<FieldError> {
    let linked = child.field(&spec.relationship_field).is_some_and(|field| {
        field.relationship() == Some(Relationship::MasterDetail) && field.target() == Some(parent.name.as_str())
    });
    if !linked {
        return Some(invalid(
            "relationshipField is no MASTER_DETAIL field of the child targeting this collection",
        ));
    }
    let storage = match (&spec.field, spec.function) {
        (Some(_), RollupFunction::Count) => return Some(invalid("COUNT takes no field")),
        (None, RollupFunction::Count) => None,
        (None, _) => return Some(invalid("field is required unless the function is COUNT")),
        (Some(name), _) => match readable_field(child, name) {
            Some(field) => Some(field.storage()),
            // Kn-dev spec p8/16 C6: a formula's value at rest is a derived field.
            None if child.field(name).is_some_and(|field| field.spec.formula.is_some()) => {
                return Some(invalid(FORMULA_FIELD));
            }
            None => return Some(invalid("field is not a stored, single-valued field of the child")),
        },
    };
    if !fits(key, spec.function, storage) {
        return Some(invalid("The function or the field does not fit this field type"));
    }
    spec.filter.iter().find_map(|condition| filter_error(child, condition))
}

/// The save rules of a rollup field, the backfill, and what a rollup's sources may not lose.
struct Rules(Live<Duration>);

/// Installs the rules on `fields` and the guard on `collections`.
pub fn bind(builder: HooksBuilder, lock_timeout: Live<Duration>) -> HooksBuilder {
    let rules = Arc::new(Rules(lock_timeout));
    builder
        .normalize(FIELDS, NAME, rules.clone())
        .validator(FIELDS, NAME, rules.clone())
        .effect(FIELDS, NAME, rules.clone())
        .delete_guard(FIELDS, NAME, rules.clone())
        .delete_effect(FIELDS, NAME, rules.clone())
        .delete_guard(COLLECTIONS, NAME, rules)
}

/// `collection`'s rollups reading `child` (a user collection row of the same tenant).
async fn users_of(tx: &mut Tx<'_, '_>, child: &str) -> Result<Vec<(String, String, RollupSpec)>, WriteError> {
    let all = definition::load_all(tenant_tx(tx)?).await?;
    Ok(all
        .iter()
        .flat_map(|parent| {
            parent.fields.iter().filter_map(|field| {
                let spec = field.attributes.rollup.as_ref()?;
                (spec.child_collection == child).then(|| (parent.name.clone(), field.name.clone(), spec.clone()))
            })
        })
        .collect())
}

fn in_use(what: String, users: &[(String, String)]) -> WriteError {
    let dependants: Vec<Value> = users
        .iter()
        .map(|(collection, field)| json!({"type": FIELDS, "key": format!("{collection}/{field}"), "path": "/rollup"}))
        .collect();
    let named: Vec<String> = users.iter().map(|(c, f)| format!("{c}.{f}")).collect();
    let mut meta = Map::new();
    meta.insert("dependantCount".into(), json!(dependants.len()));
    meta.insert("dependants".into(), Value::Array(dependants));
    WriteError::Conflict {
        code: IN_USE,
        detail: format!("{what} is used by rollup {}", named.join(", ")),
        meta,
    }
}

/// The rollups that read field `name` of `child`.
async fn field_users(tx: &mut Tx<'_, '_>, child: &str, name: &str) -> Result<Vec<(String, String)>, WriteError> {
    Ok(users_of(tx, child)
        .await?
        .into_iter()
        .filter(|(_, _, spec)| spec.reads().any(|read| read == name))
        .map(|(collection, field, _)| (collection, field))
        .collect())
}

impl NormalizeHook for Rules {
    fn normalize(
        &self,
        _context: HookContext<'_>,
        _before: Option<&Record>,
        body: &mut Record,
    ) -> Result<(), WriteError> {
        // Ahead of the attribute's schema, so the answer is the slice's own code.
        spec_of(body).map_err(|error| WriteError::field(*error))?;
        Ok(())
    }

    fn reads(&self, _collection: &Collection) -> Vec<StoredRead> {
        // Parses the sent definition only.
        Vec::new()
    }
}

impl Rules {
    async fn errors(
        &self,
        context: &HookContext<'_>,
        tx: &mut Tx<'_, '_>,
        before: Option<&Record>,
        after: &Record,
    ) -> Result<Option<FieldError>, WriteError> {
        let spec = match row_problem(before, after) {
            Ok(Some(spec)) => spec,
            Ok(None) => return Ok(None),
            Err(error) => return Ok(Some(*error)),
        };
        let Some(parent_id) = uuid(after, "collectionId") else {
            return Ok(None);
        };
        let Some(parent) = definition::load_one(tenant_tx(tx)?, parent_id).await? else {
            return Ok(None);
        };
        let child = definition::load_by_name(tenant_tx(tx)?, &spec.child_collection, false)
            .await?
            .filter(|child| child.active);
        let child = match child {
            Some(mut user) => {
                user.field_types = tenant_catalog(context.registry, tx).await?.entries().cloned().collect();
                Some(
                    user.resolve(context.registry)
                        .map_err(|problems| WriteError::Internal(problems.join("; ")))?,
                )
            }
            None => None,
        };
        Ok(collections_problem(after, &parent, child.as_ref(), &spec))
    }
}

/// The rollup checks of the written row alone (kn-dev spec p8/17 C3: the save's hook and the plan
/// share them): `Ok(Some(spec))` when the definition still needs its two collections judged.
pub(crate) fn row_problem(before: Option<&Record>, after: &Record) -> Result<Option<RollupSpec>, Box<FieldError>> {
    let Some(spec) = spec_of(after)? else {
        return match is_entry(after) {
            true => Err(Box::new(invalid("A rollup field needs a rollup definition"))),
            false => Ok(None),
        };
    };
    if !is_entry(after) {
        return Err(Box::new(invalid("Only a rollup field takes a rollup definition")));
    }
    if flag(after, "required")
        || flag(after, "uniqueConstraint")
        || after.get("defaultValue").is_some_and(|v| !v.is_null())
    {
        return Err(Box::new(invalid("A rollup has no default, required or unique")));
    }
    if let Some(old) = before.and_then(attribute)
        && (old.child_collection != spec.child_collection || old.relationship_field != spec.relationship_field)
    {
        return Err(Box::new(invalid("childCollection and relationshipField are immutable")));
    }
    Ok(Some(spec))
}

/// The rollup's definition against its parent and its active child collection, resolved
/// (`None` when the child is no active user collection).
pub(crate) fn collections_problem(
    after: &Record,
    parent: &UserCollection,
    child: Option<&Collection>,
    spec: &RollupSpec,
) -> Option<FieldError> {
    let Some(child) = child else {
        return Some(invalid("childCollection is no active user collection of the tenant"));
    };
    let key = text(after, "fieldType").unwrap_or_default();
    definition_error(key, parent, child, spec).or_else(|| money_problem(key, after, child, spec))
}

/// The fixed code of a money field's `money` attribute.
fn fixed_code(money: Option<&core_model::MoneySpec>) -> Option<&str> {
    match money.map(|money| &money.currency) {
        Some(core_model::MoneyCurrency::Fixed { code }) => Some(code),
        _ => None,
    }
}

/// Kn-dev spec p10/03 R26: a money rollup reads a fixed-currency field (`moneyVariable`) and is
/// itself fixed to the same code; nothing here ever adds two currencies.
fn money_problem(key: &str, after: &Record, child: &Collection, spec: &RollupSpec) -> Option<FieldError> {
    if key != MONEY_ENTRY {
        return None;
    }
    let source = spec.field.as_deref().and_then(|name| child.field(name))?;
    let Some(code) = fixed_code(source.spec.money.as_ref()) else {
        return Some(invalid("moneyVariable"));
    };
    let own = crate::money::attribute(after).ok().flatten();
    (fixed_code(own.as_ref()) != Some(code)).then(|| invalid("The rollup is fixed to the same currency as its field"))
}

impl ValidatorHook for Rules {
    fn validate<'a>(
        &'a self,
        context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        before: Option<&'a Record>,
        after: &'a Record,
    ) -> BoxFuture<'a, Result<Vec<FieldError>, WriteError>> {
        async move {
            // A source of a rollup stays active while the rollup reads it.
            if let Some(before) = before
                && flag(before, "active")
                && after.get("active").and_then(Value::as_bool) == Some(false)
                && let Some(parent) = uuid(after, "collectionId")
                && let Some(child) = definition::load_one(tenant_tx(tx)?, parent).await?
            {
                let name = text(after, "name").unwrap_or_default();
                let users = field_users(tx, &child.name, name).await?;
                if !users.is_empty() {
                    return Err(in_use(format!("field '{}.{name}'", child.name), &users));
                }
            }
            Ok(self.errors(&context, tx, before, after).await?.into_iter().collect())
        }
        .boxed()
    }

    fn reads(&self, _collection: &Collection) -> Vec<StoredRead> {
        // The prospective definition's parent and child, and what the child's fields are: only
        // named in `meta.reason`'s fixed sentences, never their values.
        [Trigger::AnyCreate, Trigger::AnyUpdate]
            .iter()
            .flat_map(|trigger| {
                let mut reads = StoredRead::each(
                    trigger,
                    FIELDS,
                    &["name", "fieldType", "active", "rollup", "referenceTarget"],
                );
                reads.push(StoredRead::new(trigger.clone(), COLLECTIONS, "name"));
                reads
            })
            .collect()
    }
}

/// Fills `field` of `parent` on every row in one statement, in the field write's transaction.
async fn backfill(
    tx: &mut Tx<'_, '_>,
    parent: &Collection,
    child: &Collection,
    field: &Field,
    spec: &RollupSpec,
) -> Result<(), WriteError> {
    let table = store::table_of(tx, parent)?;
    let name = store::quote(&field.column);
    let mut qb = QueryBuilder::new(format!("UPDATE {table} AS t SET {name} = a.\"value\""));
    if field.storage() == StorageType::Money {
        let currency = store::quote(&store::currency_column(field));
        qb.push(format!(", {currency} = CASE WHEN a.\"value\" IS NULL THEN NULL ELSE "));
        push_currency(&mut qb, field, &Some(String::new()));
        qb.push(" END");
    }
    qb.push(" FROM (SELECT p.\"id\", (");
    push_aggregate(&mut qb, child, spec)?;
    qb.push(format!(")::{} AS \"value\" FROM {table} AS p", cast(field)));
    push_join(&mut qb, tx, child, &spec.relationship_field)?;
    qb.push(" WHERE p.\"tenant_id\" = ");
    qb.push_bind(tenant(tx)?);
    qb.push(" GROUP BY p.\"id\") AS a");
    store::push_where(&mut qb, tx, parent)?;
    qb.push(format!(
        " AND t.\"id\" = a.\"id\" AND t.{name} IS DISTINCT FROM a.\"value\""
    ));
    let done = on_conn!(tx, |conn| qb.build().execute(conn).await);
    match done {
        Err(sqlx::Error::Database(error)) if error.code().as_deref() == Some(OUT_OF_RANGE) => {
            Err(WriteError::RollupOverflow(field.name().to_owned()))
        }
        other => other.map(|_| ()).map_err(WriteError::from),
    }
}

fn user_field_of(user: &UserCollection, id: Option<Uuid>) -> Option<&UserField> {
    user.fields.iter().find(|field| Some(field.id) == id)
}

impl Rules {
    /// Spec p2/27 → Adding or changing a rollup: hold the child's writers, bump its version so a
    /// stale pod retries with the rollup, then fill every parent.
    async fn recompute(
        &self,
        context: &HookContext<'_>,
        tx: &mut Tx<'_, '_>,
        stored: &Record,
        spec: &RollupSpec,
    ) -> Result<(), WriteError> {
        let Some(parent_id) = uuid(stored, "collectionId") else {
            return Ok(());
        };
        let Some(mut parent) = definition::load_one(tenant_tx(tx)?, parent_id).await? else {
            return Ok(());
        };
        let Some(mut child) = definition::load_by_name(tenant_tx(tx)?, &spec.child_collection, false).await? else {
            return Ok(());
        };
        let catalog = tenant_catalog(context.registry, tx).await?;
        parent.field_types = catalog.entries().cloned().collect();
        child.field_types = parent.field_types.clone();
        let lock = DdlOp::LockTableShare {
            table: child.name.clone(),
        };
        engine::apply(tenant_tx(tx)?, self.0.get(), &[lock])
            .await
            .map_err(|error| WriteError::Internal(error.to_string()))?;
        definition::bump_version(tenant_tx(tx)?, child.id).await?;
        definition::bump_version(tenant_tx(tx)?, parent.id).await?;
        let name = user_field_of(&parent, uuid(stored, "id")).map(|field| field.name.clone());
        let resolve = |user: &UserCollection| {
            user.resolve(context.registry)
                .map_err(|problems| WriteError::Internal(problems.join("; ")))
        };
        let (parent, child) = (resolve(&parent)?, resolve(&child)?);
        if let Some(field) = name.and_then(|name| parent.field(&name)) {
            backfill(tx, &parent, &child, field, spec).await?;
        }
        Ok(())
    }
}

impl EffectHook for Rules {
    fn after_write<'a>(
        &'a self,
        context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        previous: Option<&'a Record>,
        stored: &'a Record,
    ) -> BoxFuture<'a, Result<Vec<PendingReceipt>, WriteError>> {
        async move {
            let spec = attribute(stored);
            if let Some(spec) = spec
                && previous.and_then(attribute).as_ref() != Some(&spec)
            {
                self.recompute(&context, tx, stored, &spec).await?;
            }
            Ok(Vec::new())
        }
        .boxed()
    }
}

impl DeleteGuard for Rules {
    fn check<'a>(
        &'a self,
        context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        record: &'a Record,
        _confirmed: bool,
    ) -> BoxFuture<'a, Result<(), WriteError>> {
        async move {
            if !matches!(tx, Tx::Tenant(_)) || *context.actor == DEFINITIONS {
                return Ok(());
            }
            if context.collection.name() == COLLECTIONS {
                let name = text(record, "name").unwrap_or_default();
                let users: Vec<(String, String)> = users_of(tx, name)
                    .await?
                    .into_iter()
                    .filter(|(parent, _, _)| parent != name)
                    .map(|(collection, field, _)| (collection, field))
                    .collect();
                if !users.is_empty() {
                    return Err(in_use(format!("collection '{name}'"), &users));
                }
                return Ok(());
            }
            let Some(child) = uuid(record, "collectionId") else {
                return Ok(());
            };
            let Some(child) = definition::load_one(tenant_tx(tx)?, child).await? else {
                return Ok(());
            };
            let name = text(record, "name").unwrap_or_default();
            let users = field_users(tx, &child.name, name).await?;
            if users.is_empty() {
                Ok(())
            } else {
                Err(in_use(format!("field '{}.{name}'", child.name), &users))
            }
        }
        .boxed()
    }

    fn reads(&self, collection: &Collection) -> Vec<StoredRead> {
        // A refusal names the rollup that reads the record: its collection and field.
        let mut reads = StoredRead::each(&Trigger::Delete, FIELDS, &["collectionId", "name", "rollup"]);
        reads.push(StoredRead::new(Trigger::Delete, COLLECTIONS, "name"));
        if collection.name() == COLLECTIONS {
            reads.retain(|read| read.collection != FIELDS || read.field != "collectionId");
        }
        reads
    }
}

impl DeleteEffect for Rules {
    fn after_delete<'a>(
        &'a self,
        context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        deleted: &'a Record,
    ) -> BoxFuture<'a, Result<(), WriteError>> {
        async move {
            let _ = context;
            // A stale pod's child write must see the rollup gone (the parent's version is bumped
            // with the column's drop).
            if let Some(spec) = attribute(deleted)
                && let Some(child) = definition::load_by_name(tenant_tx(tx)?, &spec.child_collection, false).await?
            {
                definition::bump_version(tenant_tx(tx)?, child.id).await?;
            }
            Ok(())
        }
        .boxed()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn overflow_counts_integer_digits() {
        assert!(!overflows("999999999999999999.9999999999"));
        assert!(overflows("1000000000000000000.0000000000"));
        assert!(overflows("-1000000000000000000"));
        assert!(!overflows("0000.1"));
    }

    #[test]
    fn like_operands_match_themselves() {
        assert_eq!(escape_like(r"50%_a\"), r"50\%\_a\\");
    }

    #[test]
    fn each_entry_takes_its_functions() {
        use RollupFunction::{Avg, Count, Max, Sum};
        assert!(fits("ROLLUP_SUMMARY", Count, None));
        assert!(fits("ROLLUP_SUMMARY", Sum, Some(StorageType::Integer)));
        assert!(!fits("ROLLUP_SUMMARY", Avg, Some(StorageType::String)));
        assert!(!fits("ROLLUP_SUMMARY", Sum, Some(StorageType::Date)));
        assert!(fits("ROLLUP_SUMMARY_DATE", Max, Some(StorageType::Date)));
        assert!(!fits("ROLLUP_SUMMARY_DATE", Count, None));
        assert!(!fits("ROLLUP_SUMMARY_DATETIME", Max, Some(StorageType::Date)));
    }
}
