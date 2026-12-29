//! `LOOKUP` and `LOOKUPREQUIRED` on the server (kn-dev spec p10/05 R1-R16): the catalog that checks
//! a call against the tenant's reference collections, the one indexed point read, and the host
//! that batches a request's reads.
//!
//! The formula engine is synchronous and pure; it asks a [`core_formula::FormulaHost`]. This host
//! answers `Pending` the first time it sees a call and notes it; the evaluating caller reads the
//! noted calls under its own transaction ([`read`]) and evaluates again ([`evaluate_hosted`]).
//! The arguments of a lookup may hold no other lookup (R9 `LOOKUP_NESTED`), so every key is known
//! before any read and one extra pass answers a whole expression. A formula that reads another
//! formula's lookup needs one pass per level, bounded by [`MAX_PASSES`].

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use core_catalogs::StorageType;
use core_formula::{
    AsOf, CalendarCall, Capabilities, DecideCall, DecideCatalog, DecideSignature, FormulaHost, HostAnswer, LookupCall,
    LookupCatalog, LookupSignature, Refusal, ValueType,
};
use core_model::{Collection, RangeKind, TreeScope};
use futures::future::BoxFuture;
use serde_json::Value;

use crate::decisions::DecisionTables;
use crate::formulas::CollectionFormulas;

/// `formulas.lookup.max-key-fields`.
pub const MAX_KEY_FIELDS: &str = "formulas.lookup.max-key-fields";
/// `formulas.lookup.max-per-expression`.
pub const MAX_PER_EXPRESSION: &str = "formulas.lookup.max-per-expression";
/// `formulas.lookup.max-per-request`.
pub const MAX_PER_REQUEST: &str = "formulas.lookup.max-per-request";
/// `formulas.lookup.timeout-ms`.
pub const TIMEOUT_MS: &str = "formulas.lookup.timeout-ms";
/// The evaluation passes a request makes at most: one per level of formulas that read another
/// formula's lookup. A call still pending after them is `LOOKUP_LIMIT`.
pub const MAX_PASSES: usize = 8;

/// The bounds of R1, R9 and R10, from the settings (rule 1).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LookupLimits {
    /// Key pairs of one call.
    pub max_key_fields: usize,
    /// Call sites of one expression.
    pub max_per_expression: usize,
    /// Distinct tuples of one request.
    pub max_per_request: usize,
    /// One read's statement timeout.
    pub timeout: Duration,
}

impl Default for LookupLimits {
    fn default() -> Self {
        Self {
            max_key_fields: 4,
            max_per_expression: 10,
            max_per_request: 500,
            timeout: Duration::from_millis(2000),
        }
    }
}

impl LookupLimits {
    /// The limits of a settings view, the seeded defaults where unset.
    pub fn of(view: &kn_settings::View) -> Self {
        let defaults = Self::default();
        let size = |key: &str, default: usize| usize::try_from(view.u64_or(key, default as u64)).unwrap_or(default);
        Self {
            max_key_fields: size(MAX_KEY_FIELDS, defaults.max_key_fields),
            max_per_expression: size(MAX_PER_EXPRESSION, defaults.max_per_expression),
            max_per_request: size(MAX_PER_REQUEST, defaults.max_per_request),
            timeout: Duration::from_millis(view.u64_or(TIMEOUT_MS, 2000)),
        }
    }
}

/// One readable column of a lookup table (R3).
#[derive(Clone, Debug, PartialEq)]
pub struct LookupField {
    /// The column.
    pub column: String,
    /// The logical type a formula reads it as.
    pub value_type: ValueType,
    /// The Postgres type a key value is cast to.
    pub cast: &'static str,
    /// Whether it may be a result field: stored, single-valued, not protected (R3).
    pub readable: bool,
}

/// One range key of a lookup table (p2/48).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LookupRange {
    /// The key fields.
    pub key: Vec<String>,
    /// The period's start field.
    pub from: String,
    /// The period's end field.
    pub to: String,
    /// Closed `DATE` or half-open `DATETIME`.
    pub kind: RangeKind,
}

/// A reference collection as a lookup sees it.
#[derive(Clone, Debug)]
pub struct LookupTable {
    /// The collection's name.
    pub name: String,
    /// Its table.
    pub table: String,
    /// Whether the table lives in `public` (a system collection).
    pub system: bool,
    /// Whether every binding reads the same rows: `tenant` or `root-write` (R2).
    pub shared: bool,
    /// The fields by name.
    pub fields: BTreeMap<String, LookupField>,
    /// Its range keys.
    pub ranges: Vec<LookupRange>,
    /// Its unique constraints' field sets.
    pub uniques: Vec<Vec<String>>,
}

fn cast_of(storage: StorageType) -> Option<&'static str> {
    Some(match storage {
        StorageType::String | StorageType::Text => "text",
        StorageType::Uuid | StorageType::Reference => "uuid",
        StorageType::Integer | StorageType::Float | StorageType::Decimal => "numeric",
        StorageType::Boolean => "boolean",
        StorageType::Date => "date",
        StorageType::Datetime => "timestamptz",
        _ => return None,
    })
}

impl LookupTable {
    /// The lookup view of a resolved collection.
    pub fn of(collection: &Collection) -> Self {
        let fields = collection
            .fields
            .iter()
            .filter(|field| field.companion_of.is_none())
            .map(|field| {
                let stored = !field.entry.computed
                    && field.spec.formula.is_none()
                    && field.spec.rollup.is_none()
                    && !field.config().many
                    && field.entry.codec.is_none();
                let protected = field.spec.encrypted
                    || field.spec.server_only
                    || field.spec.classification == Some(core_model::spec::Classification::Secret);
                let cast = cast_of(field.storage());
                (
                    field.name().to_owned(),
                    LookupField {
                        column: field.column.clone(),
                        value_type: CollectionFormulas::logical_type(field),
                        cast: cast.unwrap_or("text"),
                        readable: stored && !protected && cast.is_some(),
                    },
                )
            })
            .collect();
        Self {
            name: collection.name().to_owned(),
            table: collection.table().to_owned(),
            system: collection.origin != core_model::Origin::User,
            shared: matches!(collection.tree.scope, TreeScope::Tenant | TreeScope::RootWrite),
            fields,
            ranges: collection
                .range_keys
                .iter()
                .map(|range| LookupRange {
                    key: range.key.clone(),
                    from: range.from.clone(),
                    to: range.to.clone(),
                    kind: range.kind,
                })
                .collect(),
            uniques: collection.unique_keys.iter().map(|key| key.fields.clone()).collect(),
        }
    }
}

/// The tenant's lookup tables by collection name: the catalog of `LOOKUP` (R2, R3, R12).
#[derive(Clone, Debug, Default)]
pub struct LookupTables {
    tables: BTreeMap<String, Arc<LookupTable>>,
}

impl LookupTables {
    /// The tables of `collections`: those with a range key or a unique constraint, shared or not
    /// (a node collection is kept to answer `LOOKUP_TABLE_SCOPE`).
    pub fn of<'a>(collections: impl IntoIterator<Item = &'a Collection>) -> Self {
        Self {
            tables: collections
                .into_iter()
                .filter(|c| !c.range_keys.is_empty() || !c.unique_keys.is_empty())
                .map(|c| (c.name().to_owned(), Arc::new(LookupTable::of(c))))
                .collect(),
        }
    }

    /// The table `name`.
    pub fn get(&self, name: &str) -> Option<&Arc<LookupTable>> {
        self.tables.get(name)
    }

    /// Whether it holds no table.
    pub fn is_empty(&self) -> bool {
        self.tables.is_empty()
    }
}

fn sorted(names: &[&str]) -> Vec<String> {
    let mut names: Vec<String> = names.iter().map(|n| (*n).to_owned()).collect();
    names.sort();
    names
}

fn same_set(fields: &[String], names: &[String]) -> bool {
    let mut fields: Vec<&String> = fields.iter().collect();
    fields.sort();
    fields.len() == names.len() && fields.iter().zip(names).all(|(a, b)| *a == b)
}

impl LookupCatalog for LookupTables {
    fn resolve(&self, table: &str, field: &str, key_names: &[&str], dated: bool) -> Result<LookupSignature, Refusal> {
        let Some(found) = self.tables.get(table) else {
            return Err(Refusal::new(
                "LOOKUP_TABLE_SCOPE",
                format!("'{table}' is not a collection with a range key or a unique constraint"),
            ));
        };
        if !found.shared {
            return Err(Refusal::new(
                "LOOKUP_TABLE_SCOPE",
                format!("'{table}' is a node collection: a lookup table has treeScope tenant or root-write"),
            ));
        }
        let Some(result) = found.fields.get(field).filter(|f| f.readable) else {
            return Err(Refusal::new(
                "LOOKUP_FIELD_TYPE",
                format!("'{field}' is not a stored, single-valued, readable field of '{table}'"),
            ));
        };
        let names = sorted(key_names);
        if names.windows(2).any(|pair| pair[0] == pair[1]) {
            return Err(Refusal::new("LOOKUP_KEY_MISMATCH", "A key field is named twice"));
        }
        let as_of = if dated {
            let Some(range) = found.ranges.iter().find(|range| same_set(&range.key, &names)) else {
                let keys: Vec<String> = found.ranges.iter().map(|r| format!("[{}]", r.key.join(", "))).collect();
                return Err(Refusal::new(
                    "LOOKUP_KEY_MISMATCH",
                    format!(
                        "'{table}' has no range key on exactly [{}]; its range keys: {}",
                        names.join(", "),
                        if keys.is_empty() {
                            "none".to_owned()
                        } else {
                            keys.join("; ")
                        }
                    ),
                ));
            };
            Some(match range.kind {
                RangeKind::Date => ValueType::Date,
                RangeKind::DateTime => ValueType::Datetime,
            })
        } else {
            if !found.uniques.iter().any(|unique| same_set(unique, &names)) {
                return Err(Refusal::new(
                    "LOOKUP_NO_UNIQUE_KEY",
                    format!("'{table}' has no unique constraint on exactly [{}]", names.join(", ")),
                ));
            }
            None
        };
        let keys = key_names
            .iter()
            .map(|name| {
                let kind = found.fields.get(*name).map_or(ValueType::Unknown, |f| f.value_type);
                ((*name).to_owned(), kind)
            })
            .collect();
        Ok(LookupSignature {
            result: result.value_type,
            as_of,
            keys,
        })
    }
}

/// Why a call has no statement.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unreadable {
    /// The table or a field is not (or no longer) a lookup table of the tenant.
    Gone,
    /// The call's keys match no range key or unique constraint now.
    NoKey,
}

fn bind_text(value: &Value) -> Option<String> {
    match value {
        Value::String(text) => Some(text.clone()),
        Value::Number(number) => Some(number.to_string()),
        Value::Bool(flag) => Some(flag.to_string()),
        _ => None,
    }
}

/// Where a lookup reads: the table in the tenant's data schema, or in `public` for a system
/// collection.
fn source(tx: &kn_db::TenantTx<'_>, table: &LookupTable) -> Result<sea_query::TableRef, kn_db::DbError> {
    use sea_query::{Alias, IntoIden as _, TableName, TableRef};
    Ok(if table.system {
        TableRef::Table(TableName(None, Alias::new(&table.table).into_iden()), None)
    } else {
        tx.user_table(&table.table)?.table_ref()
    })
}

/// The SELECT of `call` against `table` read from `from` (R7): one point read the constraint's
/// index serves, `LIMIT 2` so a second row is seen (R6). Every name is a column of the tenant's
/// own definition, quoted; every value is a bound parameter cast by its column's type.
pub fn statement(
    table: &LookupTable,
    from: sea_query::TableRef,
    tenant: uuid::Uuid,
    call: &LookupCall,
) -> Result<sea_query::SelectStatement, Unreadable> {
    use sea_query::{Alias, Expr, ExprTrait as _, Func, Query};
    let field = table
        .fields
        .get(&call.field)
        .filter(|f| f.readable)
        .ok_or(Unreadable::Gone)?;
    let names = sorted(&call.keys.iter().map(|(n, _)| n.as_str()).collect::<Vec<_>>());
    let range = match &call.as_of {
        AsOf::Undated => {
            if !table.uniques.iter().any(|unique| same_set(unique, &names)) {
                return Err(Unreadable::NoKey);
            }
            None
        }
        _ => Some(
            table
                .ranges
                .iter()
                .find(|range| same_set(&range.key, &names))
                .ok_or(Unreadable::NoKey)?,
        ),
    };
    let mut select = Query::select();
    select
        .expr_as(
            Func::cust(Alias::new("to_jsonb")).arg(Expr::col(Alias::new(&field.column))),
            Alias::new("value"),
        )
        .expr_as(
            Expr::col(Alias::new("id")).cast_as(Alias::new("text")),
            Alias::new("id"),
        )
        .from(from)
        .and_where(Expr::col(Alias::new("tenant_id")).eq(tenant))
        .limit(2);
    for (name, value) in &call.keys {
        let key = table.fields.get(name).ok_or(Unreadable::Gone)?;
        let value = bind_text(value).ok_or(Unreadable::NoKey)?;
        let typed = Expr::val(value)
            .cast_as(Alias::new("text"))
            .cast_as(Alias::new(key.cast));
        select.and_where(Expr::col(Alias::new(&key.column)).eq(typed));
    }
    if let (Some(range), Some(as_of)) = (range, binds_as_of(&call.as_of)) {
        let column = |name: &str| table.fields.get(name).map(|f| f.column.clone()).ok_or(Unreadable::Gone);
        let (from_column, to_column) = (column(&range.from)?, column(&range.to)?);
        // The expression the constraint was built with (p2/48 R7), so its gist index serves it.
        let (function, bounds, cast) = match range.kind {
            RangeKind::Date => ("daterange", "'[]'", "date"),
            RangeKind::DateTime => ("tstzrange", "'[)'", "timestamptz"),
        };
        let period = Func::cust(Alias::new(function))
            .arg(Expr::col(Alias::new(&from_column)))
            .arg(Expr::col(Alias::new(&to_column)))
            .arg(Expr::cust(bounds));
        let at = Expr::val(as_of.to_owned())
            .cast_as(Alias::new("text"))
            .cast_as(Alias::new(cast));
        select.and_where(Expr::expr(period).binary(sea_query::extension::postgres::PgBinOper::Contains, at));
    }
    Ok(select)
}

fn binds_as_of(as_of: &AsOf) -> Option<&str> {
    match as_of {
        AsOf::Undated => None,
        AsOf::Date(text) | AsOf::Datetime(text) => Some(text),
    }
}

/// The identity of a call within one request: what the dedupe of R9 compares.
fn tuple(call: &LookupCall) -> String {
    let mut keys: Vec<(&String, &Value)> = call.keys.iter().map(|(n, v)| (n, v)).collect();
    keys.sort_by(|a, b| a.0.cmp(b.0));
    format!("{}\u{1}{}\u{1}{:?}\u{1}{keys:?}", call.table, call.field, call.as_of)
}

/// What one read found: the value, the matched row and its version (R37, R38).
#[derive(Clone, Debug, PartialEq)]
pub struct Found {
    /// The field's value in wire form.
    pub value: Value,
    /// The matched row's id.
    pub record: String,
}

#[derive(Debug, Default)]
struct State {
    answers: HashMap<String, HostAnswer>,
    found: HashMap<String, Found>,
    pending: Vec<(String, LookupCall)>,
    /// Calendar functions noted and not yet read (kn-dev spec p10/20 R25).
    calendar_pending: Vec<(String, CalendarCall)>,
    distinct: BTreeSet<String>,
}

/// The host of one request: collects the lookups a pass asks, answers `DECIDE` from the tenant's
/// tables, and keeps every answer so an identical tuple is read once (R9).
#[derive(Debug)]
pub struct Batch {
    state: Mutex<State>,
    decisions: Arc<DecisionTables>,
    limit: usize,
}

impl Batch {
    /// A host with `limit` distinct tuples per request and the tenant's decision tables.
    pub fn new(limit: usize, decisions: Arc<DecisionTables>) -> Arc<Self> {
        Arc::new(Self {
            state: Mutex::new(State::default()),
            decisions,
            limit,
        })
    }

    fn state(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The calls a pass noted and nobody has read yet.
    pub fn take_pending(&self) -> Vec<(String, LookupCall)> {
        std::mem::take(&mut self.state().pending)
    }

    /// The calendar calls a pass noted and nobody has read yet.
    pub fn take_calendar_pending(&self) -> Vec<(String, CalendarCall)> {
        std::mem::take(&mut self.state().calendar_pending)
    }

    /// Records the answer to a noted call.
    pub fn answer(&self, id: &str, answer: HostAnswer, found: Option<Found>) {
        let mut state = self.state();
        state.answers.insert(id.to_owned(), answer);
        if let Some(found) = found {
            state.found.insert(id.to_owned(), found);
        }
    }

    /// What the read of `call` found, for a trace (R37).
    pub fn found(&self, call: &LookupCall) -> Option<Found> {
        self.state().found.get(&tuple(call)).cloned()
    }

    /// Gives every still-pending call the answer `code` (a pass budget ran out).
    pub fn fail_pending(&self, code: &'static str) {
        for (id, _) in self.take_pending() {
            self.answer(&id, HostAnswer::Failed(code), None);
        }
    }
}

impl FormulaHost for Batch {
    fn lookup(&self, call: &LookupCall) -> HostAnswer {
        let id = tuple(call);
        let mut state = self.state();
        if let Some(answer) = state.answers.get(&id) {
            return answer.clone();
        }
        if state.distinct.contains(&id) {
            return HostAnswer::Pending;
        }
        if state.distinct.len() >= self.limit {
            let answer = HostAnswer::Failed("LOOKUP_LIMIT");
            state.answers.insert(id, answer.clone());
            return answer;
        }
        state.distinct.insert(id.clone());
        state.pending.push((id, call.clone()));
        HostAnswer::Pending
    }

    fn decide(&self, call: &DecideCall) -> HostAnswer {
        self.decisions.decide(call)
    }

    fn calendar(&self, call: &CalendarCall) -> HostAnswer {
        let id = format!("calendar\u{1}{call:?}");
        let mut state = self.state();
        if let Some(answer) = state.answers.get(&id) {
            return answer.clone();
        }
        if state.distinct.contains(&id) {
            return HostAnswer::Pending;
        }
        if state.distinct.len() >= self.limit {
            let answer = HostAnswer::Failed("LOOKUP_LIMIT");
            state.answers.insert(id, answer.clone());
            return answer;
        }
        state.distinct.insert(id.clone());
        state.calendar_pending.push((id, call.clone()));
        HostAnswer::Pending
    }
}

/// Reads a calendar function under the request's transaction (kn-dev spec p10/20 R25, R16): the
/// evaluation core lives in core-calendars, which depends on this crate, so it is a port.
pub trait CalendarReader: Send + Sync + std::fmt::Debug {
    /// The answer to `call`: `Found(value)`, or `Failed` with a `CALENDAR_*` code.
    fn read<'a, 'b>(&'a self, tx: &'a mut kn_db::TenantTx<'b>, call: &'a CalendarCall) -> BoxFuture<'a, HostAnswer>
    where
        'b: 'a;

    /// Whether an active calendar has `key` (a literal in a rule is checked when it is saved).
    fn exists<'a, 'b>(&'a self, tx: &'a mut kn_db::TenantTx<'b>, key: &'a str) -> BoxFuture<'a, bool>
    where
        'b: 'a;
}

/// Reads one noted call under `tx` (R6, R7, R10, R11): the tenant's and the binding's own policies
/// apply; the answer is `NotFound` for no row, `Failed` for a defect or a timeout.
pub async fn read(
    tx: &mut kn_db::TenantTx<'_>,
    tables: &LookupTables,
    call: &LookupCall,
    timeout: Duration,
) -> (HostAnswer, Option<Found>) {
    let Some(table) = tables.get(&call.table) else {
        return (HostAnswer::Failed("LOOKUP_UNAVAILABLE"), None);
    };
    let failed = |code: &'static str| (HostAnswer::Failed(code), None);
    let Ok(from) = source(tx, table) else {
        return failed("LOOKUP_UNAVAILABLE");
    };
    let Ok(select) = statement(table, from, tx.tenant().as_uuid(), call) else {
        return failed("LOOKUP_UNAVAILABLE");
    };
    let Ok(savepoint) = tx.savepoint().await else {
        return failed("LOOKUP_UNAVAILABLE");
    };
    let _ = tx.bound_statements(Some(tokio::time::Instant::now() + timeout)).await;
    use sea_query_sqlx::SqlxBinder as _;
    let (text, values) = select.build_sqlx(sea_query::PostgresQueryBuilder);
    let rows = sqlx::QueryBuilder::<sqlx::Postgres>::with_arguments(text, values)
        .build()
        .fetch_all(tx.conn())
        .await
        .map_err(kn_db::DbError::from);
    let _ = tx.bound_statements(None).await;
    match rows {
        Ok(rows) => {
            let _ = tx.release_savepoint(savepoint).await;
            match rows.as_slice() {
                [] => (HostAnswer::NotFound, None),
                [row] => {
                    use sqlx::Row as _;
                    let value: Value = row.try_get("value").unwrap_or(Value::Null);
                    let record: String = row.try_get("id").unwrap_or_default();
                    (HostAnswer::Found(value.clone()), Some(Found { value, record }))
                }
                // R6: two rows is a defect of the key, not a guess.
                _ => {
                    tracing::error!(table = %call.table, "LOOKUP_AMBIGUOUS: two rows match one lookup");
                    failed("LOOKUP_AMBIGUOUS")
                }
            }
        }
        Err(error) => {
            let _ = tx.rollback_to_savepoint(savepoint).await;
            if matches!(error, kn_db::DbError::StatementTimeout) {
                failed("LOOKUP_TIMEOUT")
            } else {
                tracing::error!(table = %call.table, "a lookup could not be read");
                failed("LOOKUP_UNAVAILABLE")
            }
        }
    }
}

/// One lookup outside any formula (the `lookup.evaluate` flow tool, R28): the field of the row of
/// `table` valid on `as_of` (a date or an instant, by the matching range key) or, undated, of the
/// row `keys` name. `Ok(None)` is no row. An error is the formula engine's code for the same
/// failure.
pub async fn evaluate_one(
    tx: &mut kn_db::TenantTx<'_>,
    data: &HostData,
    table: &str,
    field: &str,
    as_of: Option<&str>,
    keys: &serde_json::Map<String, Value>,
) -> Result<Option<Found>, &'static str> {
    let tables = &data.lookups;
    let Some(found) = tables.get(table).filter(|t| t.shared) else {
        return Err("LOOKUP_TABLE_SCOPE");
    };
    let mut names: Vec<String> = keys.keys().cloned().collect();
    names.sort();
    let as_of = match as_of {
        None => AsOf::Undated,
        Some(text) => match found.ranges.iter().find(|r| same_set(&r.key, &names)).map(|r| r.kind) {
            Some(RangeKind::Date) => AsOf::Date(text.to_owned()),
            Some(RangeKind::DateTime) => AsOf::Datetime(text.to_owned()),
            None => return Err("LOOKUP_KEY_MISMATCH"),
        },
    };
    // A null key matches nothing (R4).
    if keys.values().any(Value::is_null) {
        return Ok(None);
    }
    let call = LookupCall {
        table: table.to_owned(),
        field: field.to_owned(),
        as_of,
        keys: keys.iter().map(|(n, v)| (n.clone(), v.clone())).collect(),
    };
    match read(tx, tables, &call, data.limits.timeout).await {
        (HostAnswer::Found(_), Some(found)) => Ok(Some(found)),
        (HostAnswer::NotFound, _) => Ok(None),
        (HostAnswer::Failed(code), _) => Err(code),
        _ => Err("LOOKUP_UNAVAILABLE"),
    }
}

/// Evaluates with `host`, reading what each pass noted, until a pass notes nothing new (at most
/// [`MAX_PASSES`]). `evaluate` runs one synchronous evaluation with the host installed.
pub async fn evaluate_hosted<T>(
    tx: &mut kn_db::TenantTx<'_>,
    tables: &LookupTables,
    calendars: Option<&Arc<dyn CalendarReader>>,
    host: &Arc<Batch>,
    timeout: Duration,
    mut evaluate: impl FnMut(Arc<dyn FormulaHost>) -> T,
) -> T {
    let mut passes = 0;
    loop {
        let result = evaluate(host.clone());
        let pending = host.take_pending();
        let calendar_pending = host.take_calendar_pending();
        if pending.is_empty() && calendar_pending.is_empty() {
            return result;
        }
        passes += 1;
        if passes >= MAX_PASSES {
            for (id, _) in pending.iter() {
                host.answer(id, HostAnswer::Failed("LOOKUP_LIMIT"), None);
            }
            for (id, _) in calendar_pending.iter() {
                host.answer(id, HostAnswer::Failed("LOOKUP_LIMIT"), None);
            }
            return evaluate(host.clone());
        }
        for (id, call) in pending {
            let (answer, found) = read(tx, tables, &call, timeout).await;
            host.answer(&id, answer, found);
        }
        for (id, call) in calendar_pending {
            let answer = match calendars {
                Some(reader) => reader.read(tx, &call).await,
                None => HostAnswer::Failed("CALENDAR_UNAVAILABLE"),
            };
            host.answer(&id, answer, None);
        }
    }
}

/// The capabilities a server surface compiles under (R8): the tenant's lookup and decision
/// catalogs and the limits.
pub fn capabilities(lookups: Arc<LookupTables>, decisions: Arc<DecisionTables>, limits: LookupLimits) -> Capabilities {
    let lookup: Option<Arc<dyn LookupCatalog>> = Some(lookups);
    let decide: Option<Arc<dyn DecideCatalog>> = Some(decisions);
    Capabilities {
        lookup,
        decide,
        max_lookups_per_expression: limits.max_per_expression,
        max_key_fields: limits.max_key_fields,
        // `CollectionFormulas` adds the paths of its own collection (kn-dev spec p8/40).
        related: None,
        pure: false,
        calendar: false,
    }
}

/// What a decision table's signature is to `DECIDE` (kept here so both catalogs sit together).
pub type Signature = DecideSignature;

#[cfg(test)]
mod tests;

/// What a [`Collection`] carries so its formulas may read reference data (R2, R26): the tenant's
/// lookup and decision tables as the registry held them when it resolved the collection.
#[derive(Clone, Debug, Default)]
pub struct HostData {
    /// The reference collections.
    pub lookups: Arc<LookupTables>,
    /// The decision tables.
    pub decisions: Arc<DecisionTables>,
    /// The bounds.
    pub limits: LookupLimits,
    /// Where a calendar function reads (kn-dev spec p10/20 R25); `None` where no calendar can be.
    pub calendars: Option<Arc<dyn CalendarReader>>,
    /// The collections a path through a relationship may reach (kn-dev spec p8/40 R43); `None`
    /// where none is known, and then a stored path reads as null.
    pub related: Option<crate::related::Related>,
    /// The bounds of paths (R44).
    pub related_limits: crate::related::RelatedLimits,
}

impl HostData {
    /// The slot a collection carries.
    pub fn slot(self) -> core_model::HostSlot {
        core_model::HostSlot::of(self)
    }

    /// The data of `collection`, when it was resolved with any.
    pub fn of(collection: &Collection) -> Option<&Self> {
        collection.host_data.get::<Self>()
    }

    /// The capabilities a server surface compiles under.
    pub fn capabilities(&self) -> Capabilities {
        capabilities(self.lookups.clone(), self.decisions.clone(), self.limits)
    }

    /// A host for one request over this data.
    pub fn batch(&self) -> Arc<Batch> {
        Batch::new(self.limits.max_per_request, self.decisions.clone())
    }
}

/// The literal calendar keys `expression` names that no active calendar has (kn-dev spec p10/20
/// R25: a literal is checked when its rule is saved). Empty when the host reads no calendar.
pub async fn unknown_calendars(
    tx: &mut crate::store::Tx<'_, '_>,
    data: Option<&HostData>,
    expression: &str,
    limits: core_formula::Limits,
) -> Vec<core_formula::Diagnostic> {
    let (crate::store::Tx::Tenant(tx), Some(reader)) = (tx, data.and_then(|d| d.calendars.as_ref())) else {
        return Vec::new();
    };
    let Ok(refs) = core_formula::Engine::default().extract_host_refs(expression, limits) else {
        return Vec::new();
    };
    let mut unknown = Vec::new();
    for reference in refs {
        if let core_formula::HostRef::Calendar {
            calendar: Some(key), ..
        } = reference
            && !reader.exists(tx, &key).await
        {
            unknown.push(core_formula::Diagnostic {
                code: "CALENDAR_UNKNOWN".to_owned(),
                message: "No active calendar has the key a calendar function names".to_owned(),
                position: None,
            });
        }
    }
    unknown
}

/// Where a pod finds the reference data of a tenant's formulas: the registries refreshed by
/// `ConfigChanged` (rule 3). Wired once, in `main()`.
pub trait HostSource: Send + Sync + std::fmt::Debug {
    /// The tenant's lookup tables, decision tables and bounds as the registries hold them now.
    fn data(&self, tenant: kn_db::TenantId) -> futures::future::BoxFuture<'_, HostData>;
}

/// Runs `evaluate` as a server surface does (R8, R11): with a host over the collection's reference
/// data when it has any and `tx` is a tenant transaction, else with none (a formula that calls
/// `LOOKUP` then evaluates to `LOOKUP_UNAVAILABLE`). The host reads under `tx`, so the
/// request's own policies bound every read (R11).
pub async fn run<T>(
    tx: &mut crate::store::Tx<'_, '_>,
    data: Option<&HostData>,
    mut evaluate: impl FnMut(Option<Arc<dyn FormulaHost>>) -> T,
) -> T {
    match (tx, data) {
        (crate::store::Tx::Tenant(tx), Some(data))
            if !(data.lookups.is_empty() && data.decisions.is_empty() && data.calendars.is_none()) =>
        {
            let host = data.batch();
            evaluate_hosted(
                tx,
                &data.lookups,
                data.calendars.as_ref(),
                &host,
                data.limits.timeout,
                |host| evaluate(Some(host)),
            )
            .await
        }
        _ => evaluate(None),
    }
}
