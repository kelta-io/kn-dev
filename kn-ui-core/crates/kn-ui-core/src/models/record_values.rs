//! What a record block shows in one place (kn-dev spec p8/40 R16, R23–R29): an own field, a field
//! of a record its to-one references lead to (`account.region`), or a formula over both. The one
//! place that follows a path, so `kn.record-header`, `kn.related-record` and `visibleWhen` read the
//! same records: the detail's own document and the rows it `include`d, never another request.
//!
//! A value whose path crosses an empty reference, a target the caller may not read or that is
//! gone, or a hidden field is not there, as an empty one is: nothing says which (R27).

use core_formula::{Engine, Environment, Limits, ValueType};
use serde_json::{Map, Value};

use crate::controller::{Catalog, Controller, Env};
use crate::display::{References, field_display, linkage_of, with_display};
use crate::fields::{
    FieldTypes, as_text, field_label, field_value, field_visibility, name_of, object_permission,
    readable_field, readable_fields,
};
use crate::io::Io;
use crate::json::{object, str_of};
use crate::models::record_detail::{KEY as DETAIL_KEY, defined_display};
use crate::models::record_form::{self, formula_schema, formula_type, rule_values};
use crate::models::{record_when, related_record};
use crate::record_view::usable_fields;

const HEADER_KEY: &str = "kn.record-header";
const HEADER_LISTS: [&str; 3] = ["titleFields", "metaFields", "highlightFields"];
/// The two limits kn-core keeps on `include`, and what a server that does not serve them allows.
const MAX_PATHS: (&str, usize) = ("query.include.max-paths", 10);
const MAX_DEPTH: (&str, usize) = ("query.include.max-depth", 3);

fn limit(env: &Env<'_>, (key, default): (&str, usize)) -> usize {
    env.manifest["settings"][key]
        .as_u64()
        .and_then(|value| usize::try_from(value).ok())
        .unwrap_or(default)
}

pub(crate) fn is_path(name: &str) -> bool {
    name.contains('.')
}

/// One entry of a list of values, as the view's author wrote it.
#[derive(Clone, Copy)]
pub(crate) struct Entry<'a> {
    source: Source<'a>,
    label: Option<&'a str>,
    format: Option<&'a Value>,
}

#[derive(Clone, Copy)]
enum Source<'a> {
    Path(&'a str),
    Formula(&'a str),
}

/// The entries of the prop `list`; one of no known shape is left out.
pub(crate) fn entries<'a>(props: &'a Value, list: &str) -> Vec<Entry<'a>> {
    props[list]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Entry::of)
        .collect()
}

impl<'a> Entry<'a> {
    fn of(value: &'a Value) -> Option<Self> {
        if let Some(path) = value.as_str() {
            return Some(Self {
                source: Source::Path(path),
                label: None,
                format: None,
            });
        }
        let source = match str_of(value, "path") {
            Some(path) => Source::Path(path),
            None => Source::Formula(str_of(value, "formula")?),
        };
        Some(Self {
            source,
            label: str_of(value, "label"),
            format: value.get("format").filter(|format| format.is_object()),
        })
    }

    /// The own field an entry names with nothing of its own beside it.
    pub(crate) fn plain(&self) -> Option<&'a str> {
        match self.source {
            Source::Path(path)
                if !is_path(path) && self.label.is_none() && self.format.is_none() =>
            {
                Some(path)
            }
            _ => None,
        }
    }

    /// The names and paths the entry reads.
    fn reads(&self) -> Vec<String> {
        match self.source {
            Source::Path(path) => vec![path.to_owned()],
            Source::Formula(expression) => formula_paths(expression),
        }
    }
}

/// The paths `expression` reads; none when it does not parse.
fn formula_paths(expression: &str) -> Vec<String> {
    if !is_path(expression) {
        return Vec::new();
    }
    Engine::default()
        .extract_field_refs(expression, Limits::default())
        .unwrap_or_default()
        .into_iter()
        .filter(|name| is_path(name))
        .collect()
}

/// The relationship paths the blocks of the detail `node` read, in the view's order (R26). A
/// nested record block's are its own. With each, whether a value is read there: a card alone names
/// its reference, whose definition the detail reads with the others once the record is here.
fn block_paths(slots: &Value) -> Vec<(String, bool)> {
    fn walk(slots: &Value, out: &mut Vec<String>) {
        // The header first: it is what a page is read by, so the limit drops it last.
        let mut slots: Vec<(&String, &Value)> = slots.as_object().into_iter().flatten().collect();
        slots.sort_by_key(|(name, _)| (name.as_str() != "header", name.as_str()));
        let children = slots
            .into_iter()
            .filter_map(|(_, nodes)| nodes.as_array())
            .flatten();
        for node in children {
            if let Some(when) = str_of(node, record_when::MEMBER) {
                out.extend(formula_paths(when));
            }
            let props = &node["props"];
            match str_of(node, "type") {
                Some(DETAIL_KEY | record_form::KEY) => continue,
                Some(HEADER_KEY) => {
                    for list in HEADER_LISTS {
                        for entry in entries(props, list) {
                            out.extend(entry.reads().into_iter().filter(|path| is_path(path)));
                        }
                    }
                }
                Some(related_record::KEY) => {
                    if let Some(field) = props["field"].as_str() {
                        out.push(format!("{field}."));
                        for entry in entries(props, "fields") {
                            out.extend(
                                entry
                                    .reads()
                                    .into_iter()
                                    .filter(|path| is_path(path))
                                    .map(|path| format!("{field}.{path}")),
                            );
                        }
                    }
                }
                _ => {}
            }
            walk(&node["slots"], out);
        }
    }
    let mut paths = Vec::new();
    walk(slots, &mut paths);
    // The relationships alone: what follows the last dot is a field of the last record.
    let mut out: Vec<(String, bool)> = Vec::new();
    for path in paths {
        let Some((relationships, end)) = path.rsplit_once('.') else {
            continue;
        };
        let reads = !end.is_empty();
        match out.iter_mut().find(|(each, _)| each == relationships) {
            Some((_, read)) => *read |= reads,
            None if relationships.is_empty() => {}
            None => out.push((relationships.to_owned(), reads)),
        }
    }
    out
}

/// The collection the readable to-one reference `name` of `schema` leads to, when the caller may
/// read it.
fn target_of<'a>(env: &Env<'_>, schema: &'a Value, name: &str) -> Option<&'a str> {
    let field = readable_field(schema, env, name)?;
    str_of(&field["reference"], "target").filter(|target| object_permission(env, target).read)
}

/// The detail's `include` (R26): the paths its blocks name, then the record's own readable
/// references, within the server's limits, prefixes counted. A path that leads through anything
/// the caller may not read is left out, so the server never refuses the others with it. `None`
/// while the definition of a collection on the way is read. Second, the collections the paths end
/// in, whose definitions label and format the values: the caller asks for them beside the record.
pub(crate) fn include(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    schema: &Value,
) -> Option<(Vec<String>, Vec<String>)> {
    let slots = controller
        .node(node)
        .map_or(Value::Null, |definition| definition["slots"].clone());
    let (most, depth) = (limit(env, MAX_PATHS), limit(env, MAX_DEPTH));
    let mut waiting = false;
    let mut include: Vec<String> = Vec::new();
    let mut ends: Vec<String> = Vec::new();
    for (path, reads) in block_paths(&slots) {
        let names: Vec<&str> = path.split('.').collect();
        if names.len() > depth {
            continue;
        }
        let mut prefixes = Vec::new();
        let mut at = schema.clone();
        for (index, name) in names.iter().enumerate() {
            let Some(target) = target_of(env, &at, name).map(str::to_owned) else {
                prefixes.clear();
                break;
            };
            prefixes.push(names[..=index].join("."));
            if index + 1 == names.len() {
                if reads && !ends.contains(&target) {
                    ends.push(target);
                }
                break;
            }
            match controller.collection_schema(io, node, &target) {
                Catalog::Ready(next) => at = next,
                Catalog::Pending => {
                    waiting = true;
                    break;
                }
                Catalog::Error(_) => {
                    prefixes.clear();
                    break;
                }
            }
        }
        prefixes.retain(|prefix| !include.contains(prefix));
        if include.len() + prefixes.len() <= most {
            include.append(&mut prefixes);
        }
    }
    if waiting {
        return None;
    }
    for field in readable_fields(schema, env) {
        if include.len() >= most {
            break;
        }
        let name = name_of(field);
        if target_of(env, schema, name).is_some() && !include.iter().any(|each| each == name) {
            include.push(name.to_owned());
        }
    }
    Some((include, ends))
}

/// The records of one detail, for its blocks' values.
pub(crate) struct Values<'a> {
    pub(crate) controller: &'a Controller,
    pub(crate) env: &'a Env<'a>,
    pub(crate) detail: &'a str,
    pub(crate) types: &'a FieldTypes,
    pub(crate) references: &'a References,
}

/// The end of a path: the record that holds the field, its definition and the field.
struct End<'a> {
    schema: &'a Value,
    record: &'a Value,
    field: &'a Value,
}

/// What a path of a formula is for one record.
enum Read<'a> {
    Value(End<'a>),
    /// A reference on the way is empty: null.
    Empty,
    /// The caller may not read something on the way, or it is not here (yet).
    Closed,
}

/// The field `path` ends on, from the definitions alone. `None` for one the caller may not read.
fn end_field<'a>(
    controller: &'a Controller,
    env: &Env<'_>,
    schema: &'a Value,
    path: &str,
) -> Option<&'a Value> {
    let mut at = schema;
    let (relationships, end) = match path.rsplit_once('.') {
        Some((relationships, end)) => (relationships, end),
        None => return readable_field(schema, env, path),
    };
    for name in relationships.split('.') {
        at = controller.schema_of(target_of(env, at, name)?)?;
    }
    readable_field(at, env, end)
}

/// `path` followed from `record` through the rows the detail included.
fn follow<'a>(
    controller: &'a Controller,
    env: &Env<'_>,
    detail: &str,
    schema: &'a Value,
    record: &'a Value,
    path: &str,
) -> Read<'a> {
    let Some(field) = end_field(controller, env, schema, path) else {
        return Read::Closed;
    };
    let (mut schema, mut record) = (schema, record);
    let relationships = path
        .rsplit_once('.')
        .map(|(relationships, _)| relationships);
    for name in relationships.into_iter().flat_map(|path| path.split('.')) {
        // Every step stands: `end_field` walked the same definitions.
        let (Some(reference), Some(target)) = (
            readable_field(schema, env, name),
            target_of(env, schema, name),
        ) else {
            return Read::Closed;
        };
        let Some((kind, id)) = linkage_of(reference, record) else {
            return Read::Empty;
        };
        let row = controller
            .local(detail, "record")
            .and_then(|document| document["included"].as_array())
            .into_iter()
            .flatten()
            .find(|row| str_of(row, "type") == Some(&kind) && str_of(row, "id") == Some(&id));
        let (Some(row), Some(next)) =
            (row.filter(|_| kind == target), controller.schema_of(target))
        else {
            return Read::Closed;
        };
        (schema, record) = (next, row);
    }
    Read::Value(End {
        schema,
        record,
        field,
    })
}

/// Why a formula has no result.
#[derive(Debug, PartialEq)]
pub(crate) enum NoResult {
    /// It did not compile or did not evaluate.
    Failed,
    /// It reads something the caller may not, or that is not here (yet).
    Closed,
}

/// `expression` over `values`, the record of `schema`, and the records its paths lead to, in the
/// collection's zone at `Env.now`: its result and type. `record` is where the paths start; a
/// surface with none (a form) has no path either, as kn-core refused it at save.
#[allow(clippy::too_many_arguments)]
pub(crate) fn evaluate(
    controller: &Controller,
    env: &Env<'_>,
    detail: &str,
    schema: &Value,
    types: &FieldTypes,
    values: &Map<String, Value>,
    record: Option<&Value>,
    expression: &str,
) -> Result<(Value, ValueType), NoResult> {
    let mut fields = formula_schema(schema, types);
    let paths = formula_paths(expression);
    let mut held = None;
    for path in &paths {
        let Some(record) = record else {
            return Err(NoResult::Failed);
        };
        let Some(end) = end_field(controller, env, schema, path) else {
            return Err(NoResult::Closed);
        };
        let value = match follow(controller, env, detail, schema, record, path) {
            Read::Value(end) => field_value(end.record, name_of(end.field))
                .cloned()
                .unwrap_or(Value::Null),
            Read::Empty => Value::Null,
            Read::Closed => return Err(NoResult::Closed),
        };
        fields.insert(
            path.clone(),
            core_formula::FieldType {
                value_type: formula_type(end, types),
                nullable: true,
            },
        );
        held.get_or_insert_with(|| values.clone())
            .insert(path.clone(), value);
    }
    let compiled = controller
        .compiled(expression, &fields)
        .ok_or(NoResult::Failed)?;
    let collection = str_of(schema, "name").unwrap_or_default();
    if compiled
        .field_refs()
        .iter()
        .any(|name| !is_path(name) && field_visibility(env, collection, name) == "HIDDEN")
    {
        return Err(NoResult::Closed);
    }
    let zone = str_of(schema, "formulaTimeZone").unwrap_or("UTC");
    let environment = Environment::new(env.now, zone).map_err(|_| NoResult::Failed)?;
    Engine::default()
        .evaluate(
            &compiled,
            held.as_ref().unwrap_or(values),
            &environment,
            Limits::default(),
        )
        .map(|result| (result, compiled.inferred_type()))
        .map_err(|_| NoResult::Failed)
}

fn is_empty(value: Option<&Value>) -> bool {
    match value {
        None | Some(Value::Null) => true,
        Some(Value::String(text)) => text.is_empty(),
        Some(Value::Array(items)) => items.is_empty(),
        _ => false,
    }
}

/// One shown value, before its row is built.
pub(crate) struct Shown {
    field: String,
    label: String,
    value: Value,
    /// The value as text for a title: as stored for a plain field, as shown for the rest.
    pub(crate) text: String,
}

impl Shown {
    /// The row a renderer draws: `{field, label, value}`.
    pub(crate) fn row(self) -> Value {
        object([
            ("field", Value::from(self.field)),
            ("label", Value::from(self.label)),
            ("value", self.value),
        ])
    }
}

impl Values<'_> {
    /// `entry` over `record`, a record of `schema`; `None` when it has no value to show. `index`
    /// names a calculated value, which has no field. `card` shows a value as a card does (spec
    /// p8/29 R6: the detail form of a value, no long field).
    pub(crate) fn shown(
        &self,
        schema: &Value,
        record: &Value,
        entry: Entry<'_>,
        index: usize,
        card: bool,
    ) -> Option<Shown> {
        let (controller, env) = (self.controller, self.env);
        match entry.source {
            Source::Path(path) => {
                let Read::Value(end) = follow(controller, env, self.detail, schema, record, path)
                else {
                    return None;
                };
                let name = name_of(end.field);
                let value = field_value(end.record, name);
                if is_empty(value) || (card && usable_fields(end.schema, &[name]).is_empty()) {
                    return None;
                }
                let own = !is_path(path) && !card && entry.format.is_none();
                let display = own
                    .then(|| defined_display(controller, env, self.detail, end.field, end.record))
                    .flatten()
                    .unwrap_or_else(|| self.display(&end, entry.format, card));
                Some(Shown {
                    field: path.to_owned(),
                    label: entry
                        .label
                        .map_or_else(|| field_label(end.field), str::to_owned),
                    text: if is_path(path) || entry.format.is_some() {
                        str_of(&display, "text").unwrap_or_default().to_owned()
                    } else {
                        as_text(value)
                    },
                    value: display,
                })
            }
            Source::Formula(expression) => {
                let values = rule_values(env, schema, self.types, Some(record), &[], &Map::new());
                let (value, kind) = evaluate(
                    controller,
                    env,
                    self.detail,
                    schema,
                    self.types,
                    &values,
                    Some(record),
                    expression,
                )
                .ok()?;
                if is_empty(Some(&value)) {
                    return None;
                }
                let name = format!("formula:{index}");
                // Shown as a formula field with this result is.
                let field = object([
                    ("name", Value::from(name.clone())),
                    ("computed", Value::Bool(true)),
                    (
                        "returnType",
                        serde_json::to_value(kind).unwrap_or(Value::Null),
                    ),
                ]);
                let record = object([(
                    "attributes",
                    Value::Object(Map::from_iter([(name.clone(), value)])),
                )]);
                let display = self.display(
                    &End {
                        schema,
                        record: &record,
                        field: &field,
                    },
                    entry.format,
                    card,
                );
                Some(Shown {
                    field: name,
                    label: entry.label.unwrap_or_default().to_owned(),
                    text: str_of(&display, "text").unwrap_or_default().to_owned(),
                    value: display,
                })
            }
        }
    }

    /// The end's own display, with the entry's `format` over it (R27).
    fn display(&self, end: &End<'_>, format: Option<&Value>, detail: bool) -> Value {
        let narrower = format.map(|format| object([("format", format.clone())]));
        let field = with_display(end.field, narrower.as_ref());
        field_display(
            self.env,
            self.controller.area,
            &field,
            end.record,
            self.types,
            self.references,
            detail,
            true,
            Some(end.schema),
        )
    }
}

#[cfg(test)]
pub(crate) mod tests;
