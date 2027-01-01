//! Reports on another page (kn-dev spec p11/07 R1, R3 to R5).

use serde_json::{Value, json};

use crate::UiCore;
use crate::models::entry_harness::{Page, Server, http};
use crate::models::report_harness::{
    ALL, catalog, context, dataset, fire, manifest, open_as, ran, resource, result, server,
};
use crate::models::report_page::tests::record;

const PAGE: &str = crate::models::report_page::KEY;

fn embed(parameters: Value) -> Value {
    json!({"id": "rpt1", "parameters": parameters, "maxAgeSeconds": 900})
}

fn input(embed: &Value) -> Value {
    json!({"kind": "open", "sizeClass": "regular", "target": {"reportPage": {"embed": embed}}})
}

fn open(embed: &Value) -> Page {
    open_as(server(ALL), input(embed))
}

fn runs(effects: &[Value]) -> Vec<Value> {
    http(effects, "POST").into_iter().cloned().collect()
}

fn attributes(run: &Value) -> &Value {
    &run["body"]["data"]["attributes"]
}

/// A server that leaves every run open.
fn waiting() -> Server {
    let mut server = server(ALL);
    server.remove("POST /api/report-runs");
    server
}

fn more(page: &mut Page) -> Vec<Value> {
    page.send(input(&embed(json!({}))))
}

/// A page whose view holds `blocks`, at the address `params`.
fn view(blocks: &[Value], params: Value, server: Server) -> Page {
    let nodes: Vec<Value> = blocks
        .iter()
        .enumerate()
        .map(|(index, props)| {
            let block = json!({"id": format!("report-{index}"), "kind": "component",
                "type": super::KEY, "componentVersion": "1.0.0", "props": props, "slots": {},
                "events": {}});
            json!({"id": format!("section-{index}"), "kind": "component", "type": "kn.section",
                "componentVersion": "1.0.0", "props": {"title": "S"},
                "slots": {"children": [block]}, "events": {}})
        })
        .collect();
    let mut page = Page {
        core: UiCore::new(&catalog(), manifest(), context()),
        server,
        effects: Vec::new(),
        inputs: Vec::new(),
    };
    page.send(json!({"kind": "open", "sizeClass": "regular", "target": {
        "definition": {"schemaVersion": 1, "nodes": nodes, "sources": {}, "state": {}, "actions": {}},
        "name": "page", "area": "app", "params": params}}));
    page
}

fn names(rows: &[(&str, &str)]) -> Server {
    let rows: Vec<Value> = rows
        .iter()
        .map(|(id, name)| {
            json!({"type": "reports", "id": id,
                "attributes": {"name": name, "displayName": format!("Title of {name}")}})
        })
        .collect();
    Server::from([("GET /api/reports".to_owned(), (200, json!({"data": rows})))])
}

fn block(page: &Page, index: usize) -> Value {
    let root = page.core.tree("s1").expect("the session")["root"].clone();
    let sections = root["slots"]["children"]
        .as_array()
        .expect("children")
        .clone();
    sections
        .iter()
        .find(|node| node["id"] == format!("section-{index}"))
        .map_or(Value::Null, |node| {
            node["slots"]["children"][0]["model"].clone()
        })
}

#[test]
fn one_read_for_all_names() {
    let page = view(
        &[
            json!({"report": "sales", "parameters": {"account": {"$route": "id"}, "stage": "won"}}),
            json!({"report": "costs", "blocks": ["tile"], "compact": true}),
            json!({"report": "gone"}),
        ],
        json!({"id": "r 1"}),
        names(&[("rpt1", "sales"), ("rpt2", "costs")]),
    );
    let reads = http(&page.effects, "GET");
    assert_eq!(reads.len(), 1, "{reads:?}");
    let asked: Vec<(&str, &str)> = reads[0]["query"]
        .as_array()
        .expect("query")
        .iter()
        .map(|pair| {
            (
                pair[0].as_str().unwrap_or(""),
                pair[1].as_str().unwrap_or(""),
            )
        })
        .collect();
    assert!(asked.contains(&("filter[name][in]", "costs,gone,sales")));
    assert!(asked.contains(&("filter[ownerId][isnull]", "true")));
    assert_eq!(
        block(&page, 0)["target"],
        json!({"reportPage": {"embed": {"id": "rpt1", "maxAgeSeconds": 900,
            "parameters": {"account": "r 1", "stage": "won"}}}})
    );
    assert_eq!(block(&page, 0)["title"], "Title of sales");
    assert_eq!(
        block(&page, 1)["target"]["reportPage"]["embed"],
        json!({"id": "rpt2", "maxAgeSeconds": 900, "parameters": {}, "blocks": ["tile"],
            "compact": true})
    );
    // One the reader may not open draws nothing, and its section goes too.
    assert_eq!(block(&page, 2), Value::Null);
}

#[test]
fn missing_route_value_is_hidden() {
    let blocks = [json!({"report": "sales", "parameters": {"account": {"$route": "id"}}})];
    let page = view(&blocks, json!({}), names(&[("rpt1", "sales")]));
    assert_eq!(block(&page, 0), Value::Null);

    // So is a list the reader may not read, where a failed read offers another.
    let refused = Server::from([("GET /api/reports".to_owned(), (403, json!({})))]);
    assert_eq!(
        block(&view(&blocks, json!({"id": "a"}), refused), 0),
        Value::Null
    );
    let broken = Server::from([("GET /api/reports".to_owned(), (500, json!({})))]);
    let mut page = view(&blocks, json!({"id": "a"}), broken);
    assert_eq!(block(&page, 0)["status"], "error");
    page.server = names(&[("rpt1", "sales")]);
    page.event(super::KEY, "$retry", json!({}));
    assert_eq!(block(&page, 0)["status"], "ready");
}

#[test]
fn embedded_sends_one_run() {
    let page = open(&embed(json!({"stage": "won"})));
    let sent: Vec<&Value> = page
        .effects
        .iter()
        .filter(|effect| effect["kind"] == "http")
        .collect();
    assert_eq!(sent.len(), 2, "the report and its run: {sent:?}");
    assert_eq!(sent[0]["path"], "/api/reports/rpt1");
    let run = attributes(sent[1]);
    assert_eq!(run["maxAgeSeconds"], 900);
    assert_eq!(run["parameters"], json!({"stage": "won"}));
    assert!(run.get("summary").is_none());
    assert!(!page.effects.iter().any(|one| one["kind"] == "routeQuery"));

    let model = page.model(PAGE);
    assert_eq!(model["actions"], json!([]));
    assert_eq!(model["parameters"]["items"], json!([]));
    assert_eq!(model["ask"], Value::Null);
    assert!(model.get("download").is_none());
    let line = &model["embed"];
    assert_eq!(line["status"], "ready");
    assert_eq!(
        line["open"]["link"],
        json!({"route": "core.app.report", "params": {"id": "rpt1"}, "query": {"p.stage": "won"}})
    );
    // What is hidden is said once, not under each block.
    assert_eq!(line["lines"][0], "1 column is hidden from you");
    assert!(page.node("kn.pivot").get("report").is_none());
    assert!(page.node("kn.choice-input").is_null());
}

#[test]
fn a_kept_result_says_when_it_was_built() {
    let mut server = server(ALL);
    let (_, mut body) = ran(vec![dataset()]);
    body["included"][0]["attributes"]["ranAt"] = json!("2026-03-31T11:42:00Z");
    server.insert("POST /api/report-runs".to_owned(), (200, body));
    let mut page = open_as(server, input(&embed(json!({}))));
    assert_eq!(
        page.model(PAGE)["embed"]["updated"],
        "Updated ⟦datetime:2026-03-31T11:42:00Z|style=time|timeZone=Europe/Berlin⟧"
    );

    // Refresh takes no kept result, nor does the report's own page.
    let effects = page.event(PAGE, "action", json!({"key": "refresh"}));
    assert!(
        attributes(&runs(&effects)[0])
            .get("maxAgeSeconds")
            .is_none()
    );
    let own = open_as(
        super::tests::server(ALL),
        json!({"kind": "open", "target": {"reportPage": {"id": "rpt1"}}}),
    );
    assert!(
        attributes(&runs(&own.effects)[0])
            .get("maxAgeSeconds")
            .is_none()
    );
}

#[test]
fn a_value_it_does_not_take_is_a_failed_run() {
    for given in [
        json!({"gone": "a"}),
        json!({"stage": "no such stage"}),
        json!({"above": {"preset": "this-month"}}),
    ] {
        let mut with = embed(given.clone());
        with["inputs"] = json!(true);
        let mut page = open(&with);
        // Nor does another choice run it.
        page.event("kn.choice-input", "change", json!({"value": "open"}));
        page.event(PAGE, "notice", json!({"key": "run"}));
        assert!(runs(&page.effects).is_empty(), "{given} ran");
        let model = page.model(PAGE);
        assert_eq!(model["embed"]["status"], "failed", "{given}");
        assert_eq!(model["notices"][0]["key"], "run");
        assert_eq!(model["busy"], false);
    }
}

#[test]
fn a_card_shows_the_first_figures() {
    let mut card = embed(json!({}));
    card["compact"] = json!(true);
    let page = open(&card);
    assert!(!page.node("kn.stat").is_null());
    assert!(!page.node("kn.chart").is_null());
    assert!(page.node("kn.pivot").is_null());

    // With neither, the first rows of its table.
    let mut only = resource(ALL);
    let layout = &mut only["data"]["attributes"]["page"]["layout"];
    layout["nodes"] = json!([layout["nodes"][2].clone()]);
    let mut server = server(ALL);
    server.insert("GET /api/reports/rpt1".to_owned(), (200, only));
    let page = open_as(server, input(&card));
    let rows = page.model("kn.pivot")["rows"]
        .as_array()
        .expect("rows")
        .len();
    assert_eq!(rows, 5);

    let mut named = embed(json!({}));
    named["blocks"] = json!(["trend"]);
    let page = open(&named);
    assert!(page.node("kn.stat").is_null());
    assert!(!page.node("kn.chart").is_null());
}

#[test]
fn inputs_change_the_run() {
    let mut with = embed(json!({"stage": "won"}));
    with["inputs"] = json!(true);
    let mut page = open(&with);
    assert_eq!(
        page.model(PAGE)["parameters"]["items"]
            .as_array()
            .expect("items")
            .len(),
        3
    );
    page.event("kn.choice-input", "change", json!({"value": "open"}));
    let effects = fire(&mut page, 300);
    assert_eq!(
        attributes(&runs(&effects)[0])["parameters"],
        json!({"stage": "open"})
    );
    assert!(!page.effects.iter().any(|one| one["kind"] == "routeQuery"));
}

#[test]
fn two_at_a_time() {
    let mut page = open_as(waiting(), input(&embed(json!({}))));
    for _ in 0..3 {
        more(&mut page);
    }
    let sent = runs(&page.effects);
    assert_eq!(sent.len(), 2);

    // An answer gives its place to the one that waited longest.
    let (status, body) = ran(vec![dataset()]);
    let next = page.answer(&sent[0]["id"], status, body);
    assert_eq!(runs(&next).len(), 1);

    // So does a page that is closed, and a closed one that waited takes none.
    assert!(runs(&page.send(json!({"kind": "close", "session": "s3"}))).len() == 1);
    more(&mut page);
    page.send(json!({"kind": "close", "session": "s5"}));
    let after = page.send(json!({"kind": "close", "session": "s2"}));
    assert!(runs(&after).is_empty());

    // The report's own page does not queue.
    let own = page.send(json!({"kind": "open", "target": {"reportPage": {"id": "rpt1"}}}));
    assert_eq!(runs(&own).len(), 1);
}

#[test]
fn busy_waits() {
    let busy = (
        429,
        json!({"errors": [{"status": "429", "code": "REPORT_BUSY", "title": "Busy"}]}),
    );
    let mut server = server(ALL);
    server.insert("POST /api/report-runs".to_owned(), busy);
    let mut page = open_as(server, input(&embed(json!({}))));
    for wait in [2_000, 4_000, 8_000, 16_000, 16_000] {
        assert_eq!(page.model(PAGE)["busy"], true);
        assert_eq!(page.model(PAGE)["embed"]["status"], "loading");
        fire(&mut page, wait);
    }
    let model = page.model(PAGE);
    assert_eq!(model["busy"], false);
    assert_eq!(model["embed"]["status"], "failed");
    assert_eq!(model["notices"][0]["action"], "Try again");

    page.server
        .insert("POST /api/report-runs".to_owned(), ran(vec![dataset()]));
    page.event(PAGE, "notice", json!({"key": "run"}));
    let model = page.model(PAGE);
    assert_eq!(model["embed"]["status"], "ready");
    assert_eq!(model["notices"], json!([]));
    assert!(result(vec![])["ranAt"].is_string());
}

/// Writes the fixtures' inputs; see `report_page_tests.rs`.
#[test]
fn block_report_fixtures() {
    if std::env::var("KN_WRITE_REPORT_FIXTURES").as_deref() != Ok("1") {
        return;
    }
    let blocks = view(
        &[
            json!({"report": "sales", "parameters": {"stage": "won"}}),
            json!({"report": "costs", "parameters": {"account": {"$route": "account"}}}),
            json!({"report": "gone"}),
        ],
        json!({"id": "r1"}),
        names(&[("rpt1", "sales"), ("rpt2", "costs")]),
    );
    record(
        "kn.report",
        "Reports on a page (kn-dev spec p11/07 R1, R3): one read finds them all. The first is drawn, the second's route value is missing and the third is not open to the reader: their sections go too.",
        &blocks,
    );
    let mut embedded = open(&{
        let mut embed = embed(json!({"stage": "won"}));
        embed["inputs"] = json!(true);
        embed
    });
    embedded.server.insert(
        "POST /api/report-runs".to_owned(),
        (
            500,
            json!({"errors": [{"status": "500", "code": "INTERNAL"}]}),
        ),
    );
    embedded.event(PAGE, "action", json!({"key": "refresh"}));
    record(
        "kn.report-page.embed",
        "A report on another page (kn-dev spec p11/07 R1, R4, R8, R9): the report and one run, no address; then a run that failed.",
        &embedded,
    );
    let mut card = embed(json!({}));
    card["compact"] = json!(true);
    record(
        "kn.report-page.card",
        "A report on Home (kn-dev spec p11/07 R5, R9): the first figures and the first chart of its page, and when they were built.",
        &open(&card),
    );
}
