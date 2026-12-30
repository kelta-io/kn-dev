//! R57 and R58's benches (kn-dev spec p2/46): the core's own time, network excluded (the answers
//! are given at once). Each case scales a render fixture to the spec's size, replays it to the
//! measured step, and times that step's `handle` (the best of `RUNS` replays, so a cold cache or
//! a scheduler hiccup does not fail it). A case over its threshold fails the run.
//! `cargo bench -p kn-ui-core --bench core -- <text>` runs only the cases whose name has the text.
//!
//! `cargo bench -p kn-ui-core` (nightly; release). `KN_BENCH_REPORT=<file>` appends the timings
//! as Markdown rows for `reports/p2-46-ui-core-performance.md`.

#![allow(clippy::expect_used, clippy::print_stdout)] // a bench reports on stdout and fails loudly

use std::path::Path;
use std::time::{Duration, Instant};

use kn_ui_core::UiCore;
use serde_json::{Value, json};

const RUNS: usize = 15;

fn fixture(name: &str) -> Value {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../kn-protocol/ui/conformance/render")
        .join(name);
    serde_json::from_str(&std::fs::read_to_string(path).expect("a fixture")).expect("JSON")
}

fn inputs(fixture: &Value) -> Vec<Value> {
    fixture["steps"]
        .as_array()
        .expect("steps")
        .iter()
        .map(|step| step["input"].clone())
        .collect()
}

/// The render answer's definition, with the served limits raised to the schema's ceilings so a
/// scaled view is admitted.
fn definition(inputs: &mut [Value]) -> &mut Value {
    let data = &mut inputs[2]["result"]["body"]["data"];
    let limits = &mut data["meta"]["effectiveLimits"];
    limits["maxNodes"] = json!(10_000);
    limits["maxSourcePageSize"] = json!(1000);
    limits["maxBytes"] = json!(16_777_216);
    &mut data["attributes"]["definition"]
}

/// The best time of the steps `measured` after replaying the ones before.
fn time(fixture: &Value, inputs: &[Value], measured: std::ops::Range<usize>) -> Duration {
    let mut best = Duration::MAX;
    for _ in 0..RUNS {
        let mut core = UiCore::new(
            &fixture["catalog"],
            fixture["manifest"].clone(),
            fixture["context"].clone(),
        );
        for input in &inputs[..measured.start] {
            core.handle(input, None);
        }
        let start = Instant::now();
        let mut last = Vec::new();
        for input in &inputs[measured.clone()] {
            last = std::hint::black_box(core.handle(input, None)).patches;
        }
        best = best.min(start.elapsed());
        // A case that patches nothing, or draws an error, measures nothing: the scaled fixture
        // went wrong.
        let drawn = Value::Array(last).to_string();
        assert!(
            drawn != "[]"
                && !drawn.contains("VIEW_UNAVAILABLE")
                && !drawn.contains(r#""data":"error""#),
            "the measured steps drew {drawn:.300}"
        );
    }
    best
}

/// `open` to the first tree for a 200-node view (R57: 10 ms natively).
fn open() -> Duration {
    let fixture = fixture("bindings/kinds.json");
    let mut inputs = inputs(&fixture);
    let nodes: Vec<Value> = (0..200)
        .map(|n| {
            if n % 2 == 0 {
                json!({"kind": "component", "id": format!("n{n}"), "type": "kn.section", "componentVersion": "1.1.0",
                       "props": {"title": {"$state": "name"}}, "slots": {}, "events": {}})
            } else {
                json!({"kind": "text", "id": format!("n{n}"), "value": {"$source": "items", "path": ["data", 0, "attributes", "name"]}})
            }
        })
        .collect();
    definition(&mut inputs)["nodes"] = Value::Array(nodes);
    let steps = inputs.len().min(4);
    time(&fixture, &inputs[..steps], 0..steps)
}

/// A field `change` on a 60-field form (R58: 8 ms).
fn form_change() -> Duration {
    let fixture = fixture("models/kn.record-form.json");
    let mut inputs = inputs(&fixture);
    let fields = &mut inputs[4]["result"]["body"]["data"]["attributes"]["fields"];
    let mut list = fields.as_array().cloned().unwrap_or_default();
    for n in 0..(60 - list.len().min(60)) {
        list.push(json!({"name": format!("extra{n}"), "type": "string", "maxLength": 80}));
    }
    *fields = Value::Array(list);
    time(&fixture, &inputs[..7], 6..7)
}

/// The data-table fixture with its page size raised to `size` and its first page `first` rows.
fn table(size: usize, first: usize) -> (Value, Vec<Value>) {
    let fixture = fixture("models/kn.data-table.json");
    let mut inputs = inputs(&fixture);
    definition(&mut inputs)["sources"]["jobs"]["pageSize"] = json!(size);
    inputs[3]["result"]["body"]["data"] = Value::Array(rows(first, 1));
    // The fixture's first select names a row the page lacks (no patch); keep it absent.
    inputs[4]["payload"]["key"] = json!("absent");
    (fixture, inputs)
}

fn rows(count: usize, offset: usize) -> Vec<Value> {
    (0..count)
        .map(|n| {
            json!({"type": "jobs", "id": format!("j{}", n + offset),
                   "attributes": {"name": format!("Job {}", n + offset), "runtime": 1000 + n, "size": "1500",
                                  "startedAt": "2026-03-30T08:15:00Z", "status": "done"}})
        })
        .collect()
}

/// `loadMore` appending 50 rows to a 1,000-row table (R58: 8 ms), held per input: the event to
/// its patch (the page loading), then the page's answer to its patch (the rows). The table draws
/// every row, so each costs a full table; the chain of both is printed beside.
fn list_load_more() -> Duration {
    let (fixture, mut inputs) = table(1000, 1000);
    inputs[7]["result"]["body"]["data"] = Value::Array(rows(50, 1001));
    let event = time(&fixture, &inputs[..8], 6..7);
    let answer = time(&fixture, &inputs[..8], 7..8);
    println!(
        "  list_load_more: the event {:.3} ms, the answer {:.3} ms",
        event.as_secs_f64() * 1000.0,
        answer.as_secs_f64() * 1000.0
    );
    event.max(answer)
}

/// A source answer that re-fills a 1,000-row table (R58: 8 ms): what a state write that re-filters
/// a source costs once its read answers.
fn refilter() -> Duration {
    let (fixture, inputs) = table(1000, 1000);
    time(&fixture, &inputs[..4], 3..4)
}

/// kn-dev spec p8/14 R31: the page answer of a 50-row record list with 8 columns, 3 of them with
/// two display rules each (the existing list threshold, R58's 8 ms). Each rule compiles once per
/// session; every cell evaluates its rules.
fn list_50_rows_with_rules() -> Duration {
    let fixture = fixture("models/kn.record-list.json");
    let mut inputs = inputs(&fixture);
    let node = &mut definition(&mut inputs)["nodes"][0]["props"];
    node["columnLayout"] = json!([
        {"field": "name"}, {"field": "amount"}, {"field": "done"}, {"field": "project"},
        {"field": "owner.email"}, {"field": "score"}, {"field": "rank"}, {"field": "state"}
    ]);
    let rules = |field: &str| {
        json!({"format": {"kind": "number", "digits": 1}, "rules": [
            {"when": format!("{field} > 100"), "icon": "trending-up", "tone": "success"},
            {"when": format!("{field} < 0"), "icon": "trending-down", "tone": "danger"}
        ]})
    };
    // Rules type the fields by their storage.
    for entry in inputs[3]["result"]["body"]["data"]
        .as_array_mut()
        .expect("field types")
    {
        if entry["id"] == "number" {
            entry["attributes"]["storageType"] = json!("decimal");
        }
    }
    let fields = inputs[4]["result"]["body"]["data"]["attributes"]["fields"]
        .as_array_mut()
        .expect("fields");
    for field in fields.iter_mut() {
        if field["name"] == "amount" {
            field["display"] = rules("amount");
        }
    }
    fields.push(json!({"name": "score", "type": "number", "display": rules("score")}));
    fields.push(json!({"name": "rank", "type": "number", "display": rules("rank")}));
    let rows: Vec<Value> = (0..50)
        .map(|n| {
            json!({"type": "items", "id": format!("r{n}"),
                   "attributes": {"name": format!("Item {n}"), "amount": n * 7 - 20, "done": n % 2 == 0,
                                  "state": "open", "score": n * 5, "rank": 60 - n * 3},
                   "relationships": {"owner": {"data": {"id": "u7", "type": "users"}},
                                     "project": {"data": {"id": "p2", "type": "projects"}, "meta": {"label": "Projected"}}}})
        })
        .collect();
    inputs[6]["result"]["body"]["data"] = Value::Array(rows);
    // The rules draw: a scaled fixture that lost them would measure nothing.
    let mut core = UiCore::new(
        &fixture["catalog"],
        fixture["manifest"].clone(),
        fixture["context"].clone(),
    );
    for input in &inputs[..7] {
        core.handle(input, None);
    }
    let drawn = core.tree("s1").expect("the session").to_string();
    assert!(
        drawn.contains("trending-up") && drawn.contains("trending-down"),
        "no rule drew"
    );
    time(&fixture, &inputs[..7], 6..7)
}

/// A JSON:API answer to effect `id`.
fn answer(id: &Value, body: Value) -> Value {
    json!({"kind": "answer", "id": id, "result": {"status": 200,
           "headers": {"Content-Type": "application/vnd.api+json"}, "body": body}})
}

fn query_of<'a>(effect: &'a Value, name: &str) -> Option<&'a str> {
    effect["query"]
        .as_array()?
        .iter()
        .find(|pair| pair[0] == name)
        .and_then(|pair| pair[1].as_str())
}

/// The tree's server: `TEMPLATES` templates in pages, each with `STAGES` stages, every node
/// expandable.
fn tree_server(effect: &Value) -> Option<Value> {
    const TEMPLATES: usize = 2000;
    const STAGES: usize = 200;
    let path = effect["path"].as_str()?;
    let page = |rows: Vec<Value>, total: usize, size: usize| {
        json!({"data": rows, "jsonapi": {"version": "1.1"},
               "meta": {"page": {"total": total, "totalPages": total.div_ceil(size)}}})
    };
    let size: usize = query_of(effect, "page[size]")
        .and_then(|size| size.parse().ok())
        .unwrap_or(200);
    let number: usize = query_of(effect, "page[number]")
        .and_then(|number| number.parse().ok())
        .unwrap_or(1);
    let body = match path {
        "/api/templates" => {
            let start = (number - 1) * size;
            let rows = (start..TEMPLATES.min(start + size))
                .map(|n| json!({"type": "templates", "id": format!("t{n}"), "attributes": {"name": format!("Template {n:04}")}}))
                .collect();
            page(rows, TEMPLATES, size)
        }
        "/api/stages" => {
            let parent = query_of(effect, "filter[template][eq]").unwrap_or("t0");
            let rows = (0..STAGES.min(size))
                .map(|n| json!({"type": "stages", "id": format!("{parent}s{n}"), "attributes": {"name": format!("Stage {n:03}")}}))
                .collect();
            page(rows, STAGES, size)
        }
        aggregate if aggregate.ends_with("/_aggregate") => {
            // Every node has one child: `filter[<field>][in]` names the parents counted.
            let (field, ids) = effect["query"].as_array()?.iter().find_map(|pair| {
                let name = pair[0].as_str()?;
                let field = name.strip_prefix("filter[")?.strip_suffix("][in]")?;
                Some((field.to_owned(), pair[1].as_str()?))
            })?;
            let groups: Vec<Value> = ids
                .split(',')
                .map(|id| json!({"count": 1, "key": {field.as_str(): id}}))
                .collect();
            json!({"data": {"type": "record-aggregates", "id": "00000000000000000000000000000000",
                            "attributes": {"groups": groups}}, "jsonapi": {"version": "1.1"}})
        }
        _ => return None,
    };
    Some(answer(&effect["id"], body))
}

/// `input`, then every `http` effect answered by `server` until none is left; the last patches.
fn serve(core: &mut UiCore, input: &Value, server: &dyn Fn(&Value) -> Option<Value>) -> Vec<Value> {
    let mut queue = vec![input.clone()];
    let mut patches = Vec::new();
    while let Some(input) = queue.pop() {
        let output = core.handle(&input, None);
        if !output.patches.is_empty() {
            patches = output.patches;
        }
        queue.extend(
            output
                .effects
                .iter()
                .filter(|effect| effect["kind"] == "http")
                .filter_map(server),
        );
    }
    patches
}

/// An expand in a tree of 10,000 nodes with 2,000 visible rows (R58: 8 ms; p2/42 R27's seed):
/// ten root pages of 200 shown with `#more`, then ArrowRight on the first, its children's page
/// and their counts answered.
fn tree_expand() -> Duration {
    let fixture = fixture("models/kn.tree.json");
    let mut inputs = inputs(&fixture);
    definition(&mut inputs)["nodes"][0]["props"]["pageSize"] = json!(200);
    let more = json!({"generation": "2", "kind": "event", "name": "activate", "node": "tree",
                      "payload": {"key": "#more"}, "session": "s1"});
    let expand = &inputs[6];
    let mut best = Duration::MAX;
    for _ in 0..RUNS {
        let mut core = UiCore::new(
            &fixture["catalog"],
            fixture["manifest"].clone(),
            fixture["context"].clone(),
        );
        for input in &inputs[..4] {
            serve(&mut core, input, &tree_server);
        }
        for _ in 0..9 {
            serve(&mut core, &more, &tree_server);
        }
        // The model draws a window of the rows; `count` is how many are visible (shown).
        let visible = core
            .tree("s1")
            .and_then(|tree| tree.pointer("/root/slots/children/0/model/count").cloned())
            .and_then(|count| count.as_u64())
            .unwrap_or(0);
        assert!(visible >= 2000, "the tree shows {visible} rows");
        let start = Instant::now();
        let patches = std::hint::black_box(serve(&mut core, expand, &tree_server));
        best = best.min(start.elapsed());
        let drawn = Value::Array(patches).to_string();
        assert!(
            drawn.contains(r#""path":"/model/count","value":2200"#),
            "the expand drew {drawn:.300}"
        );
    }
    best
}

/// A case: its name, its measure and its limit in milliseconds.
/// Kn-dev spec p2/45 R45: `kn.map` over 2,000 points, from the rows' answer through the
/// viewport's fit, tiles and clusters (16 ms on the CI runner).
fn map_points() -> Duration {
    let fixture = fixture("models/kn.map.json");
    let mut inputs = inputs(&fixture);
    let view = definition(&mut inputs);
    view["nodes"][0]["props"]["maxPoints"] = json!(2000);
    // A query page holds at most 1,000 rows; an aggregate's answer is read whole, so it carries
    // the 2,000 rows here (the map reads `data` either way).
    view["sources"]["all"] =
        json!({"kind": "aggregate", "collection": "sites", "groupBy": ["name"]});
    // A deterministic spread over western Europe: 50 × 40 points, 0.25° apart.
    let rows: Vec<Value> = (0..2000)
        .map(|index| {
            let latitude = 43.0 + f64::from(index / 50) * 0.25;
            let longitude = -4.0 + f64::from(index % 50) * 0.25;
            json!({
                "type": "sites",
                "id": format!("p{index}"),
                "attributes": {
                    "name": format!("Site {index}"),
                    "where": {"latitude": latitude, "longitude": longitude},
                },
            })
        })
        .collect();
    inputs[3]["result"]["body"]["data"] = Value::Array(rows);
    // An aggregate's rows wait for its collection's definition, which labels their keys (spec
    // p8/36 R37): it is answered before the measured steps.
    let mut core = UiCore::new(
        &fixture["catalog"],
        fixture["manifest"].clone(),
        fixture["context"].clone(),
    );
    let effects: Vec<Value> = inputs[..3]
        .iter()
        .flat_map(|input| core.handle(input, None).effects)
        .collect();
    let id_of = |path: &str| {
        effects
            .iter()
            .find(|effect| effect["path"] == path)
            .unwrap_or_else(|| panic!("no read of {path}: {effects:?}"))["id"]
            .clone()
    };
    inputs[3]["id"] = id_of("/api/sites/_aggregate");
    let sites = json!({"data": {"type": "collection-definitions", "id": "sites",
                       "attributes": {"name": "sites", "displayName": "Sites", "displayField": "name",
                                      "readOnly": false, "fields": [
                                          {"name": "name", "type": "string"},
                                          {"name": "where", "type": "geolocation"}]}},
                       "jsonapi": {"version": "1.1"}});
    inputs.insert(
        3,
        answer(&id_of("/api/collection-definitions/sites"), sites),
    );
    time(&fixture, &inputs, 4..6)
}

const WIDE_FIELDS: usize = 109;
const WIDE_SECTIONS: usize = 11;
const WIDE_LISTS: usize = 15;

/// The wide record's server: `items` with `WIDE_FIELDS` fields, one record, and `WIDE_LISTS`
/// child collections of three rows each.
fn child_definition(child: &str) -> Value {
    json!({"type": "collection-definitions", "id": child,
           "attributes": {"name": child, "displayName": child, "displayField": "title",
                          "readOnly": false, "fields": [
                              {"name": "title", "type": "string"},
                              {"name": "amount", "type": "number"},
                              {"name": "item", "type": "reference", "reference": {"target": "items"}}]}})
}

fn wide_server(effect: &Value) -> Option<Value> {
    let path = effect["path"].as_str()?;
    let types = ["string", "number", "datetime", "string", "number"];
    let body = if path == "/api/field-types" {
        let rows: Vec<Value> = ["string", "number", "datetime", "reference"]
            .iter()
            .map(|key| {
                json!({"type": "field-types", "id": key,
                              "attributes": {"key": key, "renderer": key, "companions": []}})
            })
            .collect();
        json!({"data": rows, "jsonapi": {"version": "1.1"}})
    } else if path == "/api/collection-definitions/items" {
        // As a real tenant's: each field with its label, help text and a picklist's values, so
        // a copy of the schema per field (what made it slow) costs what it does there.
        let choices: Vec<Value> = (0..30)
            .map(|v| json!({"value": format!("v{v}"), "label": format!("Choice {v}")}))
            .collect();
        let mut fields: Vec<Value> = (0..WIDE_FIELDS)
            .map(|n| json!({"name": format!("f{n}"), "type": types[n % types.len()],
                            "displayName": format!("Field {n}"), "description": "Help text. ".repeat(30),
                            "picklist": {"values": choices}}))
            .collect();
        fields
            .push(json!({"name": "owner", "type": "reference", "reference": {"target": "users"}}));
        json!({"data": {"type": "collection-definitions", "id": "items",
                        "attributes": {"name": "items", "displayName": "Items", "displayField": "f0",
                                       "readOnly": false, "fields": fields}},
               "jsonapi": {"version": "1.1"}})
    } else if path == "/api/collection-definitions/users" {
        json!({"data": {"type": "collection-definitions", "id": "users",
                        "attributes": {"name": "users", "displayName": "Users", "displayField": "name",
                                       "readOnly": false, "fields": [{"name": "name", "type": "string"}]}},
               "jsonapi": {"version": "1.1"}})
    } else if let Some(child) = path.strip_prefix("/api/collection-definitions/") {
        json!({"data": child_definition(child), "jsonapi": {"version": "1.1"}})
    } else if path == "/api/collection-definitions" {
        // The related lists' definitions in one read (spec p2/46 R14).
        let names = effect["query"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|pair| pair[0] == "filter[name][in]")
            .and_then(|pair| pair[1].as_str())
            .unwrap_or_default();
        let rows: Vec<Value> = names.split(',').map(child_definition).collect();
        json!({"data": rows, "jsonapi": {"version": "1.1"}})
    } else if path == "/api/items/r1" {
        let mut attributes = serde_json::Map::new();
        for n in 0..WIDE_FIELDS {
            let value = match types[n % types.len()] {
                "number" => json!(n * 7),
                "datetime" => json!("2026-11-01T09:30:00Z"),
                _ => json!(format!("Value {n}")),
            };
            attributes.insert(format!("f{n}"), value);
        }
        json!({"data": {"type": "items", "id": "r1", "attributes": attributes,
                        "relationships": {"owner": {"data": {"type": "users", "id": "u7"}}}},
               "included": [{"type": "users", "id": "u7", "attributes": {"name": "Uma"}}],
               "jsonapi": {"version": "1.1"}})
    } else {
        let child = path.strip_prefix("/api/")?;
        let rows: Vec<Value> = (0..3)
            .map(|n| {
                json!({"type": child, "id": format!("{child}-{n}"),
                            "attributes": {"title": format!("Row {n}"), "amount": n},
                            "relationships": {"item": {"data": {"type": "items", "id": "r1"}}}})
            })
            .collect();
        json!({"data": rows, "jsonapi": {"version": "1.1"},
               "meta": {"page": {"number": 1, "size": 5, "total": 3, "totalPages": 1}}})
    };
    Some(
        json!({"kind": "answer", "id": effect["id"], "result": {"status": 200,
                "headers": {"Content-Type": "application/vnd.api+json", "ETag": "W/\"1\""}, "body": body}}),
    )
}

/// The wide record page's view: `kn.record-detail` with a header, `WIDE_SECTIONS` sections in its
/// tabs holding `WIDE_FIELDS` `kn.record-field`s, and `WIDE_LISTS` `kn.related-list`s.
fn wide_view(detail: &Value) -> Value {
    let component = |id: String, kind: &str, props: Value, children: Vec<Value>| {
        let slots = if children.is_empty() {
            json!({})
        } else {
            json!({"children": children})
        };
        json!({"kind": "component", "id": id, "type": kind, "componentVersion": "1.0.0",
               "props": props, "slots": slots, "events": {}})
    };
    let per = WIDE_FIELDS.div_ceil(WIDE_SECTIONS);
    let sections: Vec<Value> = (0..WIDE_SECTIONS)
        .map(|s| {
            let fields = (s * per..WIDE_FIELDS.min((s + 1) * per))
                .map(|n| {
                    component(
                        format!("f{n}"),
                        "kn.record-field",
                        json!({"field": format!("f{n}")}),
                        vec![],
                    )
                })
                .collect();
            component(
                format!("s{s}"),
                "kn.record-section",
                json!({"title": format!("Section {s}")}),
                fields,
            )
        })
        .collect();
    let lists: Vec<Value> = (0..WIDE_LISTS)
        .map(|l| {
            component(format!("l{l}"), "kn.related-list",
                      json!({"collection": format!("children{l}"), "field": "item", "columns": ["title", "amount"]}),
                      vec![])
        })
        .collect();
    let mut node = detail.clone();
    node["slots"] = json!({
        "header": [component("head".to_owned(), "kn.record-header", json!({"titleFields": ["f0"]}), vec![])],
        "body": [component("related".to_owned(), "kn.record-section", json!({"title": "Related"}), lists)],
        "tabs": sections,
    });
    node
}

/// Each answer while a wide record page loads (staging's 2026-12-02 record page: 109
/// `kn.record-field`s and 15 related lists cost ~110 ms of WASM per answer): the slowest single
/// `handle` of an `http` answer once the record is in, so no answer holds the main thread for a
/// frame.
fn wide_record_answer() -> Duration {
    let fixture = fixture("models/kn.record-detail.slots.json");
    let mut inputs = inputs(&fixture);
    let view = definition(&mut inputs);
    let detail = view["nodes"][0].clone();
    view["nodes"] = json!([wide_view(&detail)]);
    let mut best = Duration::MAX;
    for _ in 0..RUNS {
        let mut core = UiCore::new(
            &fixture["catalog"],
            fixture["manifest"].clone(),
            fixture["context"].clone(),
        );
        core.handle(&inputs[0], None);
        core.handle(&inputs[1], None);
        let mut queue: std::collections::VecDeque<Value> =
            std::collections::VecDeque::from([inputs[2].clone()]);
        let mut slowest = Duration::ZERO;
        let mut record_in = false;
        let mut answers = 0;
        while let Some(input) = queue.pop_front() {
            let start = Instant::now();
            let output = std::hint::black_box(core.handle(&input, None));
            let took = start.elapsed();
            if record_in {
                slowest = slowest.max(took);
                answers += 1;
            }
            let effects: Vec<Value> = output
                .effects
                .iter()
                .filter(|e| e["kind"] == "http")
                .cloned()
                .collect();
            for effect in &effects {
                if effect["path"] == "/api/items/r1" {
                    record_in = true;
                }
            }
            queue.extend(effects.iter().filter_map(wide_server));
        }
        let tree = core.tree("s1").map(Value::to_string).unwrap_or_default();
        assert!(answers >= WIDE_LISTS, "{answers} answers after the record");
        assert!(
            tree.contains("Value 108") && tree.contains("children14-2"),
            "the page drew {tree:.300}"
        );
        best = best.min(slowest);
    }
    best
}

type Case = (&'static str, fn() -> Duration, u64);

fn main() {
    let cases: [Case; 8] = [
        ("open: 200 nodes to the first tree (R57)", open, 10),
        (
            "form_change: a change on a 60-field form (R58)",
            form_change,
            8,
        ),
        (
            "list_load_more: 50 rows onto 1,000 (R58)",
            list_load_more,
            8,
        ),
        ("refilter: a 1,000-row source answer (R58)", refilter, 8),
        (
            "tree_expand: an expand among 2,000 rows (R58)",
            tree_expand,
            8,
        ),
        (
            "map_points: 2,000 points clustered and laid out (p2/45 R45)",
            map_points,
            16,
        ),
        (
            "wide_record_answer: one answer on a 109-field record page with 15 related lists",
            wide_record_answer,
            8,
        ),
        (
            "list_50_rows_with_rules: a 50-row list, 8 columns, 3 with two display rules (p8/14 R31)",
            list_50_rows_with_rules,
            8,
        ),
    ];
    let mut report = String::new();
    let mut over = Vec::new();
    // `cargo bench -p kn-ui-core -- <text>` runs the cases whose name contains the text.
    let only: Vec<String> = std::env::args()
        .skip(1)
        .filter(|arg| !arg.starts_with('-'))
        .collect();
    for (name, case, limit) in cases {
        if !only.is_empty() && !only.iter().any(|text| name.contains(text.as_str())) {
            continue;
        }
        let took = case();
        let ms = took.as_secs_f64() * 1000.0;
        println!("{name}: {ms:.3} ms (limit {limit} ms)");
        report.push_str(&format!("| {name} | {ms:.3} | {limit} |\n"));
        if took > Duration::from_millis(limit) {
            over.push(name);
        }
    }
    if let Ok(path) = std::env::var("KN_BENCH_REPORT") {
        use std::io::Write;
        let mut file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
            .expect("the report");
        file.write_all(report.as_bytes()).expect("written");
    }
    assert!(over.is_empty(), "over the threshold: {over:?}");
}
