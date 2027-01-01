#![allow(clippy::unwrap_used)]

use serde_json::{Value, json};

use crate::testing::{World, one, problems, sales};
use crate::{Paged, page};

fn block(id: &str, kind: &str, props: Value) -> Value {
    json!({"kind": "component", "id": id, "type": kind, "componentVersion": super::version(kind), "props": props})
}

fn holding(id: &str, kind: &str, props: Value, slot: &str, children: &[Value]) -> Value {
    let mut node = block(id, kind, props);
    node["slots"] = json!({slot: children});
    node
}

/// Two datasets: deals by stage and month with every total, and a list of deals.
fn laid(nodes: &[Value]) -> Value {
    json!({"schemaVersion": 1, "datasets": [
        {"key": "by_stage", "title": "By stage", "collection": "deals", "totals": ["rows", "columns"],
         "rows": [{"key": "stage", "field": "stage"}],
         "columns": [{"key": "grade", "field": "account.grade"}],
         "values": [{"key": "n", "fn": "count"}, {"key": "sum", "fn": "sum", "field": "amount.amount"}]},
        {"key": "rows", "kind": "records", "collection": "deals",
         "fields": [{"key": "name", "field": "name"}, {"key": "score", "field": "score"}]},
    ], "layout": {"nodes": nodes}})
}

fn total(name: &str) -> Value {
    json!({"$source": "by_stage", "path": ["total", name]})
}

fn stat(id: &str, name: &str) -> Value {
    block(id, "kn.stat", json!({"label": "Deals", "value": total(name)}))
}

fn chart(measures: &[&str]) -> Value {
    let measures: Vec<Value> = measures
        .iter()
        .map(|name| json!({"value": [name], "label": name}))
        .collect();
    block(
        "chart",
        "kn.chart",
        json!({
            "title": "Deals", "source": "by_stage", "rows": ["rows"], "x": ["stage", "value"], "xLabel": ["stage", "label"],
            "seriesBy": ["grade", "value"], "measures": measures,
        }),
    )
}

fn listed(id: &str) -> Value {
    block(
        id,
        "kn.data-table",
        json!({"source": "rows", "columns": [
        {"label": "Name", "path": ["name", "label"]}, {"label": "Score", "path": ["score", "value"]}]}),
    )
}

fn pivot(id: &str) -> Value {
    block(id, "kn.pivot", json!({"source": "by_stage", "title": "All"}))
}

fn paged(world: &World, definition: &Value) -> Paged {
    let mut facts = world.check(definition).1;
    loop {
        let (paged, checked) = page(definition, &facts);
        if checked.needs.is_empty() {
            return paged;
        }
        world.facts(&checked.needs, &mut facts);
    }
}

/// The page's blocks as `type`, holders with what they hold.
fn outline(nodes: &Value) -> Vec<String> {
    let nodes = nodes.as_array().unwrap().iter();
    nodes
        .map(|node| {
            let kind = node["type"].as_str().unwrap().trim_start_matches("kn.").to_owned();
            let held: Vec<String> = node["slots"].as_object().unwrap().values().flat_map(outline).collect();
            if held.is_empty() {
                kind
            } else {
                format!("{kind}({})", held.join(" "))
            }
        })
        .collect()
}

fn drawn(world: &World, definition: &Value) -> Vec<String> {
    outline(&paged(world, definition).layout["nodes"])
}

/// R24: four blocks that show data and five that hold them; no other block, no event or action, no
/// source but the report's own datasets, no name they do not have.
#[test]
fn allowed_blocks() {
    let world = sales(&json!({}));
    let found = |nodes: &[Value]| problems(&world, &laid(nodes));
    let everything = [
        holding("grid", "kn.grid", json!({}), "children", &[stat("one", "n")]),
        holding(
            "card",
            "kn.card",
            json!({"title": "A card"}),
            "children",
            &[chart(&["sum"])],
        ),
        holding(
            "tabs",
            "kn.tabs",
            json!({"label": "Tabs", "defaultTab": "b"}),
            "tabs",
            &[
                holding(
                    "tab_a",
                    "kn.tab",
                    json!({"key": "a", "label": "A"}),
                    "children",
                    &[pivot("pivot")],
                ),
                holding(
                    "tab_b",
                    "kn.tab",
                    json!({"key": "b", "label": "B"}),
                    "children",
                    &[listed("list")],
                ),
            ],
        ),
        holding(
            "section",
            "kn.section",
            json!({"title": "Last"}),
            "children",
            &[stat("two", "sum")],
        ),
    ];
    assert_eq!(found(&everything), Vec::<String>::new());

    let nodes = |node: Value| found(&[node]);
    let with = |mut node: Value, pointer: &str, value: Value| {
        let (at, name) = pointer.rsplit_once('/').unwrap();
        node.pointer_mut(at).unwrap()[name] = value;
        node
    };
    let at = |code: &str, rest: &str| vec![format!("{code} /layout/nodes/0{rest}")];
    for kind in [
        "kn.button",
        "kn.record-form",
        "kn.form",
        "kn.report",
        "kn.outlet",
        "acme.chart",
    ] {
        assert_eq!(
            nodes(with(pivot("p"), "/type", json!(kind))),
            at("REPORT_BLOCK_NOT_ALLOWED", "/type"),
            "{kind}"
        );
    }
    assert_eq!(
        nodes(with(pivot("p"), "/events", json!({}))),
        at("REPORT_MEMBER_UNKNOWN", "/events"),
        "a layout has no events"
    );
    assert_eq!(
        nodes(with(stat("s", "n"), "/props/route", json!("core.home"))),
        at("REPORT_BLOCK_INVALID", "/props/route")
    );
    assert_eq!(
        nodes(with(listed("l"), "/props/rowActions", json!([]))),
        at("REPORT_BLOCK_INVALID", "/props/rowActions")
    );
    // A binding is this report's, and nothing else.
    for binding in [
        json!({"$state": "x"}),
        json!({"$param": "id"}),
        json!({"$source": "elsewhere", "path": ["total", "n"]}),
        json!({"$source": "by_stage", "path": ["columns"]}),
    ] {
        let found = nodes(with(stat("s", "n"), "/props/value", binding.clone()));
        assert!(
            found[0].starts_with("REPORT_BLOCK_BINDING /layout/nodes/0/props/value"),
            "{binding}: {found:?}"
        );
    }
    assert_eq!(
        nodes(with(
            holding("c", "kn.card", json!({}), "children", &[pivot("p")]),
            "/props/title",
            total("n")
        )),
        at("REPORT_BLOCK_BINDING", "/props/title"),
        "a holder shows no data"
    );
    assert_eq!(
        nodes(with(pivot("p"), "/props/source", json!("d0"))),
        at("REPORT_BLOCK_BINDING", "/props/source")
    );
    assert_eq!(
        nodes(with(pivot("p"), "/props/source", json!("rows"))),
        at("REPORT_BLOCK_INVALID", "/props/source")
    );
    assert_eq!(nodes(stat("s", "gone")), at("REPORT_BLOCK_DATA", "/props/value/path"));
    assert_eq!(
        nodes(chart(&["gone"])),
        at("REPORT_BLOCK_DATA", "/props/measures/0/value")
    );
    // The blocks' own rules, said where they are.
    assert_eq!(
        nodes(holding("t", "kn.tabs", json!({"label": "Tabs"}), "tabs", &[pivot("p")])),
        at("REPORT_BLOCK_PLACEMENT", "/slots/tabs/0")
    );
    assert_eq!(
        nodes(with(pivot("p"), "/props/shading", json!("rainbow"))),
        at("REPORT_BLOCK_INVALID", "/props/shading")
    );
    assert_eq!(
        nodes(with(pivot("p"), "/componentVersion", json!("9.0.0"))),
        at("REPORT_BLOCK_INVALID", "/componentVersion")
    );
    assert_eq!(
        found(&[pivot("p"), pivot("p")]),
        ["REPORT_KEY_DUPLICATE /layout/nodes/1/id"]
    );
    let many: Vec<Value> = (0..4)
        .map(|g| {
            let children: Vec<Value> = (0..20).map(|n| pivot(&format!("p{g}_{n}"))).collect();
            holding(&format!("g{g}"), "kn.grid", json!({}), "children", &children)
        })
        .collect();
    assert_eq!(found(&many), ["REPORT_LIMIT_EXCEEDED /layout/nodes"]);
}

/// R24: without a layout the core draws each dataset the plain way.
#[test]
fn default_layout() {
    let world = sales(&json!({}));
    let month = json!({"key": "month", "field": "closedOn", "bucket": "month"});
    let stage = json!({"key": "stage", "field": "stage"});
    let grade = json!({"key": "grade", "field": "account.grade"});
    let count = json!({"key": "n", "fn": "count"});
    let sum = json!({"key": "sum", "fn": "sum", "field": "amount.amount"});
    let fee = json!({"key": "fee", "fn": "sum", "field": "fee.amount"});
    for (dataset, expected) in [
        (json!({}), "stat"),
        (json!({"values": [count, sum]}), "grid(stat stat)"),
        (json!({"rows": [month]}), "chart"),
        (json!({"rows": [month], "columns": [stage]}), "chart"),
        (
            json!({"rows": [month], "columns": [stage], "values": [count, sum]}),
            "pivot",
        ),
        (json!({"rows": [month], "values": [count, sum]}), "pivot"),
        (json!({"rows": [month, stage]}), "pivot"),
        (json!({"rows": [stage]}), "pivot"),
        (json!({"rows": [stage], "columns": [grade]}), "pivot"),
        // Amounts in more than one currency are no single figure.
        (json!({"values": [fee]}), "pivot"),
        (json!({"rows": [month], "values": [fee]}), "pivot"),
        (
            json!({"kind": "records", "fields": [{"key": "name", "field": "name"}]}),
            "data-table",
        ),
    ] {
        assert_eq!(drawn(&world, &one(&dataset)), [expected], "{dataset}");
    }
    // What the core draws passes the same check as what a person writes.
    for dataset in [
        json!({"values": [count, sum]}),
        json!({"rows": [month], "columns": [stage]}),
    ] {
        let paged = paged(&world, &one(&dataset));
        let report = core_views::validate(&core_views::Input {
            definition: &paged.layout,
            published: true,
            area: core_views::Area::App,
            catalog: &*super::BLOCKS,
            limits: core_views::Limits::default(),
            required_renderers: &[],
            existing: false,
            report_layout: true,
        });
        assert!(report.diagnostics.is_empty(), "{dataset}: {:?}", report.diagnostics);
    }
}

/// R25: the page is this caller's: no name of what they may not see, no heading over nothing, and
/// one block that says a dataset is closed.
#[test]
fn projected() {
    let mut two = chart(&["n", "sum"]);
    two["props"].as_object_mut().unwrap().remove("seriesBy");
    let definition = laid(&[
        holding(
            "card",
            "kn.card",
            json!({"title": "The money"}),
            "children",
            &[stat("one", "sum")],
        ),
        two,
        holding(
            "tabs",
            "kn.tabs",
            json!({"label": "Tabs", "defaultTab": "b"}),
            "tabs",
            &[
                holding(
                    "tab_a",
                    "kn.tab",
                    json!({"key": "a", "label": "A"}),
                    "children",
                    &[pivot("pivot")],
                ),
                holding(
                    "tab_b",
                    "kn.tab",
                    json!({"key": "b", "label": "B"}),
                    "children",
                    &[stat("two", "sum")],
                ),
            ],
        ),
        listed("list"),
    ]);
    let hides = |hidden: Value| sales(&json!({"scopes": hidden}));
    let all = sales(&json!({}));
    assert_eq!(problems(&all, &definition), Vec::<String>::new());
    let single = laid(&[chart(&["n"]), listed("list")]);
    assert_eq!(problems(&all, &single), Vec::<String>::new());

    let no_money = hides(json!({"deals": {"hidden": ["amount"]}}));
    let page = paged(&no_money, &definition);
    assert_eq!(
        outline(&page.layout["nodes"]),
        ["chart", "tabs(tab(pivot))", "data-table"]
    );
    let text = page.layout.to_string();
    assert!(
        !text.contains("sum") && !text.contains("The money") && !text.contains("defaultTab"),
        "{text}"
    );
    // Without its split a chart would draw wrong lines: the table instead.
    let no_grade = hides(json!({"accounts": {"hidden": ["grade"]}}));
    assert_eq!(drawn(&no_grade, &single), ["pivot", "data-table"]);
    let no_score = hides(json!({"deals": {"hidden": ["score"]}}));
    let list = paged(&no_score, &single).layout["nodes"][1]["props"]["columns"].clone();
    assert_eq!(list.as_array().unwrap().len(), 1, "{list}");
    // Nothing at all: one block a dataset, which the client draws as closed.
    let none = hides(json!({"deals": "none"}));
    let page = paged(&none, &definition);
    assert_eq!(outline(&page.layout["nodes"]), ["card(pivot)", "pivot"]);
    let states: Vec<&Value> = page.datasets.iter().map(|dataset| &dataset["status"]).collect();
    assert_eq!(states, ["noAccess", "noAccess"]);
}

/// Kn-dev spec p11/04 R28: dots stand at two values, so a reader who may see only one of them gets
/// the table and not a chart that could draw nothing.
#[test]
fn a_scatter_needs_both_its_values() {
    let mut dots = chart(&["n", "sum"]);
    let props = dots["props"].as_object_mut().unwrap();
    props.insert("kind".to_owned(), json!("scatter"));
    props.remove("seriesBy");
    let definition = laid(&[dots, listed("list")]);
    let all = sales(&json!({}));
    assert_eq!(problems(&all, &definition), Vec::<String>::new());
    assert_eq!(drawn(&all, &definition), ["chart", "data-table"]);
    let no_money = sales(&json!({"scopes": {"deals": {"hidden": ["amount"]}}}));
    assert_eq!(drawn(&no_money, &definition), ["pivot", "data-table"]);
    // Bars with one value left still say something true.
    let mut bars = definition;
    bars["layout"]["nodes"][0]["props"]["kind"] = json!("bar");
    assert_eq!(drawn(&no_money, &bars), ["chart", "data-table"]);
}
