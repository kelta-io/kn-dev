//! The side column's summary card of `kn.record-form` (kn-dev spec p8/36 R42–R46): the fields
//! `summaryFields` names with their live values, shown as the record page shows them, then the
//! totals of each of the form's draft grids. It has no state: every projection reads the form's.

use serde_json::{Map, Value};

use crate::controller::{Controller, Env};
use crate::display::{Reference, References, field_display, message};
use crate::fields::{
    Converted, FieldTypes, companion_attribute, companions_of, field_label, field_named,
    field_value, from_control_value, name_of, readable_fields, renderer_of, storage_of,
};
use crate::json::{object, str_of};
use crate::models::draft_grid;
use crate::models::record_detail::{record_of, references_of};
use crate::models::record_form::{
    form_fields, known_label, local_object, off_fields, stored_label,
};

/// What the form shows and would save, as a record: the stored one (or the definition's defaults)
/// with every held control's value over it. A value that cannot be read yet is blank.
fn live_record(
    controller: &Controller,
    env: &Env<'_>,
    form: &str,
    props: &Map<String, Value>,
    schema: &Value,
    types: &FieldTypes,
) -> (Value, References) {
    let stored = record_of(controller, form);
    let mut references = if stored.is_some() {
        references_of(controller, form)
    } else {
        References::new()
    };
    let mut record = stored.unwrap_or_else(|| {
        let defaults = crate::fields::fields_of(schema)
            .iter()
            .filter_map(|field| Some((name_of(field).to_owned(), field.get("default")?.clone())))
            .collect();
        object([
            ("id", Value::from("")),
            ("attributes", Value::Object(defaults)),
        ])
    });
    for name in ["attributes", "relationships"] {
        if !record[name].is_object() {
            record[name] = Value::Object(Map::new());
        }
    }
    let values = local_object(controller, form, "values");
    for field in form_fields(controller, env, form, schema, props) {
        let name = name_of(&field);
        let Some(control) = values.get(name) else {
            continue;
        };
        let (value, companions) = match from_control_value(
            env,
            &field,
            renderer_of(&field, types),
            control,
            storage_of(&field, types),
        ) {
            Converted::Ok { value, companions } => (value, companions),
            Converted::Failed(_) => (Value::Null, Map::new()),
        };
        if let Some(target) = str_of(&field["reference"], "target") {
            if let Some(id) = value.as_str()
                && let Some(label) = known_label(controller, form, name, &value)
                    .or_else(|| stored_label(controller, form, &field, &value))
            {
                references.entry(target.to_owned()).or_default().insert(
                    id.to_owned(),
                    Reference {
                        label,
                        collection: target.to_owned(),
                        id: id.to_owned(),
                        label_only: false,
                        icon: None,
                        refused: false,
                    },
                );
            }
            // The held id replaces the stored linkage.
            if let Some(relationships) = record["relationships"].as_object_mut() {
                relationships.remove(name);
            }
        }
        for suffix in companions_of(&field, types) {
            let companion = companion_attribute(&field, suffix);
            if let Some(value) = companions.get(&companion) {
                record["attributes"][companion.as_str()] = value.clone();
            }
        }
        record["attributes"][name] = value;
    }
    (record, references)
}

/// The card, when the form names summary fields.
pub(crate) fn model(
    controller: &Controller,
    env: &Env<'_>,
    form: &str,
    props: &Map<String, Value>,
    schema: &Value,
    types: &FieldTypes,
) -> Option<Value> {
    let names: Vec<&str> = props
        .get("summaryFields")?
        .as_array()?
        .iter()
        .filter_map(Value::as_str)
        .collect();
    if names.is_empty() {
        return None;
    }
    let creating = record_of(controller, form).is_none();
    let readable = readable_fields(schema, env);
    let off = off_fields(controller, form);
    let (record, references) = live_record(controller, env, form, props, schema, types);
    let fields: Vec<Value> = names
        .into_iter()
        .filter(|name| !off.iter().any(|each| each == name))
        .filter_map(|name| {
            let field = field_named(schema, name)?;
            readable
                .iter()
                .any(|each| name_of(each) == name)
                .then_some(field)
        })
        .map(|field| {
            let blank = field_value(&record, name_of(field)).is_none_or(Value::is_null);
            // R43: a rollup, a formula or an auto-number is the server's to set.
            let server = field["computed"] == Value::Bool(true)
                || field["systemMaintained"] == Value::Bool(true);
            let value = if creating && blank && server {
                object([(
                    "text",
                    Value::from(message(env, "blocks.form.summary.onSave", &[])),
                )])
            } else {
                field_display(
                    env,
                    controller.area,
                    field,
                    &record,
                    types,
                    &references,
                    false,
                    false,
                    Some(schema),
                )
            };
            object([
                ("field", Value::from(name_of(field))),
                ("label", Value::from(field_label(field))),
                ("value", value),
            ])
        })
        .collect();
    let totals = draft_grid::summaries(controller, env, form);
    if fields.is_empty() && totals.is_empty() {
        return None;
    }
    let mut card = object([
        (
            "title",
            Value::from(message(env, "blocks.form.summary.title", &[])),
        ),
        ("fields", Value::Array(fields)),
    ]);
    if !totals.is_empty() {
        card["totals"] = Value::Array(totals);
    }
    Some(card)
}
