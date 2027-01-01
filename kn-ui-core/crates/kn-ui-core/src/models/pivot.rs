//! `kn.pivot`'s model (kn-dev spec p11/02 R37, R38): a grouped dataset of a report's result as a
//! grid with every text written, or, in a compact size class, as an outline whose rows open a level
//! at a time, then their columns. Pure over the result; what is open is the report's (`ReportState.opened`),
//! and `drill` is the page's work (`report_page.rs`).

use std::collections::BTreeSet;

use serde_json::{Map, Value};

use crate::controller::{Controller, Env};
use crate::display::message;
use crate::json::{as_f64, canonical, object, str_of};
use crate::report::{change, dataset_of, datum_text, key_label, number_of};

pub(crate) const KEY: &str = "kn.pivot";
/// The strengths of a shaded cell.
const STEPS: f64 = 5.0;

/// The rows of an outline that are open.
type Opened = BTreeSet<String>;

fn list_of<'a>(value: &'a Value, name: &str) -> &'a [Value] {
    value
        .get(name)
        .and_then(Value::as_array)
        .map_or(&[], Vec::as_slice)
}

fn kind_of(member: &Value) -> &str {
    str_of(member, "kind").unwrap_or("group")
}

/// A grouped dataset with what its texts need.
struct Grid<'a> {
    dataset: &'a Value,
    env: &'a Env<'a>,
    row_keys: &'a [Value],
    column_keys: &'a [Value],
    values: &'a [Value],
    rows: &'a [Value],
    columns: &'a [Value],
    drill: bool,
}

impl<'a> Grid<'a> {
    fn new(dataset: &'a Value, drill: bool, env: &'a Env<'a>) -> Self {
        Self {
            dataset,
            env,
            row_keys: list_of(dataset, "rowKeys"),
            column_keys: list_of(dataset, "columnKeys"),
            values: list_of(dataset, "values"),
            rows: list_of(dataset, "rows"),
            columns: list_of(dataset, "columns"),
            drill,
        }
    }

    fn cell(&self, row: usize, column: usize, value: usize) -> &'a Value {
        &self.dataset["cells"][row][column][value]
    }

    /// The words of a member that is no group.
    fn special(&self, member: &Value) -> String {
        let key = if kind_of(member) == "other" {
            "blocks.report.key.other"
        } else {
            "blocks.report.key.total"
        };
        message(self.env, key, &[])
    }

    /// One text per key, the last one the member's own word when it is no group.
    fn heads(&self, keys: &[Value], member: &Value) -> Vec<String> {
        let own = list_of(member, "keys");
        keys.iter()
            .enumerate()
            .map(|(index, column)| match own.get(index) {
                Some(key) => key_label(column, key, self.env),
                None if index == own.len() => self.special(member),
                None => String::new(),
            })
            .collect()
    }

    fn name(&self, keys: &[Value], member: &Value) -> String {
        let heads: Vec<String> = self
            .heads(keys, member)
            .into_iter()
            .filter(|text| !text.is_empty())
            .collect();
        if heads.is_empty() {
            self.special(member)
        } else {
            heads.join(", ")
        }
    }

    /// The whole name of one column of figures.
    fn column_name(&self, column: usize, value: usize) -> String {
        let label = str_of(&self.values[value], "label").unwrap_or_default();
        if self.column_keys.is_empty() {
            return label.to_owned();
        }
        let name = self.name(self.column_keys, &self.columns[column]);
        if self.values.len() > 1 {
            format!("{name}, {label}")
        } else {
            name
        }
    }

    /// The header rows, outer first.
    fn head(&self) -> Vec<Value> {
        let depth = self.column_keys.len();
        let width = self.values.len().max(1);
        let mut out = Vec::new();
        for level in 0..depth {
            let mut cells: Vec<(String, String, usize, usize)> = Vec::new();
            for member in self.columns {
                let keys = list_of(member, "keys");
                if keys.len() < level {
                    // A word one row up reaches down to here.
                    continue;
                }
                let (id, text, deep) = match keys.get(level) {
                    Some(key) => (
                        canonical(&Value::from(keys[..=level].to_vec())),
                        key_label(&self.column_keys[level], key, self.env),
                        1,
                    ),
                    None => (String::new(), self.special(member), depth - level),
                };
                match cells.last_mut() {
                    Some(last) if !id.is_empty() && last.0 == id => last.2 += width,
                    _ => cells.push((id, text, width, deep)),
                }
            }
            out.push(Value::Array(
                cells
                    .into_iter()
                    .map(|(_, text, span, depth)| head_cell(&text, span, depth))
                    .collect(),
            ));
        }
        if depth == 0 || self.values.len() > 1 {
            out.push(Value::Array(
                self.columns
                    .iter()
                    .flat_map(|_| self.values)
                    .map(|value| head_cell(str_of(value, "label").unwrap_or_default(), 1, 1))
                    .collect(),
            ));
        }
        out
    }

    /// A figure's change (R37), when it has a comparison.
    fn change(&self, cell: &Value, value: usize) -> Option<Value> {
        change(
            &self.values[value],
            &cell["value"],
            cell.get("previous")?,
            self.env,
        )
    }

    fn figure(&self, row: usize, column: usize, value: usize, shade: Option<Value>) -> Value {
        let cell = self.cell(row, column, value);
        if cell.is_null() {
            return Value::Null;
        }
        let own = &self.values[value];
        let mut out = object([
            (
                "text",
                Value::from(datum_text(own, &cell["value"], self.env)),
            ),
            ("drill", Value::Bool(self.drill)),
        ]);
        if let Some(previous) = cell.get("previous") {
            out["previous"] = Value::from(datum_text(own, previous, self.env));
        }
        if let Some(change) = self.change(cell, value) {
            out["change"] = change;
        }
        if let Some(shade) = shade {
            out["shade"] = shade;
        }
        out
    }

    /// What a cell is shaded by: its size, or its signed change.
    fn weight(&self, row: usize, column: usize, value: usize, shading: &str) -> Option<f64> {
        let cell = self.cell(row, column, value);
        let read = |datum: &Value| match number_of(datum) {
            Value::String(text) => text.parse::<f64>().ok(),
            other => as_f64(&other),
        };
        let now = read(&cell["value"])?;
        match shading {
            "size" => Some(now.abs()),
            "change" => Some(now - read(cell.get("previous")?)?),
            _ => None,
        }
    }

    /// The strongest weight of each value among the groups: a total would pale the rest.
    fn scale(&self, shading: &str) -> Vec<f64> {
        let mut most = vec![0.0_f64; self.values.len()];
        for (r, row) in self.rows.iter().enumerate() {
            for (c, column) in self.columns.iter().enumerate() {
                if !self.grouped(row, column) {
                    continue;
                }
                for (value, most) in most.iter_mut().enumerate() {
                    if let Some(weight) = self.weight(r, c, value, shading) {
                        *most = most.max(weight.abs());
                    }
                }
            }
        }
        most
    }

    fn grouped(&self, row: &Value, column: &Value) -> bool {
        kind_of(row) == "group" && (self.column_keys.is_empty() || kind_of(column) == "group")
    }

    fn row(&self, index: usize, shading: &str, scale: &[f64]) -> Value {
        let member = &self.rows[index];
        let mut cells = Vec::new();
        for (c, column) in self.columns.iter().enumerate() {
            for (value, most) in scale.iter().enumerate() {
                let shade = self
                    .weight(index, c, value, shading)
                    .filter(|weight| self.grouped(member, column) && *weight != 0.0 && *most > 0.0)
                    .map(|weight| {
                        // At most five, at least one: the cast is exact.
                        let step = (weight.abs() / most * STEPS).ceil().clamp(1.0, STEPS) as u64;
                        let hue = match shading {
                            "size" => "size",
                            _ if weight > 0.0 => "up",
                            _ => "down",
                        };
                        object([("hue", Value::from(hue)), ("step", Value::from(step))])
                    });
                cells.push(self.figure(index, c, value, shade));
            }
        }
        object([
            ("key", Value::from(format!("r{index}"))),
            ("kind", Value::from(kind_of(member))),
            (
                "level",
                Value::from(list_of(member, "keys").len().saturating_sub(1)),
            ),
            (
                "heads",
                Value::Array(
                    self.heads(self.row_keys, member)
                        .into_iter()
                        .map(Value::from)
                        .collect(),
                ),
            ),
            ("label", Value::from(self.name(self.row_keys, member))),
            ("cells", Value::Array(cells)),
        ])
    }

    /// Every value of one row in one column: an outline leaves none out (R38). Each
    /// says its own name when there are several.
    fn figures(&self, row: usize, column: usize) -> Value {
        let several = self.values.len() > 1;
        let figures = self.values.iter().enumerate().filter_map(|(value, own)| {
            let figure = self.figure(row, column, value, None);
            let text = figure.get("text")?.clone();
            let label = own.get("label").filter(|_| several).cloned();
            Some(object([
                ("label", label.unwrap_or(Value::Null)),
                ("text", text),
                (
                    "change",
                    figure.get("change").cloned().unwrap_or(Value::Null),
                ),
                ("column", Value::from(column * self.values.len() + value)),
                ("drill", Value::Bool(self.drill)),
            ]))
        });
        Value::Array(figures.collect())
    }

    /// The column a row of the outline shows at once: its only one, or the whole row's.
    fn outline_column(&self) -> Option<usize> {
        if self.column_keys.is_empty() {
            return Some(0);
        }
        self.columns
            .iter()
            .position(|column| kind_of(column) == "total")
    }

    /// A row of the result as one entry, which opens its columns where the table has any.
    fn member(
        &self,
        at: (usize, &str, usize),
        label: String,
        opened: &Opened,
        out: &mut Vec<Value>,
    ) {
        let (row, kind, level) = at;
        let split = !self.column_keys.is_empty();
        let open = split.then(|| opened.contains(&split_id(&self.rows[row])));
        let key = format!("r{row}");
        out.push(entry(&key, kind, level, label, self.shown(row), open));
        if open != Some(true) {
            return;
        }
        for (column, member) in self.columns.iter().enumerate() {
            let kind = kind_of(member);
            let figures = self.figures(row, column);
            if kind != "total" && figures != Value::Array(Vec::new()) {
                let name = self.name(self.column_keys, member);
                let key = format!("r{row}.{column}");
                out.push(entry(&key, kind, level + 1, name, figures, None));
            }
        }
    }

    /// What a row shows before it is opened.
    fn shown(&self, row: usize) -> Value {
        self.outline_column().map_or_else(
            || Value::Array(Vec::new()),
            |column| self.figures(row, column),
        )
    }

    /// The outline's rows under `prefix`, a level at a time (R38).
    fn outline(&self, prefix: &[Value], opened: &Opened, out: &mut Vec<Value>) {
        let level = prefix.len();
        let depth = self.row_keys.len();
        let mut seen: BTreeSet<String> = BTreeSet::new();
        for (index, member) in self.rows.iter().enumerate() {
            let keys = list_of(member, "keys");
            if keys.len() < level || keys[..level] != *prefix {
                continue;
            }
            let Some(key) = keys.get(level) else {
                if kind_of(member) == "other" {
                    self.member((index, "other", level), self.special(member), opened, out);
                }
                continue;
            };
            let label = key_label(&self.row_keys[level], key, self.env);
            if level + 1 == depth {
                self.member((index, "group", level), label, opened, out);
                continue;
            }
            let own = &keys[..=level];
            let id = canonical(&Value::from(own.to_vec()));
            if !seen.insert(id.clone()) {
                continue;
            }
            let figures = self
                .rows
                .iter()
                .position(|row| kind_of(row) == "subtotal" && list_of(row, "keys") == own);
            let open = opened.contains(&id);
            let figures = figures.map_or_else(|| Value::Array(Vec::new()), |row| self.shown(row));
            let key = format!("g{index}.{level}");
            out.push(entry(&key, "group", level, label, figures, Some(open)));
            if open {
                self.outline(own, opened, out);
            }
        }
        if level == 0 {
            for (index, member) in self.rows.iter().enumerate() {
                if kind_of(member) == "total" {
                    self.member((index, "total", 0), self.special(member), opened, out);
                }
            }
        }
    }
}

/// One entry of the outline; `open` is `None` for one that opens nothing.
fn entry(
    key: &str,
    kind: &str,
    level: usize,
    label: String,
    figures: Value,
    open: Option<bool>,
) -> Value {
    object([
        ("key", Value::from(key)),
        ("kind", Value::from(kind)),
        ("level", Value::from(level)),
        ("label", Value::from(label)),
        ("figures", figures),
        ("expandable", Value::Bool(open.is_some())),
        ("open", Value::Bool(open == Some(true))),
    ])
}

/// What the report keeps of a row whose columns are open; an outer row's is its keys alone.
fn split_id(row: &Value) -> String {
    format!("{} {}", kind_of(row), canonical(&row["keys"]))
}

fn head_cell(text: &str, span: usize, depth: usize) -> Value {
    object([
        ("text", Value::from(text)),
        ("span", Value::from(span)),
        ("depth", Value::from(depth)),
    ])
}

/// The row of the result an outline row `r<row>` or one of its columns, `r<row>.<column>`, is of.
fn row_of(key: &str) -> Option<usize> {
    let row = key.strip_prefix('r')?;
    row.split_once('.').map_or(row, |(row, _)| row).parse().ok()
}

/// What `toggle` on an outline row opens or closes.
fn opens(dataset: &Value, key: &str) -> Option<String> {
    if let Some(keys) = outer(dataset, key) {
        return Some(canonical(&Value::from(keys)));
    }
    let split = !key.contains('.') && !list_of(dataset, "columnKeys").is_empty();
    let row = row_of(key).filter(|_| split)?;
    list_of(dataset, "rows").get(row).map(split_id)
}

/// The outer keys an outline row `g<row>.<level>` stands for.
fn outer(dataset: &Value, key: &str) -> Option<Vec<Value>> {
    let (row, level) = key.strip_prefix('g')?.split_once('.')?;
    let (row, level) = (row.parse::<usize>().ok()?, level.parse::<usize>().ok()?);
    list_of(list_of(dataset, "rows").get(row)?, "keys")
        .get(..=level)
        .map(<[Value]>::to_vec)
}

/// The figure `{row, column}` of a `drill` event: its members of the result, its value's index.
pub(crate) fn figure_of<'a>(
    dataset: &'a Value,
    payload: &Value,
) -> Option<(usize, usize, usize, &'a Value)> {
    let rows = list_of(dataset, "rows");
    let key = str_of(payload, "row")?;
    let row = match outer(dataset, key) {
        Some(keys) => rows
            .iter()
            .position(|row| kind_of(row) == "subtotal" && list_of(row, "keys") == keys)?,
        None => row_of(key)?,
    };
    let values = list_of(dataset, "values").len();
    let at = usize::try_from(payload.get("column")?.as_u64()?).ok()?;
    let (column, value) = (at.checked_div(values)?, at % values);
    let cell = dataset["cells"].get(row)?.get(column)?.get(value)?;
    (!cell.is_null()).then_some((row, column, value, cell))
}

/// The whole name of a figure: its row, its column and its value.
pub(crate) fn figure_name(
    dataset: &Value,
    row: usize,
    column: Option<usize>,
    value: usize,
    env: &Env<'_>,
) -> String {
    let grid = Grid::new(dataset, false, env);
    let row = grid.name(grid.row_keys, &grid.rows[row]);
    match column {
        Some(column) => format!("{row}, {}", grid.column_name(column, value)),
        None => row,
    }
}

/// The model of a dataset.
pub(crate) fn pivot_model(
    dataset: &Value,
    props: &Map<String, Value>,
    label: &str,
    compact: bool,
    drill: bool,
    opened: &BTreeSet<String>,
    env: &Env<'_>,
) -> Value {
    let grid = Grid::new(dataset, drill, env);
    let title = props
        .get("title")
        .and_then(Value::as_str)
        .filter(|title| !title.is_empty());
    let none = !grid.row_keys.is_empty() && grid.rows.iter().all(|row| kind_of(row) == "total");
    let shading = props
        .get("shading")
        .and_then(Value::as_str)
        .unwrap_or("none");
    let mut columns = Vec::new();
    for (index, column) in grid.columns.iter().enumerate() {
        for value in 0..grid.values.len() {
            columns.push(object([
                ("label", Value::from(grid.column_name(index, value))),
                ("kind", Value::from(kind_of(column))),
            ]));
        }
    }
    let mut outline = Vec::new();
    let mut rows = Vec::new();
    if compact && !none {
        grid.outline(&[], opened, &mut outline);
    } else if !none {
        let scale = grid.scale(shading);
        rows = (0..grid.rows.len())
            .map(|row| grid.row(row, shading, &scale))
            .collect();
    }
    object([
        ("data", Value::from("ready")),
        ("label", Value::from(title.unwrap_or(label))),
        ("title", title.map_or(Value::Null, Value::from)),
        (
            "empty",
            if none {
                Value::from(message(env, "blocks.report.empty", &[]))
            } else {
                Value::Null
            },
        ),
        (
            "mode",
            Value::from(if compact { "outline" } else { "grid" }),
        ),
        (
            "rowHeads",
            Value::Array(
                grid.row_keys
                    .iter()
                    .map(|key| Value::from(str_of(key, "label").unwrap_or_default()))
                    .collect(),
            ),
        ),
        ("head", Value::Array(grid.head())),
        ("columns", Value::Array(columns)),
        ("rows", Value::Array(rows)),
        ("outline", Value::Array(outline)),
    ])
}

/// The node's model: its report source's dataset, drawn as it stands.
pub(crate) fn model(
    controller: &Controller,
    node: &str,
    props: &Map<String, Value>,
    env: &Env<'_>,
) -> Value {
    let source = props
        .get("source")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let key = dataset_of(controller, source).unwrap_or_default();
    let report = controller.report.as_ref();
    let listed = report.and_then(|report| report.listed(key));
    let label = listed
        .and_then(|listed| str_of(listed, "title"))
        .unwrap_or_default();
    let pending = |data: &str| object([("data", Value::from(data)), ("label", Value::from(label))]);
    let Some(report) = report else {
        return pending("error");
    };
    if report.result.is_none() && report.failed.is_none() {
        return pending("pending");
    }
    let Some(dataset) = report.dataset(key).filter(|dataset| {
        str_of(dataset, "status") == Some("ok") && str_of(dataset, "kind") != Some("records")
    }) else {
        return pending("error");
    };
    let none = BTreeSet::new();
    pivot_model(
        dataset,
        props,
        label,
        env.compact,
        listed.is_some_and(|listed| listed["drill"] == true) && !env.read_only,
        report.opened.get(node).unwrap_or(&none),
        env,
    )
}

/// `toggle {row}` opens or closes a row of the outline; `drill` is the page's.
pub(crate) fn event(
    controller: &mut Controller,
    io: &mut crate::io::Io,
    env: &Env<'_>,
    node: &str,
    props: &Map<String, Value>,
    name: &str,
    payload: &Value,
) -> bool {
    let source = props
        .get("source")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let Some(key) = dataset_of(controller, source).map(str::to_owned) else {
        return true;
    };
    match name {
        "toggle" => {
            let Some(report) = controller.report.as_mut() else {
                return true;
            };
            let Some(id) = report
                .dataset(&key)
                .and_then(|dataset| opens(dataset, str_of(payload, "row")?))
            else {
                return true;
            };
            let opened = report.opened.entry(node.to_owned()).or_default();
            if !opened.remove(&id) {
                opened.insert(id);
            }
            controller.touched(io);
            true
        }
        "drill" => {
            crate::models::report_drill::open(controller, io, env, &key, payload);
            true
        }
        _ => false,
    }
}

#[cfg(test)]
#[path = "pivot_tests.rs"]
mod tests;
