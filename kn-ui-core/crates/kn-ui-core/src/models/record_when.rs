//! A BOOLEAN formula over the enclosing record (kn-dev spec p8/24): a node's `visibleWhen`
//! (R1–R14) and, through the same [`holds`], a record action's (p8/23 R14). Only the strict
//! result `true` holds: a formula that does not compile or fails to evaluate is [`Failed`], and
//! anything else (false, null, not a BOOLEAN, a field the caller may not read) is `false`.

use core_formula::{Engine, Environment, Limits, ValueType};
use serde_json::{Map, Value};

use crate::controller::{Controller, Env, Resolved};
use crate::fields::{FieldTypes, field_visibility};
use crate::json::str_of;
use crate::models::record_detail::{self, KEY as DETAIL_KEY, record_ref, schema_ref};
use crate::models::record_form::{self, formula_schema};

/// The member a node or a `relatedLists` entry names its condition in.
pub(crate) const MEMBER: &str = "visibleWhen";

/// The formula did not compile or did not evaluate.
#[derive(Debug, PartialEq)]
pub(crate) struct Failed;

/// Whether `when` is true of `values`, the record of `collection` as [`formula_schema`] types it,
/// in the collection's zone at `Env.now`.
pub(crate) fn holds(
    controller: &Controller,
    env: &Env<'_>,
    schema: &Value,
    types: &FieldTypes,
    values: &Map<String, Value>,
    when: &str,
) -> Result<bool, Failed> {
    let fields = formula_schema(schema, types);
    let compiled = controller.compiled(when, &fields).ok_or(Failed)?;
    if compiled.inferred_type() != ValueType::Boolean {
        return Ok(false);
    }
    let collection = str_of(schema, "name").unwrap_or_default();
    if compiled
        .field_refs()
        .iter()
        .any(|name| field_visibility(env, collection, name) == "HIDDEN")
    {
        return Ok(false);
    }
    let zone = str_of(schema, "formulaTimeZone").unwrap_or("UTC");
    let environment = Environment::new(env.now, zone).map_err(|_| Failed)?;
    match Engine::default().evaluate(&compiled, values, &environment, Limits::default()) {
        Ok(result) => Ok(result == Value::Bool(true)),
        Err(_) => Err(Failed),
    }
}

/// `node`'s `visibleWhen` over the record of its nearest `kn.record-detail` (the record as read)
/// or `kn.record-form` (its live values, R8). Hidden until there is a record (R10).
pub(crate) fn visibility(
    controller: &Controller,
    env: &Env<'_>,
    node: &Value,
    when: &Value,
) -> Resolved {
    const HIDDEN: Resolved = Resolved::Value(Value::Bool(false));
    let Some(when) = when.as_str() else {
        return Resolved::Error;
    };
    let block =
        str_of(node, "id").and_then(|id| controller.ancestor(id, &[DETAIL_KEY, record_form::KEY]));
    let Some(block) = block else {
        return HIDDEN;
    };
    let Some(props) = controller.block_props(&block) else {
        return HIDDEN;
    };
    let Some((schema, types)) = schema_ref(controller, props) else {
        return HIDDEN;
    };
    let kind = controller
        .node(&block)
        .and_then(|node| str_of(node, "type"));
    let values = if kind == Some(record_form::KEY) {
        record_form::live_values(controller, env, &block, props, schema, &types)
    } else {
        record_ref(controller, &block).map(|record| {
            record_form::rule_values(env, schema, &types, Some(record), &[], &Map::new())
        })
    };
    let Some(values) = values else {
        return HIDDEN;
    };
    match holds(controller, env, schema, &types, &values, when) {
        Ok(true) => Resolved::Value(Value::Bool(true)),
        Ok(false) => HIDDEN,
        Err(Failed) => Resolved::Error,
    }
}

/// Whether the record of `detail` or a form's live values satisfy a `relatedLists` entry's
/// condition (R19), for the lists a `kn.record-detail` with no body draws itself.
pub(crate) fn list_holds(controller: &Controller, env: &Env<'_>, detail: &str, when: &str) -> bool {
    let Some(props) = controller.block_props(detail) else {
        return false;
    };
    let (Some((schema, types)), Some(record)) = (
        record_detail::schema_ref(controller, props),
        record_ref(controller, detail),
    ) else {
        return false;
    };
    let values = record_form::rule_values(env, schema, &types, Some(record), &[], &Map::new());
    holds(controller, env, schema, &types, &values, when) == Ok(true)
}

#[cfg(test)]
mod tests;
