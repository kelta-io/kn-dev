//! `kn.org-node-usage` (kn-dev spec p9/13 R10–R12): what one org node, or each of its children,
//! uses against its caps, and one health level per node. Its reads are kn-dev spec p9/11's: the
//! node (`GET /api/org-nodes/{node}`) or its children (`GET /api/org-nodes?filter[parent][eq]=…`,
//! sorted by name then id, the block's page), and their usage (`GET /api/org-node-usage` with
//! `filter[orgNode][eq]` or `filter[parent][eq]` and the same page), joined by id. A refused usage
//! read (`403`, no `VIEW_NODE_USAGE`) shows `blocks.orgUsage.unavailable` in place of the meters;
//! any other failure is the block's retryable error.
//!
//! [`health`] is the one implementation of R11: the render model carries each node's level and
//! the meter that decided it, so a renderer maps a level to a tone and a message key and computes
//! nothing (R12).

use serde_json::{Map, Value};

use crate::controller::{Controller, Env, encode_component};
use crate::display::message;
use crate::egress::Request;
use crate::format::format_value;
use crate::io::{Io, REQUEST_TIMEOUT_MS, Reply};
use crate::json::{object, str_of};
use crate::models::record_list::link;

/// The block's key.
pub(crate) const KEY: &str = "kn.org-node-usage";

const NODES_STEP: &str = "nodes";
const USAGE_STEP: &str = "usage";
/// The client setting of R11's ratio `r`.
pub(crate) const WARN_RATIO: &str = "ui.org-console.usage-warn-ratio";
/// R11's default `r`.
const DEFAULT_RATIO: f64 = 0.8;
/// R10: `pageSize`'s default.
const DEFAULT_PAGE_SIZE: u64 = 25;
/// The fields every node read asks for: what the block shows of a node, nothing else (R10).
/// `offboarding` (kn-dev spec p9/12 R24) is read from the served relationships when present.
const NODE_FIELDS: &str = "name,nodeType,status";

/// One health level (R11), first match wins.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Level {
    Ok,
    Near,
    Full,
    Suspended,
    Offboarding,
}

impl Level {
    /// The level's name in the render model.
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Ok => "ok",
            Self::Near => "near",
            Self::Full => "full",
            Self::Suspended => "suspended",
            Self::Offboarding => "offboarding",
        }
    }
}

/// R11's ratio `r`: the client setting when it is a number from 0.5 to 0.99, else 0.8.
pub(crate) fn warn_ratio(setting: Option<&Value>) -> f64 {
    setting
        .and_then(Value::as_f64)
        .filter(|ratio| (0.5..=0.99).contains(ratio))
        .unwrap_or(DEFAULT_RATIO)
}

/// `used ≥ limit × ratio`.
#[allow(clippy::cast_precision_loss)]
fn near(used: u64, limit: u64, ratio: f64) -> bool {
    used as f64 >= limit as f64 * ratio
}

fn count(meter: &Value, member: &str) -> Option<u64> {
    meter.get(member).and_then(Value::as_u64)
}

/// R11: a node's health from its own `status`, whether it is being offboarded, and the meters it
/// was served (`None`: its usage was refused or not served, so the last three steps are out).
/// Returns the level and, for `full` or `near`, the meter that decided it. A meter with no
/// served `limit` is ignored; a `limit` of 0 (a feature turned off) is `full` only when
/// `used > 0`, and never `near`.
pub(crate) fn health(
    status: Option<&str>,
    offboarding: bool,
    meters: Option<&[Value]>,
    ratio: f64,
) -> (Level, Option<String>) {
    if offboarding {
        return (Level::Offboarding, None);
    }
    if status == Some("SUSPENDED") {
        return (Level::Suspended, None);
    }
    let meters = meters.unwrap_or_default();
    let limited = || {
        meters.iter().filter_map(|meter| {
            let limit = count(meter, "limit")?;
            Some((meter, count(meter, "used").unwrap_or(0), limit))
        })
    };
    let name = |meter: &Value| str_of(meter, "meter").map(str::to_owned);
    if let Some((meter, _, _)) = limited().find(|(_, used, limit)| {
        if *limit == 0 {
            *used > 0
        } else {
            used >= limit
        }
    }) {
        return (Level::Full, name(meter));
    }
    if let Some((meter, _, _)) =
        limited().find(|(_, used, limit)| *limit > 0 && near(*used, *limit, ratio))
    {
        return (Level::Near, name(meter));
    }
    (Level::Ok, None)
}

fn mode_of(props: &Map<String, Value>) -> &str {
    match props.get("mode").and_then(Value::as_str) {
        Some("children") => "children",
        _ => "node",
    }
}

fn node_of(props: &Map<String, Value>) -> Option<&str> {
    props
        .get("node")
        .and_then(Value::as_str)
        .filter(|id| !id.is_empty())
}

fn page_size(props: &Map<String, Value>) -> u64 {
    props
        .get("pageSize")
        .and_then(Value::as_u64)
        .filter(|size| (1..=100).contains(size))
        .unwrap_or(DEFAULT_PAGE_SIZE)
}

fn page_of(controller: &Controller, node: &str) -> u64 {
    controller
        .local(node, "page")
        .and_then(Value::as_u64)
        .unwrap_or(1)
        .max(1)
}

fn state(status: &str) -> Value {
    object([("status", Value::from(status))])
}

/// The node's (or its children's) read and the usage read, both on the block's page.
pub(crate) fn start(
    controller: &mut Controller,
    io: &mut Io,
    _env: &Env<'_>,
    node: &str,
    props: &Map<String, Value>,
) {
    if controller.local(node, NODES_STEP).is_some() {
        return;
    }
    read(controller, io, node, props);
}

fn read(controller: &mut Controller, io: &mut Io, node: &str, props: &Map<String, Value>) {
    let Some(id) = node_of(props).map(str::to_owned) else {
        // No node yet (a binding that has not resolved): nothing to read.
        return;
    };
    let fields = ("fields[org-nodes]".to_owned(), NODE_FIELDS.to_owned());
    let (nodes, usage) = if mode_of(props) == "children" {
        let page = [
            (
                "page[number]".to_owned(),
                page_of(controller, node).to_string(),
            ),
            ("page[size]".to_owned(), page_size(props).to_string()),
        ];
        let mut nodes = vec![
            ("filter[parent][eq]".to_owned(), id.clone()),
            ("sort".to_owned(), "name,id".to_owned()),
            fields,
        ];
        nodes.extend(page.iter().cloned());
        let mut usage = vec![("filter[parent][eq]".to_owned(), id)];
        usage.extend(page);
        (
            Request::get("/api/org-nodes", nodes, REQUEST_TIMEOUT_MS),
            usage,
        )
    } else {
        (
            Request::get(
                format!("/api/org-nodes/{}", encode_component(&id)),
                vec![fields],
                REQUEST_TIMEOUT_MS,
            ),
            vec![("filter[orgNode][eq]".to_owned(), id)],
        )
    };
    controller.set_local(io, node, NODES_STEP, state("loading"));
    controller.set_local(io, node, USAGE_STEP, state("loading"));
    if !controller.block_http(io, node, NODES_STEP, nodes) {
        controller.set_local(io, node, NODES_STEP, state("error"));
        return;
    }
    let usage = Request::get("/api/org-node-usage", usage, REQUEST_TIMEOUT_MS);
    if !controller.block_http(io, node, USAGE_STEP, usage) {
        controller.set_local(io, node, USAGE_STEP, state("error"));
    }
}

pub(crate) fn answered(
    controller: &mut Controller,
    io: &mut Io,
    node: &str,
    step: &str,
    reply: &Reply,
) {
    let kept = match (step, reply.ok_body()) {
        (NODES_STEP, Some(document)) => {
            let rows = match &document["data"] {
                Value::Array(rows) => rows.clone(),
                Value::Object(_) => vec![document["data"].clone()],
                _ => Vec::new(),
            };
            let total = document["meta"]["page"]["totalPages"].clone();
            object([
                ("status", Value::from("ready")),
                ("rows", Value::Array(rows)),
                ("totalPages", total),
            ])
        }
        (USAGE_STEP, Some(document)) => object([
            ("status", Value::from("ready")),
            (
                "rows",
                Value::Array(document["data"].as_array().cloned().unwrap_or_default()),
            ),
        ]),
        (USAGE_STEP, None) if reply.error_status() == Some(403) => state("refused"),
        (NODES_STEP | USAGE_STEP, None) => state("error"),
        _ => return,
    };
    controller.set_local(io, node, step, kept);
}

/// A block event; `true` when the block took it.
pub(crate) fn event(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    props: &Map<String, Value>,
    name: &str,
    payload: &Value,
) -> bool {
    match name {
        "page" => {
            let Some(number) = payload.get("number").and_then(Value::as_u64) else {
                return true;
            };
            let total = controller
                .local(node, NODES_STEP)
                .and_then(|nodes| nodes["totalPages"].as_u64())
                .unwrap_or(1);
            if mode_of(props) != "children" || number < 1 || number > total.max(1) {
                return true;
            }
            controller.set_local(io, node, "page", Value::from(number));
            read(controller, io, node, props);
            true
        }
        "open" => {
            let (Some(id), Some(route)) = (
                payload.get("id").and_then(Value::as_str),
                props.get("open").and_then(Value::as_str),
            ) else {
                return true;
            };
            let shown = controller
                .local(node, NODES_STEP)
                .and_then(|nodes| nodes["rows"].as_array())
                .is_some_and(|rows| rows.iter().any(|row| str_of(row, "id") == Some(id)));
            if shown {
                let params = Map::from_iter([("id".to_owned(), Value::from(id))]);
                io.navigate(env.manifest, route, params, false);
            }
            true
        }
        _ => false,
    }
}

/// The meters shown (R10): `meters` in its order, `quota:*` standing for every served
/// `quota:<name>` meter, an unknown name showing nothing; else every served meter in served
/// order. Each with the first served label.
fn columns(props: &Map<String, Value>, usage: &[Value]) -> Vec<(String, String)> {
    let mut served: Vec<(String, String)> = Vec::new();
    for row in usage {
        for meter in row["attributes"]["meters"].as_array().into_iter().flatten() {
            if let Some(name) = str_of(meter, "meter")
                && !served.iter().any(|(each, _)| each == name)
            {
                let label = str_of(meter, "label").unwrap_or(name);
                served.push((name.to_owned(), label.to_owned()));
            }
        }
    }
    let Some(wanted) = props.get("meters").and_then(Value::as_array) else {
        return served;
    };
    let mut shown: Vec<(String, String)> = Vec::new();
    for name in wanted.iter().filter_map(Value::as_str) {
        let matching: Vec<&(String, String)> = if name == "quota:*" {
            served
                .iter()
                .filter(|(each, _)| each.starts_with("quota:"))
                .collect()
        } else {
            served.iter().filter(|(each, _)| each == name).collect()
        };
        for column in matching {
            if !shown.contains(column) {
                shown.push(column.clone());
            }
        }
    }
    shown
}

fn number(env: &Env<'_>, value: u64) -> String {
    format_value(&Value::from(value), None, env.time_zone, env.locale)
}

/// One meter's cell: the served numbers and their texts (R10).
fn cell(env: &Env<'_>, meter: &Value) -> Value {
    let used = count(meter, "used").unwrap_or(0);
    let direct = count(meter, "direct").unwrap_or(0);
    let limit = count(meter, "limit");
    let period = meter.get("periodStart").is_some_and(Value::is_string);
    object([
        ("meter", meter["meter"].clone()),
        ("label", meter["label"].clone()),
        ("used", Value::from(used)),
        ("direct", Value::from(direct)),
        ("limit", limit.map_or(Value::Null, Value::from)),
        (
            "limitSource",
            limit
                .and(meter.get("limitSource").filter(|source| source.is_string()))
                .cloned()
                .unwrap_or(Value::Null),
        ),
        ("period", Value::Bool(period)),
        ("usedText", Value::from(number(env, used))),
        ("directText", Value::from(number(env, direct))),
        (
            "limitText",
            limit.map_or(Value::Null, |limit| {
                Value::from(message(
                    env,
                    "blocks.orgUsage.of",
                    &[("limit", Value::from(number(env, limit)))],
                ))
            }),
        ),
        (
            "periodText",
            if period {
                Value::from(message(env, "blocks.orgUsage.today", &[]))
            } else {
                Value::Null
            },
        ),
    ])
}

/// A node's entry: its attributes, its health and one cell per shown meter.
fn entry(
    env: &Env<'_>,
    props: &Map<String, Value>,
    record: &Value,
    usage: Option<&Value>,
    shown: &[(String, String)],
    ratio: f64,
) -> Value {
    let attributes = &record["attributes"];
    let status = str_of(attributes, "status");
    // Kn-dev spec p9/12 R24: a node being offboarded serves its `offboarding` relationship.
    let offboarding = record["relationships"]["offboarding"]["data"].is_object();
    let meters = usage.and_then(|usage| usage["attributes"]["meters"].as_array());
    let (level, decided) = health(status, offboarding, meters.map(Vec::as_slice), ratio);
    let id = str_of(record, "id").unwrap_or_default();
    let cells: Vec<Value> = shown
        .iter()
        .map(|(name, _)| {
            meters
                .and_then(|meters| {
                    meters
                        .iter()
                        .find(|meter| str_of(meter, "meter") == Some(name))
                })
                .map_or(Value::Null, |meter| cell(env, meter))
        })
        .collect();
    let open = link(
        env,
        props.get("open").and_then(Value::as_str),
        Map::from_iter([("id".to_owned(), Value::from(id))]),
    );
    object([
        ("id", Value::from(id)),
        ("name", attributes["name"].clone()),
        ("nodeType", attributes["nodeType"].clone()),
        ("status", attributes["status"].clone()),
        ("health", Value::from(level.name())),
        ("healthMeter", decided.map_or(Value::Null, Value::from)),
        ("open", open),
        ("meters", Value::Array(cells)),
    ])
}

/// The render model (`render-models/kn.org-node-usage.v1`).
pub(crate) fn model(
    controller: &Controller,
    node: &str,
    props: &Map<String, Value>,
    env: &Env<'_>,
) -> Value {
    let mode = mode_of(props);
    let compact = mode == "node" && props.get("compact") == Some(&Value::Bool(true));
    let label = props
        .get("title")
        .and_then(Value::as_str)
        .map_or_else(|| message(env, "blocks.orgUsage.label", &[]), str::to_owned);
    let mut model = object([
        ("mode", Value::from(mode)),
        ("compact", Value::Bool(compact)),
        ("label", Value::from(label)),
    ]);
    let nodes = controller
        .local(node, NODES_STEP)
        .cloned()
        .unwrap_or(Value::Null);
    let usage = controller
        .local(node, USAGE_STEP)
        .cloned()
        .unwrap_or(Value::Null);
    if nodes["status"] == "error" || usage["status"] == "error" {
        model["status"] = Value::from("error");
        model["errorText"] = Value::from(message(env, "blocks.orgUsage.failed", &[]));
        model["retryLabel"] = Value::from(message(env, "blocks.view.retry", &[]));
        return model;
    }
    if nodes["status"] != "ready" || usage["status"] == "loading" || usage.is_null() {
        model["status"] = Value::from("loading");
        return model;
    }
    let refused = usage["status"] == "refused";
    let usage_rows = usage["rows"].as_array().map_or(&[][..], Vec::as_slice);
    let shown = if refused {
        Vec::new()
    } else {
        columns(props, usage_rows)
    };
    let ratio = warn_ratio(env.setting(WARN_RATIO));
    let usage_of = |id: &str| usage_rows.iter().find(|row| str_of(row, "id") == Some(id));
    let rows = nodes["rows"].as_array().map_or(&[][..], Vec::as_slice);
    model["status"] = Value::from("ready");
    model["unavailable"] = if refused {
        Value::from(message(env, "blocks.orgUsage.unavailable", &[]))
    } else {
        Value::Null
    };
    model["columns"] = Value::Array(
        shown
            .iter()
            .map(|(meter, label)| {
                object([
                    ("meter", Value::from(meter.as_str())),
                    ("label", Value::from(label.as_str())),
                ])
            })
            .collect(),
    );
    let entries: Vec<Value> = rows
        .iter()
        .map(|record| {
            let id = str_of(record, "id").unwrap_or_default();
            entry(env, props, record, usage_of(id), &shown, ratio)
        })
        .collect();
    if mode == "children" {
        let number = page_of(controller, node);
        let total = nodes["totalPages"].as_u64().unwrap_or(1).max(1);
        model["emptyText"] = if entries.is_empty() {
            Value::from(message(env, "blocks.orgUsage.empty", &[]))
        } else {
            Value::Null
        };
        model["rows"] = Value::Array(entries);
        model["page"] = object([
            ("number", Value::from(number)),
            ("totalPages", Value::from(total)),
            ("previous", Value::Bool(number > 1)),
            ("next", Value::Bool(number < total)),
        ]);
    } else {
        model["node"] = entries.into_iter().next().unwrap_or(Value::Null);
    }
    model
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::{Level, health, warn_ratio};

    fn meter(name: &str, used: u64, limit: Option<u64>) -> Value {
        json!({"meter": name, "label": name, "used": used, "direct": used, "limit": limit})
    }

    /// R11's table: each step, first match wins; `r` from the setting and its default; a meter
    /// without a limit ignored; a `limit` of 0 is `ok` with `used` 0 and `full` with `used` > 0.
    #[test]
    fn health_table() {
        let r = warn_ratio(None);
        assert!((r - 0.8).abs() < f64::EPSILON, "the default ratio");
        let full = [meter("seats", 10, Some(10))];
        // Offboarding wins over everything, then suspended.
        assert_eq!(
            health(Some("SUSPENDED"), true, Some(&full), r),
            (Level::Offboarding, None)
        );
        assert_eq!(
            health(Some("SUSPENDED"), false, Some(&full), r),
            (Level::Suspended, None)
        );
        // At a cap.
        assert_eq!(
            health(Some("ACTIVE"), false, Some(&full), r),
            (Level::Full, Some("seats".to_owned()))
        );
        assert_eq!(
            health(
                Some("ACTIVE"),
                false,
                Some(&[meter("seats", 11, Some(10))]),
                r
            ),
            (Level::Full, Some("seats".to_owned()))
        );
        // Full wins over near, whatever the meters' order.
        let both = [
            meter("seats", 8, Some(10)),
            meter("quota:projects", 5, Some(5)),
        ];
        assert_eq!(
            health(Some("ACTIVE"), false, Some(&both), r),
            (Level::Full, Some("quota:projects".to_owned()))
        );
        // Near at the ratio, not below it.
        assert_eq!(
            health(
                Some("ACTIVE"),
                false,
                Some(&[meter("seats", 8, Some(10))]),
                r
            ),
            (Level::Near, Some("seats".to_owned()))
        );
        assert_eq!(
            health(
                Some("ACTIVE"),
                false,
                Some(&[meter("seats", 7, Some(10))]),
                r
            ),
            (Level::Ok, None)
        );
        // The setting's ratio; an out-of-range one is the default.
        let half = warn_ratio(Some(&json!(0.5)));
        assert_eq!(
            health(
                Some("ACTIVE"),
                false,
                Some(&[meter("seats", 5, Some(10))]),
                half
            ),
            (Level::Near, Some("seats".to_owned()))
        );
        assert!((warn_ratio(Some(&json!(1.5))) - 0.8).abs() < f64::EPSILON);
        assert!((warn_ratio(Some(&json!(0.2))) - 0.8).abs() < f64::EPSILON);
        assert!((warn_ratio(Some(&json!("0.6"))) - 0.8).abs() < f64::EPSILON);
        // A meter without a limit is ignored.
        assert_eq!(
            health(
                Some("ACTIVE"),
                false,
                Some(&[meter("api-calls", 9_999, None)]),
                r
            ),
            (Level::Ok, None)
        );
        // A limit of 0: a feature turned off counts only when used.
        assert_eq!(
            health(
                Some("ACTIVE"),
                false,
                Some(&[meter("quota:sso", 0, Some(0))]),
                r
            ),
            (Level::Ok, None)
        );
        assert_eq!(
            health(
                Some("ACTIVE"),
                false,
                Some(&[meter("quota:sso", 1, Some(0))]),
                r
            ),
            (Level::Full, Some("quota:sso".to_owned()))
        );
        // A refused or unserved usage leaves the last three steps out.
        assert_eq!(health(Some("ACTIVE"), false, None, r), (Level::Ok, None));
        assert_eq!(
            health(Some("SUSPENDED"), false, None, r),
            (Level::Suspended, None)
        );
        assert_eq!(health(None, true, None, r), (Level::Offboarding, None));
    }
}
