//! A BOOLEAN formula over the enclosing record (kn-dev spec p8/24): a node's `visibleWhen`
//! (R1–R14) and, through the same [`holds`], a record action's (p8/23 R14). Only the strict
//! result `true` holds: a formula that does not compile or fails to evaluate is [`Failed`], and
//! anything else (false, null, not a BOOLEAN, a field the caller may not read) is `false`.

use core_formula::ValueType;
use serde_json::{Map, Value};

use crate::controller::{Controller, Env, Resolved};
use crate::fields::FieldTypes;
use crate::json::str_of;
use crate::models::record_detail::{self, KEY as DETAIL_KEY, record_ref, schema_ref};
use crate::models::record_form;
use crate::models::record_values::{NoResult, evaluate};

/// The member a node or a `relatedLists` entry names its condition in.
pub(crate) const MEMBER: &str = "visibleWhen";

/// The formula did not compile or did not evaluate.
#[derive(Debug, PartialEq)]
pub(crate) struct Failed;

/// Whether `when` is true of `values`, the record of `collection` as `record_form::formula_schema` types it,
/// in the collection's zone at `Env.now`. `related` is the detail whose rows the formula's paths
/// read, and its record (kn-dev spec p8/40 R41); a form has none.
pub(crate) fn holds(
    controller: &Controller,
    env: &Env<'_>,
    schema: &Value,
    types: &FieldTypes,
    values: &Map<String, Value>,
    related: Option<(&str, &Value)>,
    when: &str,
) -> Result<bool, Failed> {
    let (detail, record) = related.map_or(("", None), |(detail, record)| (detail, Some(record)));
    match evaluate(controller, env, detail, schema, types, values, record, when) {
        Ok((result, ValueType::Boolean)) => Ok(result == Value::Bool(true)),
        Ok(_) | Err(NoResult::Closed) => Ok(false),
        Err(NoResult::Failed) => Err(Failed),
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
    let related = (kind != Some(record_form::KEY))
        .then(|| record_ref(controller, &block))
        .flatten()
        .map(|record| (block.as_str(), record));
    match holds(controller, env, schema, &types, &values, related, when) {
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
    holds(controller, env, schema, &types, &values, None, when) == Ok(true)
}

#[cfg(test)]
mod tests;
