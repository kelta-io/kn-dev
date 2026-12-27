//! The rules of `list-views` (spec p2/28): a saved view holds only what a list request of its
//! collection can send.
//!
//! kn-protocol's `list-view-columns.v1`, `list-view-filters.v1`, `list-view-sort.v1` and
//! `list-view-modes.v1` state the shapes, and the reference guards check that each field name is
//! a field of the view's collection (G1) and keep the edges a shared view holds (G2). These rules
//! check what a schema cannot, against the collection's served definition: each filter through
//! the list grammar's own parser, each sort and `groupBy` field is sortable, each mode field has
//! the type its mode needs, `pageSize` against `ui.list.page-sizes`, one default per collection
//! and owner (`409 DEFAULT_VIEW_EXISTS`), and a user's view count per collection.

use std::sync::Arc;

use core_metadata::hooks::{HookContext, HooksBuilder, StoredRead, Trigger, ValidatorHook};
use core_metadata::store::{self, Record, Tx};
use core_metadata::{FieldError, WriteError};
use core_model::Collection;
use core_query::Operator;
use core_query::grammar::query_field;
use core_views::relative;
use futures::FutureExt as _;
use futures::future::BoxFuture;
use kn_settings::Settings;
use serde_json::{Map, Value, json};
use uuid::Uuid;

/// The collection.
pub const LIST_VIEWS: &str = "list-views";

/// The hook name in the binding snapshot.
pub const NAME: &str = "list-view-rules";

/// The code of a second default for one collection and owner (R6).
pub const DEFAULT_VIEW_EXISTS: &str = "DEFAULT_VIEW_EXISTS";

/// The pager's page sizes; a view's `pageSize` may be 1 to the largest.
pub const PAGE_SIZES: &str = "ui.list.page-sizes";

/// A user's views per collection (P6).
pub const MAX_PERSONAL: &str = "ui.list-views.max-personal-per-collection";

const DEFAULT_PAGE_SIZES: [u64; 4] = [10, 25, 50, 100];
const DEFAULT_MAX_PERSONAL: u64 = 50;
const IN_MAX: &str = "query.filter.in-max-values";
const DEFAULT_IN_MAX: u64 = 200;

/// A condition, sort or field the list cannot use.
const QUERY: &str = "query";
/// `400`: a `columnDisplay` key that is not a column (kn-dev spec p8/14 R24).
pub const COLUMN_UNKNOWN: &str = "columnUnknown";
/// A mode field of the wrong type, or a mode with no field to use.
const MODE_FIELD: &str = "modeField";
/// A user past the limit of views per collection.
const LIMIT: &str = "limit";

/// The JSON fields and their schemas.
const SHAPES: [(&str, &str); 5] = [
    (
        "columns",
        "https://schemas.kelta.io/kn-protocol/schemas/ui/list-view-columns.v1.schema.json",
    ),
    (
        "filters",
        "https://schemas.kelta.io/kn-protocol/schemas/ui/list-view-filters.v1.schema.json",
    ),
    (
        "sort",
        "https://schemas.kelta.io/kn-protocol/schemas/ui/list-view-sort.v1.schema.json",
    ),
    (
        "modeConfig",
        "https://schemas.kelta.io/kn-protocol/schemas/ui/list-view-modes.v1.schema.json",
    ),
    (
        "columnDisplay",
        "https://schemas.kelta.io/kn-protocol/schemas/ui/column-display.v1.schema.json",
    ),
];

/// The field a mode needs: its section, its attribute, the types it takes, and whether the mode
/// needs one at all (gallery falls back to placeholders).
const MODE_FIELDS: [(&str, &str, &[&str], bool); 3] = [
    ("kanban", "laneField", &["PICKLIST"], true),
    ("calendar", "dateField", &DATE_TYPES, true),
    ("gallery", "imageField", &["URL"], false),
];

/// A code of [`end_date_field_problem`] (kn-dev spec p8/31 R12).
const INVALID: &str = "invalid";
/// The types a calendar places a record by.
const DATE_TYPES: [&str; 2] = ["DATE", "DATETIME"];

/// What the rules read from settings.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Limits {
    /// The largest `ui.list.page-sizes` value.
    pub page_max: u64,
    /// `query.filter.in-max-values`.
    pub in_max: usize,
}

fn text<'a>(row: &'a Record, field: &str) -> Option<&'a str> {
    row.get(field).and_then(Value::as_str).filter(|value| !value.is_empty())
}

fn uuid(row: &Record, field: &str) -> Option<Uuid> {
    text(row, field).and_then(|value| Uuid::parse_str(value).ok())
}

fn items<'a>(row: &'a Record, field: &str) -> &'a [Value] {
    row.get(field)
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or_default()
}

/// The field's type as the catalog names it, when the collection serves it.
fn type_of<'c>(collection: &'c Collection, name: &str) -> Option<&'c str> {
    collection
        .field(name)
        .filter(|field| !field.spec.server_only)
        .map(|field| field.spec.type_key.as_str())
}

/// Whether the list can sort or group by `name`. An unknown name is the reference guard's.
fn sortable(collection: &Collection, name: &str) -> Option<bool> {
    collection.field(name)?;
    Some(query_field(collection, name).is_some_and(|field| !field.config.many))
}

/// A filter's operand as a list request sends it, or `None` when no request could.
fn operand(value: &Value, op: Operator, many: bool) -> Option<String> {
    match value {
        Value::String(text) => Some(text.clone()),
        Value::Number(number) => Some(number.to_string()),
        Value::Bool(flag) => Some(flag.to_string()),
        Value::Array(values) if many && op != Operator::Contains => serde_json::to_string(values).ok(),
        Value::Array(values) if op == Operator::In => values
            .iter()
            .map(|value| operand(value, op, false).filter(|text| !text.contains(',')))
            .collect::<Option<Vec<_>>>()
            .map(|parts| parts.join(",")),
        _ => None,
    }
}

/// A token's code (kn-dev spec p8/18 R11, the code of spec p3/12 C10).
const INVALID_TOKEN: &str = relative::INVALID_TOKEN;

/// Whether `value` is meant as a relative value: an object with a `$` member.
fn tokenish(value: &Value) -> bool {
    value
        .as_object()
        .is_some_and(|members| members.keys().any(|key| key.starts_with('$')))
}

/// What a token on field `name` with operator `op` means: `None` when `value` holds none, else
/// the stand-in literal the list grammar parses in its place, or why it may not stand there
/// (kn-dev spec p8/18 R10–R12). A token is never an item of a list.
fn token_problem(collection: &Collection, name: &str, op: &str, value: &Value) -> Option<Result<Value, &'static str>> {
    if let Some(items) = value.as_array() {
        return items
            .iter()
            .any(tokenish)
            .then_some(Err("A relative value is never an item of a list"));
    }
    if !tokenish(value) {
        return None;
    }
    // Kn-dev spec p9/13 R5: `id` is a kind of its own, judged like any field.
    let kind = if name == relative::ID_FIELD {
        relative::FieldKind::id_of(collection.name())
    } else {
        let field = collection.field(name)?;
        relative::FieldKind::of(
            &field.spec.type_key,
            field.spec.reference.as_ref().map(core_model::ReferenceSpec::target),
        )
    };
    if let Some(message) = relative::problem(value, kind, op) {
        return Some(Err(message));
    }
    Some(Ok(match kind {
        relative::FieldKind::Date => json!("2000-01-01"),
        relative::FieldKind::DateTime => json!("2000-01-01T00:00:00Z"),
        relative::FieldKind::UserLookup => json!(
            collection
                .prefixes
                .wire("users", "00000000-0000-4000-8000-000000000000")
        ),
        relative::FieldKind::OrgNodeLookup | relative::FieldKind::Id { org_nodes: true } => json!(
            collection
                .prefixes
                .wire("org-nodes", "00000000-0000-4000-8000-000000000000")
        ),
        _ => json!("00000000-0000-4000-8000-000000000000"),
    }))
}

/// Each filter through the list grammar's own parser (spec p2/28 → The config type): an
/// operator that does not exist or does not apply is at `op`, a value the parser refuses at
/// `value`.
fn filter_problems(collection: &Collection, filters: &[Value], in_max: usize, errors: &mut Vec<FieldError>) {
    for (index, filter) in filters.iter().enumerate() {
        let (Some(name), Some(op)) = (
            filter.get("field").and_then(Value::as_str),
            filter.get("op").and_then(Value::as_str),
        ) else {
            continue;
        };
        let at = |part: &str| format!("filters/{index}/{part}");
        if collection.field(name).is_none() {
            // Kn-dev spec p9/13 R5: a token on `id` is judged, never skipped as untyped.
            if name == relative::ID_FIELD
                && let Some(Err(message)) =
                    token_problem(collection, name, op, filter.get("value").unwrap_or(&Value::Null))
            {
                errors.push(FieldError::new(&at("value"), INVALID_TOKEN, message));
            }
            continue;
        }
        let Some(field) = query_field(collection, name) else {
            errors.push(FieldError::new(
                &at("field"),
                QUERY,
                format!("Field '{name}' cannot be filtered"),
            ));
            continue;
        };
        let value = filter.get("value").unwrap_or(&Value::Null);
        // Kn-dev spec p8/18 R12: a relative value stands where R11 says (its operator included),
        // then a stand-in literal of the field's type runs through the parser, so a token passes
        // exactly where a literal would.
        let stand_in = match token_problem(collection, name, op, value) {
            Some(Err(message)) => {
                errors.push(FieldError::new(&at("value"), INVALID_TOKEN, message));
                continue;
            }
            Some(Ok(literal)) => Some(literal),
            None => None,
        };
        let value = stand_in.as_ref().unwrap_or(value);
        let Some(operator) =
            Operator::parse(op).filter(|o| o.applies_to_field(field.storage, field.config.many, field.codec))
        else {
            errors.push(FieldError::new(
                &at("op"),
                QUERY,
                format!(
                    "Operator '{op}' does not apply to field '{name}' of type {}",
                    field.type_name
                ),
            ));
            continue;
        };
        let refused = match operand(value, operator, field.config.many) {
            None => true,
            Some(raw) => {
                let params = [(format!("filter[{name}][{}]", operator.as_str()), raw)];
                core_query::grammar::filters(&params, collection, in_max).is_err()
            }
        };
        if refused {
            errors.push(FieldError::new(
                &at("value"),
                QUERY,
                format!("The value is not one a list request of field '{name}' can send"),
            ));
        }
    }
}

/// Every problem of `row` against its collection's served definition, besides the shapes and
/// the references. Pure, so the unit tests need no database.
pub fn problems(collection: &Collection, row: &Record, limits: &Limits) -> Vec<FieldError> {
    let mut errors = Vec::new();
    let columns = items(row, "columns");
    for (index, column) in columns.iter().enumerate() {
        if columns[..index].contains(column) {
            errors.push(FieldError::new(
                &format!("columns/{index}"),
                "uniqueItems",
                "A column is listed once",
            ));
        }
    }
    filter_problems(collection, items(row, "filters"), limits.in_max, &mut errors);
    for (index, level) in items(row, "sort").iter().enumerate() {
        if let Some(name) = level.get("field").and_then(Value::as_str)
            && sortable(collection, name) == Some(false)
        {
            errors.push(FieldError::new(
                &format!("sort/{index}/field"),
                QUERY,
                format!("Field '{name}' cannot be sorted"),
            ));
        }
    }
    if let Some(name) = text(row, "groupBy")
        && sortable(collection, name) == Some(false)
    {
        errors.push(FieldError::new(
            "groupBy",
            QUERY,
            format!("Field '{name}' cannot be grouped by"),
        ));
    }
    if let Some(size) = row.get("pageSize").and_then(Value::as_u64)
        && size > limits.page_max
    {
        errors.push(FieldError::new(
            "pageSize",
            "maximum",
            format!("A page holds at most {} rows", limits.page_max),
        ));
    }
    column_display_problems(collection, row, columns, &mut errors);
    let mode = text(row, "mode").unwrap_or("table");
    let config = row.get("modeConfig");
    for (section, attribute, types, needed) in MODE_FIELDS {
        let named = config
            .and_then(|c| c.get(section))
            .and_then(|s| s.get(attribute))
            .and_then(Value::as_str);
        match named {
            Some(name) => {
                if let Some(found) = type_of(collection, name)
                    && !types.contains(&found)
                {
                    errors.push(FieldError::new(
                        &format!("modeConfig/{section}/{attribute}"),
                        MODE_FIELD,
                        format!("Field '{name}' is {found}; {section} needs {}", types.join(" or ")),
                    ));
                }
            }
            None if needed && mode == section => {
                let usable = collection
                    .fields
                    .iter()
                    // `erasedAt` (kn-dev spec p10/08 R36) is on every collection and is no date to plan by.
                    .any(|f| {
                        !f.audit
                            && !f.spec.server_only
                            && f.spec.name != core_model::tree::ERASED_AT_FIELD
                            && types.contains(&f.spec.type_key.as_str())
                    });
                if !usable {
                    errors.push(FieldError::new(
                        "mode",
                        MODE_FIELD,
                        format!("The {section} mode needs a {} field", types.join(" or ")),
                    ));
                }
            }
            None => {}
        }
    }
    errors.extend(end_date_field_problem(collection, config));
    line_field_problems(config, &mut errors);
    errors
}

/// Kn-dev spec p8/36 R23: `split.lineFields` names each field once, as `columns` does. The schema
/// holds the count, and the reference guard the names.
fn line_field_problems(config: Option<&Value>, errors: &mut Vec<FieldError>) {
    let names = config
        .and_then(|config| config.get("split")?.get("lineFields")?.as_array())
        .map(Vec::as_slice)
        .unwrap_or_default();
    for (index, name) in names.iter().enumerate() {
        if names[..index].contains(name) {
            errors.push(FieldError::new(
                &format!("modeConfig/split/lineFields/{index}"),
                "uniqueItems",
                "A field is listed once",
            ));
        }
    }
}

/// Kn-dev spec p8/31 R12: `calendar.endDateField` is a `DATE` or `DATETIME` field, of `dateField`'s
/// type and not `dateField` itself. An unknown name is the reference guard's.
fn end_date_field_problem(collection: &Collection, config: Option<&Value>) -> Option<FieldError> {
    let calendar = config?.get("calendar")?;
    let end = calendar.get("endDateField")?.as_str()?;
    let found = type_of(collection, end)?;
    let start = calendar.get("dateField").and_then(Value::as_str);
    let message = if !DATE_TYPES.contains(&found) {
        format!("Field '{end}' is {found}; endDateField needs DATE or DATETIME")
    } else if start == Some(end) {
        format!("Field '{end}' is the dateField; endDateField is another field")
    } else {
        let start = type_of(collection, start?).filter(|start| *start != found)?;
        format!("Field '{end}' is {found}; endDateField takes dateField's type, {start}")
    };
    Some(FieldError::new("modeConfig/calendar/endDateField", INVALID, message))
}

/// Kn-dev spec p8/14 R24, R16, R18, R21, R22: each `columnDisplay` key is one of the columns
/// (`columnUnknown`), and its display fits the column's field as a field's own display does.
fn column_display_problems(collection: &Collection, row: &Record, columns: &[Value], errors: &mut Vec<FieldError>) {
    use core_metadata::value_display as display;
    let Some(entries) = row.get("columnDisplay").and_then(Value::as_object) else {
        return;
    };
    for (key, entry) in entries {
        let at = format!("columnDisplay/{key}");
        if !columns.iter().any(|column| column.as_str() == Some(key)) {
            errors.push(FieldError::new(
                &at,
                COLUMN_UNKNOWN,
                format!("'{key}' is not a column of the view"),
            ));
            continue;
        }
        let field = collection.field(key).filter(|field| !field.spec.server_only);
        if let Some(format) = entry.get("format").filter(|f| f.is_object()) {
            errors.extend(match field {
                Some(field) => display::field_format_problems(&format!("{at}/format"), format, field),
                None => display::format_problems(&format!("{at}/format"), format),
            });
        }
        if entry.get("valueIcon").is_some_and(|v| !v.is_null()) && field.is_some_and(|f| !display::takes_flag(&f.entry))
        {
            errors.push(display::mismatch(
                &format!("{at}/valueIcon"),
                "Only a text or picklist field takes a flag",
            ));
        }
        if let Some(rules) = entry.get("rules") {
            errors.extend(display::rule_problems(
                &at,
                collection,
                rules,
                core_formula::Limits::default(),
            ));
        }
    }
}

/// The shapes the JSON fields' schemas state. A column listed twice is reported by its index,
/// and a filter value meant as a relative value by the token check alone (`invalidToken`).
fn shapes(row: &Record) -> Vec<FieldError> {
    let token_values: Vec<String> = items(row, "filters")
        .iter()
        .enumerate()
        .filter(|(_, filter)| filter.get("value").is_some_and(tokenish))
        .map(|(index, _)| format!("filters/{index}/value"))
        .collect();
    SHAPES
        .iter()
        .filter_map(|(field, id)| row.get(*field).filter(|v| !v.is_null()).map(|v| (field, id, v)))
        .flat_map(|(field, id, value)| core_metadata::theme::shape(field, id, value))
        .filter(|error| !(error.code() == "uniqueItems" && error.field.as_deref() == Some("columns")))
        .filter(|error| {
            !error
                .field
                .as_deref()
                .is_some_and(|at| token_values.iter().any(|token| at.starts_with(token.as_str())))
        })
        .collect()
}

fn tenant_of(tx: &Tx<'_, '_>) -> Result<kn_db::TenantId, WriteError> {
    tx.tenant()
        .ok_or_else(|| WriteError::Internal("a list view write needs a tenant".into()))
}

const DEFAULT_OF: &str = "SELECT id FROM list_view WHERE tenant_id = $1 AND collection_id = $2 \
     AND owner_id IS NOT DISTINCT FROM $3 AND is_default AND id IS DISTINCT FROM $4 ORDER BY id LIMIT 1";
const OWNED: &str = "SELECT count(*) FROM list_view WHERE tenant_id = $1 AND collection_id = $2 AND owner_id = $3";

/// The rules, bound before the reference guards.
pub struct Rules(Settings);

impl std::fmt::Debug for Rules {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Rules").finish_non_exhaustive()
    }
}

impl Rules {
    /// Binds the rules on `list-views`.
    pub fn bind(builder: HooksBuilder, settings: &Settings) -> HooksBuilder {
        builder.validator(LIST_VIEWS, NAME, Arc::new(Self(settings.clone())))
    }

    async fn view(&self, tx: &Tx<'_, '_>) -> Result<kn_settings::View, WriteError> {
        self.0
            .tenant(tenant_of(tx)?)
            .await
            .map_err(|e| WriteError::Internal(e.to_string()))
    }

    /// The served definition of the view's collection; `None` for a system collection, which
    /// has no list of its own to save.
    async fn collection(
        context: &HookContext<'_>,
        tx: &mut Tx<'_, '_>,
        id: Uuid,
    ) -> Result<Option<Collection>, WriteError> {
        let catalog = core_metadata::fields::tenant_catalog(context.registry, tx).await?;
        let Tx::Tenant(tenant) = tx else {
            return Ok(None);
        };
        let Some(mut user) = core_storage::definition::load_one(tenant, id).await? else {
            return Ok(None);
        };
        user.field_types = catalog.entries().cloned().collect();
        user.resolve(context.registry)
            .map(Some)
            .map_err(|errors| WriteError::Internal(errors.join("; ")))
    }

    /// R6 and P6, one writer at a time per collection and owner.
    async fn counts(
        context: &HookContext<'_>,
        tx: &mut Tx<'_, '_>,
        before: Option<&Record>,
        after: &Record,
        collection: Uuid,
        limit: u64,
    ) -> Result<Vec<FieldError>, WriteError> {
        let owner = uuid(after, "ownerId");
        let id = before.and_then(|row| uuid(row, "id"));
        let scope = owner.map_or_else(|| "shared".to_owned(), |owner| owner.to_string());
        store::advisory_lock(tx, &format!("{LIST_VIEWS}:{collection}:{scope}")).await?;
        let tenant = tenant_of(tx)?.as_uuid();
        let Tx::Tenant(conn) = tx else {
            return Ok(Vec::new());
        };
        if after.get("isDefault").and_then(Value::as_bool) == Some(true) {
            let existing: Option<Uuid> = sqlx::query_scalar(DEFAULT_OF)
                .bind(tenant)
                .bind(collection)
                .bind(owner)
                .bind(id)
                .fetch_optional(conn.conn())
                .await?;
            if let Some(existing) = existing {
                let existing = context.pipeline.wire_id(LIST_VIEWS, existing);
                return Err(WriteError::Conflict {
                    code: DEFAULT_VIEW_EXISTS,
                    detail: format!("The collection already has a default view: '{existing}'"),
                    meta: Map::from_iter([("existing".to_owned(), json!(existing))]),
                });
            }
        }
        if let (Some(owner), None) = (owner, before) {
            let held: i64 = sqlx::query_scalar(OWNED)
                .bind(tenant)
                .bind(collection)
                .bind(owner)
                .fetch_one(conn.conn())
                .await?;
            if u64::try_from(held).unwrap_or(u64::MAX) >= limit {
                return Ok(vec![FieldError {
                    field: None,
                    code: Some(LIMIT.to_owned()),
                    message: format!("A user can save at most {limit} views of one collection"),
                    meta: Map::from_iter([("limit".to_owned(), json!(limit))]),
                }]);
            }
        }
        Ok(Vec::new())
    }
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
            let mut errors = shapes(after);
            let Some(parent) = uuid(after, "collectionId").filter(|_| matches!(tx, Tx::Tenant(_))) else {
                return Ok(errors);
            };
            let Some(collection) = Self::collection(&context, tx, parent).await? else {
                errors.push(FieldError::new(
                    "collectionId",
                    QUERY,
                    "List views apply to user collections only",
                ));
                return Ok(errors);
            };
            let view = self.view(tx).await?;
            let page_max = view
                .get::<Vec<u64>>(PAGE_SIZES)
                .ok()
                .and_then(|sizes| sizes.into_iter().max())
                .unwrap_or(DEFAULT_PAGE_SIZES[DEFAULT_PAGE_SIZES.len() - 1]);
            let in_max = usize::try_from(view.u64_or(IN_MAX, DEFAULT_IN_MAX)).unwrap_or(usize::MAX);
            errors.extend(problems(&collection, after, &Limits { page_max, in_max }));
            if errors.is_empty() {
                let limit = view.u64_or(MAX_PERSONAL, DEFAULT_MAX_PERSONAL);
                errors.extend(Self::counts(&context, tx, before, after, parent, limit).await?);
            }
            Ok(errors)
        }
        .boxed()
    }

    fn reads(&self, _collection: &Collection) -> Vec<StoredRead> {
        // `after` holds the stored row on an update that does not send every field; a save
        // checks it against its collection's definition and counts the owner's rows.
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
                    LIST_VIEWS,
                    &[
                        "collectionId",
                        "columns",
                        "columnDisplay",
                        "filters",
                        "groupBy",
                        "isDefault",
                        "mode",
                        "modeConfig",
                        "ownerId",
                        "pageSize",
                        "sort",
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
