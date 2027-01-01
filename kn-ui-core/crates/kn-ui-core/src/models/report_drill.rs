//! The records behind one figure of a report (kn-dev spec p11/02 R39), in the report page's
//! drawer: what the reader chose stays as it was shown, the records are read as the reader, and
//! when the data moved in between both figures are said. Kept on the page node as `drill`
//! (`{title, figure, previous, change, status, answer}` and `report_changed.rs`'s `changed`).

use serde_json::{Map, Value};

use crate::controller::{Controller, Env};
use crate::display::{message, record_route};
use crate::io::{Io, Reply};
use crate::json::{object, str_of};
use crate::models::chart::{SourceData, row_of, series_of};
use crate::models::pivot::{figure_name, figure_of};
use crate::models::record_list::link_with_query;
use crate::models::report_changed;
use crate::models::report_page::{node_of, write};
use crate::report::{change, dataset_of, datum_text, key_label, list_of};

const PATH: &str = "/api/report-drills";
/// A collection's own list page.
const LIST_ROUTE: &str = "core.app.records";

/// A figure's members of a data set: with no column, the whole row.
struct At {
    row: usize,
    column: Option<usize>,
    value: usize,
}

fn may_open(controller: &Controller, env: &Env<'_>, dataset: &str) -> bool {
    let listed = controller.report.as_ref().and_then(|it| it.listed(dataset));
    !env.read_only && listed.is_some_and(|one| one["drill"] == true)
}

/// `drill {row, column}` of a pivot of `dataset`.
pub(crate) fn open(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    dataset: &str,
    payload: &Value,
) {
    let table = controller
        .report
        .as_ref()
        .and_then(|it| it.dataset(dataset));
    let Some((row, column, value, _)) = table.and_then(|table| figure_of(table, payload)) else {
        return;
    };
    let at = At {
        row,
        column: Some(column),
        value,
    };
    start(controller, io, env, dataset, &at);
}

/// Whether a chart's points open their records (kn-dev spec p11/04 R22, R26).
pub(crate) fn point_opens(
    controller: &Controller,
    env: &Env<'_>,
    props: &Map<String, Value>,
) -> bool {
    props.get("drill") == Some(&Value::Bool(true))
        && props
            .get("source")
            .and_then(Value::as_str)
            .and_then(|source| dataset_of(controller, source))
            .is_some_and(|dataset| may_open(controller, env, dataset))
}

/// `drill {x, series}` of a chart: its x value's index and the id of the series pressed. With no
/// series named and several drawn, the whole row's records.
pub(crate) fn open_point(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    props: &Map<String, Value>,
    payload: &Value,
) {
    if !point_opens(controller, env, props) {
        return;
    }
    let Some((dataset, at)) = point_of(controller, env, props, payload) else {
        return;
    };
    start(controller, io, env, &dataset, &at);
}

fn point_of(
    controller: &Controller,
    env: &Env<'_>,
    props: &Map<String, Value>,
    payload: &Value,
) -> Option<(String, At)> {
    let source = props.get("source")?;
    let name = dataset_of(controller, source.as_str()?)?;
    let table = controller.report.as_ref()?.dataset(name)?;
    let SourceData::Ready(result) = crate::project::source_data(controller, Some(source)) else {
        return None;
    };
    let model = series_of(result, props, env.time_zone, None);
    let all = model["series"].as_array()?;
    let named = match all.as_slice() {
        [one] => Some(one),
        all => all.iter().find(|one| one["id"] == payload["series"]),
    };
    let x = usize::try_from(payload.get("x")?.as_u64()?).ok()?;
    let row = row_of(result, props, &model, x, named)?;
    // `block_form` names a row by its place in the result.
    let (row, column) = row["id"].as_str()?.split_once('-')?;
    let (row, column) = (row.parse().ok()?, column.parse::<usize>().ok()?);
    let measure = named.map_or(0, |one| one["measure"].as_u64().unwrap_or(0));
    let measure = props.get("measures")?.get(usize::try_from(measure).ok()?)?;
    let key = measure["value"].as_array()?.last()?;
    let value = list_of(table, "values")
        .iter()
        .position(|value| &value["key"] == key)?;
    // One series per value: they share the row's records.
    let whole = named.is_none() && props.contains_key("seriesBy");
    let column = if whole {
        list_of(table, "columns")
            .iter()
            .position(|column| column["kind"] == "total")
    } else {
        Some(column)
    };
    Some((name.to_owned(), At { row, column, value }))
}

fn start(controller: &mut Controller, io: &mut Io, env: &Env<'_>, dataset: &str, at: &At) {
    if !may_open(controller, env, dataset) {
        return;
    }
    let Some(node) = node_of(controller) else {
        return;
    };
    let Some(report) = controller.report.as_ref() else {
        return;
    };
    let Some(table) = report.dataset(dataset) else {
        return;
    };
    let At { row, column, value } = *at;
    let cell = column.map_or(&Value::Null, |column| &table["cells"][row][column][value]);
    let own = &table["values"][value];
    let before = cell.get("previous");
    let mut drill = object([
        ("status", Value::from("loading")),
        (
            "title",
            Value::from(figure_name(table, row, column, value, env)),
        ),
        (
            "figure",
            column.map_or(Value::Null, |_| {
                object([
                    ("label", own["label"].clone()),
                    ("text", Value::from(datum_text(own, &cell["value"], env))),
                ])
            }),
        ),
        (
            "previous",
            before.map_or(Value::Null, |before| {
                Value::from(message(
                    env,
                    "blocks.report.drill.previous",
                    &[("value", Value::from(datum_text(own, before, env)))],
                ))
            }),
        ),
        (
            "change",
            before
                .and_then(|before| change(own, &cell["value"], before, env))
                .unwrap_or(Value::Null),
        ),
    ]);
    let (definition, relationships) = report.named();
    let mut attributes = object([
        // The zone and the values the figure was built with.
        (
            "timeZone",
            report.result.as_ref().map_or(Value::Null, |result| {
                result
                    .get("timeZone")
                    .cloned()
                    .unwrap_or_else(|| Value::from(env.time_zone))
            }),
        ),
        ("dataset", Value::from(dataset)),
        ("row", table["rows"][row].clone()),
        ("value", own["key"].clone()),
    ]);
    if let Some(column) = column {
        attributes["column"] = table["columns"][column].clone();
    }
    if !report.shown.is_empty() {
        attributes["parameters"] = Value::Object(report.shown.clone());
    }
    if let Some(definition) = definition {
        attributes["definition"] = definition;
    }
    // What changed (kn-dev spec p11/03 R43) is asked with the same figure, when there is one before it.
    if before.is_some() {
        report_changed::keep(&mut drill, &attributes);
    }
    let request = write(
        "POST",
        PATH,
        "report-drills",
        None,
        attributes,
        relationships,
    );
    controller.set_local(io, &node, "drill", drill);
    if !controller.block_http(io, &node, "drill", request) {
        settle(controller, io, &node, "error", Value::Null);
    }
}

fn settle(controller: &mut Controller, io: &mut Io, node: &str, status: &str, answer: Value) {
    let Some(mut drill) = controller
        .local(node, "drill")
        .filter(|drill| drill.is_object())
        .cloned()
    else {
        return;
    };
    drill["status"] = Value::from(status);
    drill["answer"] = answer;
    controller.set_local(io, node, "drill", drill);
}

pub(crate) fn answered(controller: &mut Controller, io: &mut Io, node: &str, reply: &Reply) {
    let answer = reply
        .ok_body()
        .map(|body| body["data"]["attributes"].clone())
        .filter(|answer| str_of(&answer["records"], "status") == Some("ok"));
    match answer {
        Some(answer) => settle(controller, io, node, "ready", answer),
        None => settle(controller, io, node, "error", Value::Null),
    }
}

pub(crate) fn close(controller: &mut Controller, io: &mut Io, node: &str) {
    controller.block_cancel(io, node, "drill");
    controller.block_cancel(io, node, "explain");
    controller.set_local(io, node, "drill", Value::Null);
}

/// The records as rows of text; the first cell opens the record.
fn records(records: &Value, collection: Option<&str>, area: &str, env: &Env<'_>) -> Value {
    let fields = records["fields"].as_array().map_or(&[][..], Vec::as_slice);
    let columns = fields
        .iter()
        .map(|field| {
            object([
                ("label", field["label"].clone()),
                (
                    "numeric",
                    Value::Bool(matches!(str_of(field, "type"), Some("number" | "money"))),
                ),
            ])
        })
        .collect();
    let rows: Vec<Value> = records["rows"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|row| {
            let cells = fields
                .iter()
                .enumerate()
                .map(|(index, field)| Value::from(key_label(field, &row["cells"][index], env)))
                .collect();
            let id = str_of(row, "id").unwrap_or_default();
            object([
                ("key", Value::from(id)),
                ("cells", Value::Array(cells)),
                (
                    "link",
                    collection
                        .and_then(|collection| record_route(env, area, collection, id))
                        .unwrap_or(Value::Null),
                ),
            ])
        })
        .collect();
    let empty = if rows.is_empty() {
        Value::from(message(env, "blocks.report.drill.empty", &[]))
    } else {
        Value::Null
    };
    object([
        ("columns", Value::Array(columns)),
        ("rows", Value::Array(rows)),
        ("empty", empty),
    ])
}

pub(crate) fn model(controller: &Controller, node: &str, env: &Env<'_>) -> Value {
    let Some(drill) = controller
        .local(node, "drill")
        .filter(|drill| drill.is_object())
    else {
        return Value::Null;
    };
    let answer = drill.get("answer").unwrap_or(&Value::Null);
    let status = str_of(drill, "status").unwrap_or("loading");
    let figure = &answer["figure"];
    // The figure now, in the words of the one on the page: another text is another figure.
    let now = figure
        .is_object()
        .then(|| datum_text(&figure["value"], &figure["cell"]["value"], env));
    let shown = str_of(&drill["figure"], "text");
    // A whole row has no figure to compare.
    let moved = match now {
        _ if shown.is_none() => Value::Null,
        Some(now) if status == "ready" && Some(now.as_str()) != shown => Value::from(message(
            env,
            "blocks.report.drill.moved",
            &[("value", Value::from(now))],
        )),
        None if status == "ready" => Value::from(message(env, "blocks.report.drill.gone", &[])),
        _ => Value::Null,
    };
    let list = &answer["list"];
    let collection = str_of(list, "collection");
    let list_link = collection
        .and_then(|collection| {
            let query = crate::query::list_url(list["query"].as_object()?)?;
            let params = Map::from_iter([("collection".to_owned(), Value::from(collection))]);
            Some(link_with_query(env, Some(LIST_ROUTE), params, query))
        })
        .filter(Value::is_object)
        .map_or(Value::Null, |link| {
            object([
                (
                    "label",
                    Value::from(message(env, "blocks.report.drill.list", &[])),
                ),
                ("link", link),
            ])
        });
    let own = &answer["records"];
    object([
        ("title", drill["title"].clone()),
        ("status", Value::from(status)),
        (
            "error",
            if status == "error" {
                Value::from(message(env, "blocks.report.drill.failed", &[]))
            } else {
                Value::Null
            },
        ),
        ("figure", drill["figure"].clone()),
        ("moved", moved),
        ("previous", drill["previous"].clone()),
        ("change", drill["change"].clone()),
        ("changed", report_changed::model(drill, env)),
        (
            "records",
            if status == "ready" {
                records(own, collection, controller.area, env)
            } else {
                Value::Null
            },
        ),
        (
            "more",
            if own["more"] == true {
                Value::from(message(
                    env,
                    "blocks.report.drill.more",
                    &[(
                        "count",
                        Value::from(own["rows"].as_array().map_or(0, Vec::len)),
                    )],
                ))
            } else {
                Value::Null
            },
        ),
        ("list", list_link),
        (
            "closeLabel",
            Value::from(message(env, "blocks.report.close", &[])),
        ),
    ])
}
