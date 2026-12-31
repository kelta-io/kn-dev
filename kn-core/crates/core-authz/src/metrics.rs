//! The write check of `metrics` (kn-dev spec p8/09 R2–R5): a metric holds only what its
//! collection can answer through `_aggregate`, checked against the tenant's metadata as the write
//! finds it.
//!
//! kn-protocol's `metric-definition.v1` states the shapes and annotates every reference with
//! `x-kn-ref` (R6), so the reference guards keep the edges. These rules check what a schema
//! cannot, against the collection's served definition: the collection is a user collection; a
//! measure's field exists, is not a formula and has the type its kind needs; a ratio does not nest;
//! each dimension is distinct, admits `eq` and is not a formula, at most
//! `query.metrics.max-dimensions` of them; `timeField` is a `DATE` or `DATETIME`; every filter
//! (the base one and each ratio side's) holds literals only and parses through the list grammar;
//! `defaultRange` is a preset key when there is a `timeField`. Every problem is one
//! `422 METRIC_INVALID` at its pointer into the item ([`refusal`]); a `format` member that does not
//! fit its kind is `400 formatMismatch`, as wherever a value format is stored (p8/14 R16).
//!
//! The same rules run in a config plan ([`plan_problems`], called by `config_plan`'s
//! computation) against the plan's end state, so `plan_config` shows them before any apply. A missing `format` is filled at
//! stage 6 ([`FormatDefault`]): `percent` for a ratio, else `number`.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, LazyLock};

use core_catalogs::{FieldTypeCatalog, StorageType};
use core_metadata::hooks::{HookContext, HooksBuilder, NormalizeHook, StoredRead, Trigger, ValidatorHook};
use core_metadata::plan_checks::EndState;
use core_metadata::store::{Record, Tx};
use core_metadata::{FieldError, WriteError};
use core_model::{Collection, SystemCollectionRegistry};
use core_query::Operator;
use core_query::grammar::query_field;
use core_storage::definition::UserCollection;
use futures::FutureExt as _;
use futures::future::BoxFuture;
use kn_settings::Settings;
use serde_json::{Map, Value, json};

/// The collection.
pub const METRICS: &str = "metrics";

/// The validator's name in the binding snapshot.
pub const NAME: &str = "metric-rules";

/// The normalize hook that fills a missing `format`.
pub const FORMAT_DEFAULT: &str = "metric-format-default";

/// The code of every problem (R5).
pub const METRIC_INVALID: &str = "METRIC_INVALID";

/// The most dimensions a metric declares (R20).
pub const MAX_DIMENSIONS: &str = "query.metrics.max-dimensions";

const DEFAULT_MAX_DIMENSIONS: u64 = 10;
const IN_MAX: &str = "query.filter.in-max-values";
const DEFAULT_IN_MAX: u64 = 200;

/// The JSON members' schema.
pub const SCHEMA_ID: &str = "https://schemas.kelta.io/kn-protocol/schemas/metadata/metric-definition.v1.schema.json";

/// The JSON members and the `$defs` (or property) that states each one's shape.
const SHAPES: [(&str, &str); 5] = [
    ("measure", "#/$defs/measure"),
    ("filter", "#/$defs/filter"),
    ("dimensions", "#/$defs/dimensions"),
    ("format", "#/$defs/format"),
    ("synonyms", "#/properties/synonyms"),
];

/// The seeded date range presets' keys (kn-protocol `ui/date-range-presets.json`, p2/43 R29).
static PRESETS: LazyLock<BTreeSet<String>> = LazyLock::new(|| {
    let catalog: Value =
        serde_json::from_str(include_str!("../../../../kn-protocol/ui/date-range-presets.json")).unwrap_or_default();
    catalog
        .get("presets")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|preset| preset.get("key").and_then(Value::as_str))
        .map(str::to_owned)
        .collect()
});

/// Whether `key` is a seeded date range preset.
pub fn is_preset(key: &str) -> bool {
    PRESETS.contains(key)
}

/// What the rules read from settings.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Limits {
    /// `query.metrics.max-dimensions`.
    pub max_dimensions: usize,
    /// `query.filter.in-max-values`.
    pub in_max: usize,
}

impl Limits {
    /// The limits of a tenant's settings view.
    pub fn of(view: &kn_settings::View) -> Self {
        Self {
            max_dimensions: usize::try_from(view.u64_or(MAX_DIMENSIONS, DEFAULT_MAX_DIMENSIONS)).unwrap_or(usize::MAX),
            in_max: usize::try_from(view.u64_or(IN_MAX, DEFAULT_IN_MAX)).unwrap_or(usize::MAX),
        }
    }
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            max_dimensions: 10,
            in_max: 200,
        }
    }
}

fn invalid(at: &str, message: impl Into<String>) -> FieldError {
    FieldError::new(at, METRIC_INVALID, message)
}

fn text<'a>(row: &'a Map<String, Value>, field: &str) -> Option<&'a str> {
    row.get(field).and_then(Value::as_str).filter(|value| !value.is_empty())
}

/// The format a metric gets when it names none (R3): `percent` for a ratio, else `number`.
pub fn default_format(measure: Option<&Value>) -> Value {
    let ratio = measure.and_then(|m| m.get("kind")).and_then(Value::as_str) == Some("ratio");
    json!({"kind": if ratio { "percent" } else { "number" }})
}

/// The shapes the JSON members' schemas state, every failure as `METRIC_INVALID` at its pointer,
/// by member (so a member whose shape fails is not also checked against the collection).
fn shapes(row: &Map<String, Value>) -> Vec<(&'static str, Vec<FieldError>)> {
    SHAPES
        .iter()
        .filter_map(|(field, fragment)| row.get(*field).filter(|v| !v.is_null()).map(|v| (*field, fragment, v)))
        .map(|(field, fragment, value)| {
            let errors = core_metadata::theme::shape(field, &format!("{SCHEMA_ID}{fragment}"), value)
                .into_iter()
                .map(|error| {
                    let at = error.field.clone().unwrap_or_else(|| field.to_owned());
                    invalid(&at, format!("{}: {}", error.code(), error.message))
                })
                .collect();
            (field, errors)
        })
        .collect()
}

/// Why `name` cannot be measured, grouped or filtered at all, or `None` when it is a queryable
/// field of `collection`.
fn unusable(collection: &Collection, name: &str) -> Option<String> {
    let Some(field) = collection.field(name).filter(|f| !f.spec.server_only) else {
        return Some(format!("'{name}' is not a field of collection '{}'", collection.name()));
    };
    if field.entry.computed || field.spec.formula.is_some() {
        return Some(format!("Field '{name}' is a formula field, which a metric cannot use"));
    }
    if query_field(collection, name).is_none() {
        return Some(format!("Field '{name}' cannot be queried"));
    }
    None
}

fn numeric(storage: StorageType) -> bool {
    matches!(
        storage,
        StorageType::Integer | StorageType::Float | StorageType::Decimal
    )
}

fn dated(storage: StorageType) -> bool {
    matches!(storage, StorageType::Date | StorageType::Datetime)
}

/// A count, sum, avg, min or max at `at` (R2); `side` when it is one side of a ratio.
fn simple_measure(collection: &Collection, measure: &Value, at: &str, limits: &Limits, errors: &mut Vec<FieldError>) {
    let kind = measure.get("kind").and_then(Value::as_str).unwrap_or_default();
    if let Some(name) = measure.get("field").and_then(Value::as_str) {
        let at = format!("{at}/field");
        if let Some(why) = unusable(collection, name) {
            errors.push(invalid(&at, why));
        } else if let Some(field) = query_field(collection, name) {
            let fits = match kind {
                "sum" | "avg" => numeric(field.storage),
                "min" | "max" => numeric(field.storage) || dated(field.storage),
                _ => true,
            };
            if !fits || field.config.many {
                let needs = if field.type_name == "MONEY" {
                    // Kn-dev spec p10/03 R28: a MONEY amount is summed only currency-closed, which a
                    // metric's whole-field measure cannot state (its field names carry no `.amount`).
                    "a number: a MONEY field is read by `_aggregate` grouped by its currency"
                } else if matches!(kind, "sum" | "avg") {
                    "a number (INTEGER, FLOAT, DECIMAL or a currency's amount)"
                } else {
                    "a number, a DATE or a DATETIME"
                };
                errors.push(invalid(
                    &at,
                    format!("{kind} of field '{name}' ({}) needs {needs}", field.type_name),
                ));
            }
        }
    }
    if let Some(filter) = measure.get("filter").filter(|f| !f.is_null()) {
        filter_problems(collection, filter, &format!("{at}/filter"), limits, errors);
    }
}

/// R2: the measure, or each side of a ratio. A ratio side that is itself a ratio is one error
/// at its `kind`.
fn measure_problems(collection: &Collection, measure: &Value, limits: &Limits, errors: &mut Vec<FieldError>) {
    if measure.get("kind").and_then(Value::as_str) == Some("ratio") {
        for side in ["numerator", "denominator"] {
            if let Some(value) = measure.get(side) {
                simple_measure(collection, value, &format!("measure/{side}"), limits, errors);
            }
        }
    } else {
        simple_measure(collection, measure, "measure", limits, errors);
    }
}

/// The ratio sides that are ratios themselves (R2: a ratio cannot nest).
fn nested(measure: &Value) -> Vec<FieldError> {
    if measure.get("kind").and_then(Value::as_str) != Some("ratio") {
        return Vec::new();
    }
    ["numerator", "denominator"]
        .into_iter()
        .filter(|side| measure.pointer(&format!("/{side}/kind")).and_then(Value::as_str) == Some("ratio"))
        .map(|side| {
            invalid(
                &format!("measure/{side}/kind"),
                "A ratio cannot nest: each side is a count, sum, avg, min or max",
            )
        })
        .collect()
}

/// A filter operand as a list request sends it, or `None` when it is no literal (R4): a `$`
/// value is a binding, `$me` or a relative date, which a metric's meaning cannot depend on.
fn literal(value: &Value) -> Option<String> {
    match value {
        Value::String(text) if text.starts_with('$') => None,
        Value::String(text) => Some(text.clone()),
        Value::Number(number) => Some(number.to_string()),
        Value::Bool(flag) => Some(flag.to_string()),
        _ => None,
    }
}

/// R4: each condition of the typed filter at `at` through the list grammar's own parser, with
/// literal operands only.
fn filter_problems(collection: &Collection, filter: &Value, at: &str, limits: &Limits, errors: &mut Vec<FieldError>) {
    let Some(fields) = filter.as_object() else { return };
    for (name, conditions) in fields {
        let field_at = format!("{at}/{name}");
        if let Some(why) = unusable(collection, name) {
            errors.push(invalid(&field_at, why));
            continue;
        }
        let Some(field) = query_field(collection, name) else {
            continue;
        };
        for (op, value) in conditions.as_object().into_iter().flatten() {
            let op_at = format!("{field_at}/{op}");
            let Some(operator) =
                Operator::parse(op).filter(|o| o.applies_to_field(field.storage, field.config.many, field.codec))
            else {
                errors.push(invalid(
                    &op_at,
                    format!(
                        "Operator '{op}' does not apply to field '{name}' of type {}",
                        field.type_name
                    ),
                ));
                continue;
            };
            let Some(raw) = literal(value) else {
                errors.push(invalid(
                    &op_at,
                    "A metric's filter holds literal values only: no binding, no $me, no relative date",
                ));
                continue;
            };
            let params = [(format!("filter[{name}][{}]", operator.as_str()), raw)];
            if core_query::grammar::filters(&params, collection, limits.in_max).is_err() {
                errors.push(invalid(
                    &op_at,
                    format!("The value is not one a list request of field '{name}' can send"),
                ));
            }
        }
    }
}

/// R3: at most `max-dimensions`, distinct, each admitting `eq` and not a formula.
fn dimension_problems(collection: &Collection, dimensions: &[Value], limits: &Limits, errors: &mut Vec<FieldError>) {
    if dimensions.len() > limits.max_dimensions {
        errors.push(invalid(
            "dimensions",
            format!("A metric declares at most {} dimensions", limits.max_dimensions),
        ));
    }
    let mut seen = BTreeSet::new();
    for (index, dimension) in dimensions.iter().enumerate() {
        let Some(name) = dimension.get("field").and_then(Value::as_str) else {
            continue;
        };
        let at = format!("dimensions/{index}/field");
        if !seen.insert(name) {
            errors.push(invalid(&at, format!("Dimension '{name}' is declared twice")));
            continue;
        }
        if let Some(why) = unusable(collection, name) {
            errors.push(invalid(&at, why));
        } else if let Some(field) = query_field(collection, name)
            && !Operator::Eq.applies_to_field(field.storage, field.config.many, field.codec)
        {
            errors.push(invalid(
                &at,
                format!(
                    "Field '{name}' of type {} does not admit eq, so it cannot be a dimension",
                    field.type_name
                ),
            ));
        }
    }
}

/// Every problem of metric `row` against `collection`, its collection's served definition
/// (`None`: the row names no user collection). Pure, so the unit tests need no database.
pub fn problems(collection: Option<&Collection>, row: &Map<String, Value>, limits: &Limits) -> Vec<FieldError> {
    let mut errors = Vec::new();
    let measure = row.get("measure").filter(|m| !m.is_null());
    let nesting = measure.map(nested).unwrap_or_default();
    let mut failed = BTreeSet::new();
    for (field, shape) in shapes(row) {
        if shape.is_empty() {
            continue;
        }
        failed.insert(field);
        // A nested ratio is named as one problem, not as the oneOf it fails.
        if field == "measure" && !nesting.is_empty() {
            continue;
        }
        errors.extend(shape);
    }
    errors.extend(nesting);
    // Kn-dev spec p8/14 R16: the format's members fit its kind.
    if let Some(format) = row
        .get("format")
        .filter(|f| f.is_object() && !failed.contains("format"))
    {
        errors.extend(core_metadata::value_display::format_problems("format", format));
    }
    let Some(collection) = collection else {
        if let Some(name) = text(row, "collection") {
            errors.push(invalid(
                "collection",
                format!("'{name}' is not a user collection: a metric measures one"),
            ));
        }
        return errors;
    };
    if let Some(measure) = measure.filter(|_| !failed.contains("measure")) {
        measure_problems(collection, measure, limits, &mut errors);
    }
    if let Some(filter) = row.get("filter").filter(|f| !f.is_null() && !failed.contains("filter")) {
        filter_problems(collection, filter, "filter", limits, &mut errors);
    }
    if !failed.contains("dimensions") {
        let dimensions = row
            .get("dimensions")
            .and_then(Value::as_array)
            .map(Vec::as_slice)
            .unwrap_or_default();
        dimension_problems(collection, dimensions, limits, &mut errors);
    }
    if let Some(name) = text(row, "timeField") {
        if let Some(why) = unusable(collection, name) {
            errors.push(invalid("timeField", why));
        } else if let Some(field) = query_field(collection, name)
            && !dated(field.storage)
        {
            errors.push(invalid(
                "timeField",
                format!(
                    "Field '{name}' is {}; a metric's timeField is a DATE or DATETIME",
                    field.type_name
                ),
            ));
        }
        if let Some(range) = text(row, "defaultRange")
            && !is_preset(range)
        {
            errors.push(invalid("defaultRange", format!("'{range}' is not a date range preset")));
        }
    }
    errors
}

/// A direct write's answer to `problems` (R5): `422` with every `METRIC_INVALID`. Without one, the
/// rest (`formatMismatch`, p8/14 R16) stay the pipeline's field errors, `400`.
fn refusal(problems: Vec<FieldError>) -> Result<Vec<FieldError>, WriteError> {
    let (invalid, rest): (Vec<_>, Vec<_>) = problems.into_iter().partition(|e| e.code() == METRIC_INVALID);
    if invalid.is_empty() {
        Ok(rest)
    } else {
        Err(WriteError::Rule(invalid))
    }
}

/// The served definition of the tenant's user collection `name`; `None` when no user collection
/// has the name (a system collection included).
async fn user_collection(
    registry: &SystemCollectionRegistry,
    tx: &mut Tx<'_, '_>,
    name: &str,
) -> Result<Option<Collection>, WriteError> {
    let catalog = core_metadata::fields::tenant_catalog(registry, tx).await?;
    let Tx::Tenant(tenant) = tx else {
        return Ok(None);
    };
    let Some(mut user) = core_storage::definition::load_by_name(tenant, name, false).await? else {
        return Ok(None);
    };
    user.field_types = catalog.entries().cloned().collect();
    user.resolve(registry)
        .map(Some)
        .map_err(|errors| WriteError::Internal(errors.join("; ")))
}

/// Every problem of `row` in the write's transaction.
async fn check(
    registry: &SystemCollectionRegistry,
    tx: &mut Tx<'_, '_>,
    row: &Map<String, Value>,
    limits: &Limits,
) -> Result<Vec<FieldError>, WriteError> {
    let collection = match text(row, "collection") {
        Some(name) => user_collection(registry, tx, name).await?,
        None => None,
    };
    Ok(problems(collection.as_ref(), row, limits))
}

/// R5 in a config plan (spec p2/31): the problems of each `metrics` item the plan writes, as
/// `(item, problems)`, against the plan's end state `end` (kn-dev spec p8/17 R10): a metric may
/// name a collection or a field the same plan adds, and not one it removes. `items` are the desired
/// item forms that differ from the tenant's.
///
/// # Errors
/// A read of the tenant's metadata failed.
pub async fn plan_problems(
    registry: &SystemCollectionRegistry,
    settings: &Settings,
    tx: &mut kn_db::TenantTx<'_>,
    end: &EndState<'_>,
    items: Vec<(String, Map<String, Value>)>,
) -> Result<Vec<(String, Vec<FieldError>)>, WriteError> {
    if items.is_empty() {
        return Ok(Vec::new());
    }
    let view = settings
        .tenant(tx.tenant())
        .await
        .map_err(|e| WriteError::Internal(e.to_string()))?;
    let limits = Limits::of(&view);
    let stored: BTreeMap<String, UserCollection> = core_storage::definition::load_all(tx)
        .await?
        .into_iter()
        .map(|collection| (collection.name.clone(), collection))
        .collect();
    let catalog = core_metadata::fields::tenant_catalog(registry, &mut Tx::Tenant(tx)).await?;
    let mut found = Vec::new();
    for (key, mut row) in items {
        if row.get("format").is_none_or(Value::is_null) {
            row.insert("format".into(), default_format(row.get("measure")));
        }
        let errors = end_problems(registry, &catalog, &stored, end, &row, &limits);
        if !errors.is_empty() {
            found.push((key, errors));
        }
    }
    Ok(found)
}

/// Every problem of `row` against its collection at the plan's end state. A metric of a collection
/// that has a field of a type the plan itself writes, or whose planned definition does not resolve,
/// is judged at apply, as a validation rule is (`rules::plan_problems`): the first is not known yet,
/// the second is the field's own problem.
fn end_problems(
    registry: &SystemCollectionRegistry,
    catalog: &FieldTypeCatalog,
    stored: &BTreeMap<String, UserCollection>,
    end: &EndState<'_>,
    row: &Map<String, Value>,
    limits: &Limits,
) -> Vec<FieldError> {
    let Some(mut user) = text(row, "collection").and_then(|name| end.collection(name, stored)) else {
        return problems(None, row, limits);
    };
    if user
        .fields
        .iter()
        .any(|field| end.writes("field-types", &field.type_key))
    {
        return Vec::new();
    }
    user.field_types = catalog.entries().cloned().collect();
    match user.resolve(registry) {
        Ok(collection) => problems(Some(&collection), row, limits),
        Err(_) => Vec::new(),
    }
}

/// The `metrics` write check, bound before the reference guards.
pub struct Rules(Settings);

impl std::fmt::Debug for Rules {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Rules").finish_non_exhaustive()
    }
}

/// Fills a missing `format` (R3) at stage 6, so the stored row always names one.
#[derive(Debug, Default)]
pub struct FormatDefault;

impl Rules {
    /// Binds the format default and the write check on `metrics`.
    pub fn bind(builder: HooksBuilder, settings: &Settings) -> HooksBuilder {
        builder
            .normalize(METRICS, FORMAT_DEFAULT, Arc::new(FormatDefault))
            .validator(METRICS, NAME, Arc::new(Self(settings.clone())))
    }
}

impl NormalizeHook for FormatDefault {
    fn normalize<'a>(
        &'a self,
        _context: HookContext<'a>,
        before: Option<&'a Record>,
        body: &'a mut Record,
    ) -> Result<(), WriteError> {
        let missing = match before {
            None => body.get("format").is_none_or(Value::is_null),
            Some(_) => body.get("format").is_some_and(Value::is_null),
        };
        if missing {
            let measure = body
                .get("measure")
                .or_else(|| before.and_then(|row| row.get("measure")));
            let format = default_format(measure);
            body.insert("format".into(), format);
        }
        Ok(())
    }

    fn reads(&self, _collection: &Collection) -> Vec<StoredRead> {
        // An update that clears `format` fills it from the stored measure.
        vec![StoredRead::new(Trigger::Field("format".into()), METRICS, "measure")]
    }
}

impl ValidatorHook for Rules {
    fn validate<'a>(
        &'a self,
        context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        _before: Option<&'a Record>,
        after: &'a Record,
    ) -> BoxFuture<'a, Result<Vec<FieldError>, WriteError>> {
        async move {
            let Some(tenant) = tx.tenant() else {
                return Err(WriteError::Internal("a metric write needs a tenant".into()));
            };
            let view = self
                .0
                .tenant(tenant)
                .await
                .map_err(|e| WriteError::Internal(e.to_string()))?;
            refusal(check(context.registry, tx, after, &Limits::of(&view)).await?)
        }
        .boxed()
    }

    fn reads(&self, _collection: &Collection) -> Vec<StoredRead> {
        // `after` holds the stored row on an update that does not send every field; a save checks
        // it against its collection's served definition.
        [Trigger::AnyCreate, Trigger::AnyUpdate]
            .iter()
            .flat_map(|trigger| {
                let mut reads = StoredRead::each(
                    trigger,
                    "fields",
                    &["name", "columnName", "fieldType", "active", "referenceTarget"],
                );
                reads.extend(StoredRead::each(
                    trigger,
                    "field-types",
                    &["key", "computed", "storageType", "companions"],
                ));
                reads.extend(StoredRead::each(
                    trigger,
                    METRICS,
                    &[
                        "collection",
                        "measure",
                        "filter",
                        "timeField",
                        "dimensions",
                        "format",
                        "defaultRange",
                        "synonyms",
                    ],
                ));
                reads.push(StoredRead::new(trigger.clone(), "collections", "name"));
                reads
            })
            .collect()
    }
}

#[cfg(test)]
mod tests;
