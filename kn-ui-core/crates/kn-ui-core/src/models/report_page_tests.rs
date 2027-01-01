use serde_json::{Value, json};

use super::KEY;
use crate::models::entry_harness::{Page, http};
use crate::models::report_harness::{
    ALL, dataset, fire, manifest, open, open_as, open_paper, parameters, ran, resource, result,
    server, server as server_of, two_values, with_home,
};

fn page() -> Page {
    open(server(ALL), json!({}), "regular")
}

pub(super) fn runs(effects: &[Value]) -> Vec<Value> {
    http(effects, "POST")
        .into_iter()
        .filter(|effect| effect["path"] == "/api/report-runs")
        .cloned()
        .collect()
}

pub(super) fn attributes(effect: &Value) -> &Value {
    &effect["body"]["data"]["attributes"]
}

fn notice(page: &Page, key: &str) -> Value {
    page.model(KEY)["notices"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|notice| notice["key"] == key)
        .cloned()
        .unwrap_or(Value::Null)
}

fn addresses(effects: &[Value]) -> Vec<Value> {
    effects
        .iter()
        .filter(|effect| effect["kind"] == "routeQuery")
        .cloned()
        .collect()
}

/// Chooses a stage in its own input.
pub(super) fn choose(page: &mut Page, value: &str) -> Vec<Value> {
    page.event("kn.choice-input", "change", json!({"value": value}))
}

#[test]
fn one_run_fills_every_block() {
    let page = page();
    let sent = runs(&page.effects);
    assert_eq!(sent.len(), 1);
    assert_eq!(attributes(&sent[0])["mode"], "live");
    assert_eq!(attributes(&sent[0])["timeZone"], "Europe/Berlin");
    // What is not changed is the report's own.
    assert!(attributes(&sent[0]).get("parameters").is_none());
    assert_eq!(page.model("kn.pivot")["data"], "ready");
    assert!(page.model("kn.stat").to_string().contains("76"));
    assert_eq!(page.node("kn.chart")["status"], "ready");
    let model = page.model(KEY);
    assert_eq!(model["title"], "Sales by region");
    assert_eq!(model["busy"], false);
    assert_eq!(
        model["built"],
        "Built just now from the records you can open."
    );
    assert_eq!(
        page.node("kn.pivot")["report"]["lines"],
        json!([
            "1 column is hidden from you",
            "The comparison covers a period of another length."
        ])
    );
    // Opening a page is no step of the history.
    assert!(addresses(&page.effects).is_empty());
}

#[test]
fn a_change_runs_once_after_a_pause_and_the_last_answer_wins() {
    let mut page = page();
    page.server.remove("POST /api/report-runs");
    assert!(runs(&choose(&mut page, "open")).is_empty());
    assert_eq!(page.model(KEY)["busy"], true);
    assert!(runs(&choose(&mut page, "won")).is_empty());
    let effects = fire(&mut page, 300);
    let first = runs(&effects);
    assert_eq!(first.len(), 1);
    assert_eq!(attributes(&first[0])["parameters"], json!({"stage": "won"}));
    let address = &addresses(&effects)[0];
    assert_eq!(address["query"], json!({"p.stage": "won"}));
    assert_eq!(address["history"], "parameters");

    choose(&mut page, "open");
    let second = runs(&fire(&mut page, 300));
    let mut late = dataset();
    late["cells"][5][2][0]["value"] = json!(1);
    let (status, body) = ran(vec![late]);
    page.answer(&first[0]["id"], status, body);
    assert!(
        page.model("kn.stat").to_string().contains("76"),
        "an old answer is dropped"
    );
    let mut new = dataset();
    new["cells"][5][2][0]["value"] = json!(99);
    let (status, body) = ran(vec![new]);
    page.answer(&second[0]["id"], status, body);
    assert!(page.model("kn.stat").to_string().contains("99"));
    assert_eq!(page.model(KEY)["busy"], false);
}

#[test]
fn a_change_taken_back_runs_nothing() {
    let mut page = page();
    choose(&mut page, "open");
    let effects = page.event(KEY, "clear", json!({"key": "stage"}));
    assert!(runs(&effects).is_empty());
    assert_eq!(page.model(KEY)["busy"], false);
}

#[test]
fn the_address_names_the_values_and_a_bad_one_is_said() {
    let page = open(
        server(ALL),
        json!({"p.stage": "won", "p.period": "last-month", "p.above": "many", "p.gone": "1", "q": "x"}),
        "regular",
    );
    let sent = runs(&page.effects);
    assert_eq!(sent.len(), 1);
    assert_eq!(
        attributes(&sent[0])["parameters"],
        json!({"period": {"preset": "last-month"}, "stage": "won"})
    );
    let said = notice(&page, "address");
    assert_eq!(said["tone"], "warning");
    assert!(!said["text"].as_str().expect("words").contains("many"));
}

#[test]
fn back_and_forward_take_their_values() {
    let mut page = page();
    let effects =
        page.send(json!({"kind": "routeQuery", "session": "s1", "query": {"p.stage": "won"}}));
    assert!(runs(&effects).is_empty());
    let sent = runs(&fire(&mut page, 300));
    assert_eq!(attributes(&sent[0])["parameters"], json!({"stage": "won"}));
}

#[test]
fn a_missing_required_value_waits_for_the_reader() {
    let mut own = resource(ALL);
    own["data"]["attributes"]["page"]["parameters"] = parameters();
    own["data"]["attributes"]["page"]["parameters"][1]["required"] = json!(true);
    let mut server = server(ALL);
    server.insert("GET /api/reports/rpt1".to_owned(), (200, own));
    let mut page = open(server, json!({}), "regular");
    assert!(runs(&page.effects).is_empty());
    assert_eq!(notice(&page, "value")["text"], "Choose a value for Stage.");
    choose(&mut page, "won");
    assert_eq!(notice(&page, "value"), Value::Null);
    assert_eq!(runs(&fire(&mut page, 300)).len(), 1);
}

#[test]
fn a_stopped_dataset_says_why_without_naming_a_field() {
    for (stopped, text, action) in [
        (
            json!({"status": "noAccess"}),
            "You don't have access to this data",
            Value::Null,
        ),
        (
            json!({"status": "refused", "reason": "secret_margin"}),
            "This part needs a field you can't see, so it isn't shown",
            Value::Null,
        ),
        (
            json!({"status": "tooLarge", "meta": {"limit": 5000}}),
            "Too many groups. Choose a shorter period or a larger step.",
            Value::Null,
        ),
        (
            json!({"status": "timedOut"}),
            "This took too long.",
            json!("Run in the background"),
        ),
    ] {
        let mut one = json!({"key": "sales", "kind": "groups"});
        one.as_object_mut()
            .expect("an object")
            .extend(stopped.as_object().expect("an object").clone());
        let mut server = server(ALL);
        server.insert("POST /api/report-runs".to_owned(), ran(vec![one]));
        let page = open(server, json!({}), "regular");
        for block in ["kn.stat", "kn.chart", "kn.pivot"] {
            let node = page.node(block);
            assert_eq!(node["status"], "error", "{block}: {node}");
            assert_eq!(
                node["report"]["stopped"],
                json!({"text": text, "action": action})
            );
            assert!(!node.to_string().contains("secret_margin"));
        }
    }
}

#[test]
fn a_failed_run_offers_another() {
    let mut server = server(ALL);
    server.insert(
        "POST /api/report-runs".to_owned(),
        (500, json!({"errors": []})),
    );
    let mut page = open(server, json!({}), "regular");
    let said = notice(&page, "run");
    assert_eq!(
        (said["tone"].as_str(), said["action"].as_str()),
        (Some("danger"), Some("Try again"))
    );
    page.server
        .insert("POST /api/report-runs".to_owned(), ran(vec![dataset()]));
    page.event(KEY, "notice", json!({"key": "run"}));
    assert_eq!(notice(&page, "run"), Value::Null);
    assert_eq!(page.model("kn.pivot")["data"], "ready");
}

#[test]
fn a_busy_server_is_asked_again_before_the_reader_is_told() {
    let mut server = server(ALL);
    let busy = (429, json!({"errors": [{"code": "REPORT_BUSY"}]}));
    server.insert("POST /api/report-runs".to_owned(), busy);
    let mut page = open(server, json!({}), "regular");
    for wait in [2_000, 4_000, 8_000] {
        assert_eq!(notice(&page, "run"), Value::Null);
        assert_eq!(page.model(KEY)["busy"], true);
        assert_eq!(runs(&fire(&mut page, wait)).len(), 1);
    }
    assert!(
        notice(&page, "run")["text"]
            .to_string()
            .contains("still running")
    );
}

fn background(status: &str, kept: bool) -> Value {
    json!({"data": {"type": "report-runs", "id": "run9", "attributes": {"mode": "background",
        "status": status, "resultUntil": if kept { json!("2026-04-01T12:00:00Z") } else { Value::Null }}}})
}

#[test]
fn a_run_in_the_background_opens_from_its_notice() {
    let mut late = json!({"key": "sales", "kind": "groups", "status": "timedOut"});
    late["meta"] = json!({});
    let mut server = server(ALL);
    server.insert("POST /api/report-runs".to_owned(), ran(vec![late]));
    let mut page = open(server, json!({"p.stage": "won"}), "regular");
    page.server.insert(
        "POST /api/report-runs".to_owned(),
        (202, background("queued", false)),
    );
    page.server.insert(
        "GET /api/report-runs/run9".to_owned(),
        (200, background("completed", true)),
    );
    let effects = page.event("kn.stat", "$background", json!({}));
    let sent = runs(&effects);
    assert_eq!(attributes(&sent[0])["mode"], "background");
    assert_eq!(attributes(&sent[0])["parameters"], json!({"stage": "won"}));
    assert_eq!(notice(&page, "background")["action"], "Stop");
    fire(&mut page, 3000);
    assert_eq!(notice(&page, "background")["action"], "Open");
    let mut built = result(vec![dataset()]);
    built["parameters"]["stage"] = json!("won");
    page.server.insert(
        "GET /api/report-runs/run9/result".to_owned(),
        (
            200,
            json!({"data": {"type": "report-results", "id": "run9", "attributes": built}}),
        ),
    );
    let effects = page.event(KEY, "notice", json!({"key": "background"}));
    assert!(runs(&effects).is_empty(), "the result is the answer");
    assert_eq!(notice(&page, "background"), Value::Null);
    assert_eq!(page.model("kn.pivot")["data"], "ready");
}

#[test]
fn a_kept_result_is_offered_when_the_reader_comes_back() {
    for (run, action) in [
        (background("running", false), json!("Stop")),
        (background("completed", true), json!("Open")),
        (background("completed", false), Value::Null),
        (background("failed", false), Value::Null),
    ] {
        let mut server = server(ALL);
        server.insert(
            "GET /api/report-runs".to_owned(),
            (200, json!({"data": [run["data"]]})),
        );
        let page = open(server, json!({}), "regular");
        assert_eq!(notice(&page, "background")["action"], action);
    }
}

#[test]
fn the_actions_are_the_ones_the_caller_may_do() {
    let keys = |actions: &[&str]| {
        open(with_home(actions, true), json!({}), "regular").model(KEY)["actions"]
            .as_array()
            .expect("actions")
            .iter()
            .map(|action| action["key"].as_str().unwrap_or_default().to_owned())
            .collect::<Vec<_>>()
    };
    assert_eq!(keys(&[]), ["refresh", "addToHome"]);
    assert_eq!(
        keys(ALL),
        [
            "refresh",
            "share",
            "copy",
            "addToHome",
            "rename",
            "move",
            "publish",
            "delete"
        ]
    );
}

/// Kn-dev spec p11/07 R10: a Home that draws no reports gets none, and a press says nothing.
#[test]
fn add_to_home_only_where_home_shows_it() {
    let mut page = open(with_home(ALL, false), json!({}), "regular");
    let actions = page.model(KEY)["actions"].to_string();
    assert!(
        actions.contains("rename") && !actions.contains("addToHome"),
        "{actions}"
    );
    assert!(
        page.event(KEY, "action", json!({"key": "addToHome"}))
            .is_empty()
    );
}

/// Kn-dev spec p11/07 R17b: one that a flow sends has no days of its own.
#[test]
fn a_report_a_flow_sends_says_so() {
    let mut server = server(ALL);
    let options = json!({"data": {"type": "report-options", "id": "mine", "attributes": {
        "ask": false, "summaries": false, "delivery": {"schedules": true}}}});
    server.insert("GET /api/report-options".to_owned(), (200, options));
    let sent = json!({"data": [{"type": "report-subscriptions", "id": "rfs1", "attributes": {"cron": null,
        "flow": "weekly-rounds", "conditional": false, "mine": false, "stopped": false}}]});
    server.insert("GET /api/report-subscriptions".to_owned(), (200, sent));
    let page = crate::models::report_harness::open_scheduling(server, json!({}));
    let audience = page.model(KEY)["audience"].clone();
    let audience = audience.as_str().unwrap_or_default();
    assert!(audience.ends_with("Sent to you by a flow"), "{audience}");
}

/// Kn-dev spec p11/06 R19, R27, R30: the way to a schedule, who sends the page, and the stop.
#[test]
fn a_report_says_when_it_is_sent_and_can_be_stopped() {
    let options = |delivers: bool| {
        (
            200,
            json!({"data": {"type": "report-options", "id": "mine", "attributes": {
                "ask": false, "summaries": false, "delivery": {"schedules": delivers}}}}),
        )
    };
    let sent = |id: &str, cron: &str, mine: bool| {
        json!({"type": "report-subscriptions", "id": id, "attributes": {"cron": cron,
            "conditional": false, "mine": mine, "stopped": false}})
    };
    let mut server = server(ALL);
    server.insert("GET /api/report-options".to_owned(), options(true));
    server.insert(
        "GET /api/report-subscriptions".to_owned(),
        (
            200,
            json!({"data": [sent("rsc1", "0 8 * * 1", false), sent("rsc2", "0 9 * * MON", true)]}),
        ),
    );
    server.insert(
        "PATCH /api/report-subscriptions/rsc1".to_owned(),
        (200, json!({"data": sent("rsc1", "0 8 * * 1", false)})),
    );
    let mut page =
        crate::models::report_harness::open_scheduling(server, json!({"p.stage": "won"}));
    let action = |page: &Page, key: &str| {
        let actions = page.model(KEY)["actions"].clone();
        let actions = actions.as_array().cloned().unwrap_or_default();
        actions.into_iter().find(|action| action["key"] == key)
    };
    let schedule = action(&page, "schedule").expect("the way to a schedule");
    assert_eq!(schedule["place"], "bar");
    assert_eq!(
        schedule["link"],
        json!({"route": "core.app.report-schedule", "params": {"id": "rpt1"}, "query": {"p.stage": "won"}})
    );
    let audience = |page: &Page| {
        page.model(KEY)["audience"]
            .as_str()
            .unwrap_or_default()
            .to_owned()
    };
    assert!(
        audience(&page).ends_with("Sent to you on Mondays"),
        "{}",
        audience(&page)
    );
    assert!(action(&page, "stopGetting").is_some());
    let effects = page.event(KEY, "action", json!({"key": "stopGetting"}));
    let stops = http(&effects, "PATCH");
    assert_eq!(stops.len(), 1);
    assert_eq!(
        stops[0]["body"]["data"],
        json!({"type": "report-subscriptions", "id": "rsc1", "attributes": {"stopped": true}})
    );
    // Their own schedule still sends it, and is paused on its own page.
    assert!(action(&page, "stopGetting").is_none());
    assert!(audience(&page).ends_with("Sent to you on Mondays"));
    assert_eq!(notice(&page, "action")["tone"], "success");

    let mut server = server_of(ALL);
    server.insert("GET /api/report-options".to_owned(), options(false));
    let page = crate::models::report_harness::open_scheduling(server, json!({}));
    assert!(action(&page, "schedule").is_none());
}

#[test]
fn rename_keeps_the_figures_and_delete_goes_to_the_library() {
    let mut page = page();
    page.event(KEY, "action", json!({"key": "rename"}));
    assert_eq!(
        page.model(KEY)["dialog"]["input"]["value"],
        "Sales by region"
    );
    page.event(KEY, "input", json!({"value": "  "}));
    page.event(KEY, "submit", json!({}));
    assert_eq!(
        page.model(KEY)["dialog"]["error"],
        "Give the report a name."
    );
    page.event(KEY, "input", json!({"value": "Pipeline"}));
    let mut own = resource(ALL);
    own["data"]["attributes"]["displayName"] = json!("Pipeline");
    page.server
        .insert("PATCH /api/reports/rpt1".to_owned(), (200, own.clone()));
    page.server
        .insert("GET /api/reports/rpt1".to_owned(), (200, own));
    let effects = page.event(KEY, "submit", json!({}));
    assert_eq!(
        attributes(http(&effects, "PATCH")[0]),
        &json!({"displayName": "Pipeline"})
    );
    assert!(runs(&effects).is_empty());
    assert_eq!(page.model(KEY)["title"], "Pipeline");
    assert_eq!(page.model(KEY)["dialog"], Value::Null);

    page.server
        .insert("DELETE /api/reports/rpt1".to_owned(), (204, Value::Null));
    page.event(KEY, "action", json!({"key": "delete"}));
    assert_eq!(page.model(KEY)["dialog"]["submit"]["danger"], true);
    let effects = page.event(KEY, "submit", json!({}));
    let go = effects
        .iter()
        .find(|effect| effect["kind"] == "navigate")
        .expect("a navigation");
    assert_eq!(go["route"], "core.app.reports");
}

fn transferred(body: Value) -> Value {
    json!({"data": {"type": "report-transfers", "id": "t1", "attributes": body}})
}

#[test]
fn publish_says_what_it_does_first() {
    let mut page = page();
    page.server.insert(
        "POST /api/report-transfers".to_owned(),
        (
            200,
            transferred(
                json!({"to": "workspace", "dryRun": true, "removedShares": 2,
                "warnings": [{"code": "NAMES_RECORD", "detail": "x", "label": "Acme deal"}]}),
            ),
        ),
    );
    page.event(KEY, "action", json!({"key": "publish"}));
    let dialog = page.model(KEY)["dialog"].clone();
    assert_eq!(dialog["status"], "ready");
    let warnings = dialog["warnings"].to_string();
    assert!(
        warnings.contains('2') && warnings.contains("Acme deal"),
        "{warnings}"
    );
    let effects = page.event(KEY, "submit", json!({}));
    let sent = http(&effects, "POST");
    assert_eq!(
        attributes(sent[0]),
        &json!({"to": "workspace", "dryRun": false})
    );
    assert_eq!(page.model(KEY)["dialog"], Value::Null);
}

#[test]
fn a_taken_name_takes_the_free_one_first() {
    let mut page = page();
    page.server.insert(
        "POST /api/report-transfers".to_owned(),
        (
            409,
            json!({"errors": [{"code": "REPORT_NAME_TAKEN", "meta": {"suggestion": "sales_2"}}]}),
        ),
    );
    page.server
        .insert("PATCH /api/reports/rpt1".to_owned(), (200, resource(ALL)));
    page.event(KEY, "action", json!({"key": "publish"}));
    assert!(
        page.model(KEY)["dialog"]["warnings"]
            .to_string()
            .contains("sales_2")
    );
    page.server.insert(
        "POST /api/report-transfers".to_owned(),
        (
            200,
            transferred(json!({"removedShares": 0, "warnings": []})),
        ),
    );
    let effects = page.event(KEY, "submit", json!({}));
    assert_eq!(
        attributes(http(&effects, "PATCH")[0]),
        &json!({"name": "sales_2"})
    );
    // It asks again what the transfer does before it does it.
    assert_eq!(attributes(http(&effects, "POST")[0])["dryRun"], true);
    assert_eq!(page.model(KEY)["dialog"]["status"], "ready");
}

pub(super) fn drilled(value: Value) -> Value {
    json!({"data": {"type": "report-drills", "id": "d", "attributes": {
            "ranAt": "2026-03-31T12:00:00Z", "timeZone": "Europe/Berlin", "dataset": "sales",
            "figure": {"value": {"key": "amount", "label": "Amount", "type": "number",
                "format": {"kind": "integer"}}, "cell": {"value": value}},
            "records": {"key": "sales", "kind": "records", "status": "ok",
                "fields": [{"key": "name", "label": "Name", "type": "text"}],
                "rows": [{"id": "d1", "cells": [{"value": "One"}]}], "more": true,
                "hidden": {"rows": 0, "columns": 0, "values": 0}, "notes": []},
            "list": {"collection": "deals", "query": {"filter[stage][eq]": "open"}}}}})
}

#[test]
fn a_figure_opens_its_records_and_says_when_it_moved() {
    let mut page = page();
    page.server.insert(
        "POST /api/report-drills".to_owned(),
        (200, drilled(json!(10))),
    );
    let effects = page.event("kn.pivot", "drill", json!({"row": "r0", "column": 0}));
    let sent = attributes(http(&effects, "POST")[0]).clone();
    assert_eq!(sent["row"], dataset()["rows"][0]);
    assert_eq!(sent["column"], dataset()["columns"][0]);
    assert_eq!(sent["value"], "amount");
    let drill = page.model(KEY)["drill"].clone();
    assert_eq!(drill["status"], "ready");
    assert_eq!(
        drill["records"]["rows"][0]["link"]["route"],
        "core.app.record"
    );
    assert_eq!(drill["list"]["link"]["route"], "core.app.records");
    assert!(!drill.to_string().contains("The data was updated"));
    page.event(KEY, "close", json!({}));
    assert_eq!(page.model(KEY)["drill"], Value::Null);

    page.server.insert(
        "POST /api/report-drills".to_owned(),
        (200, drilled(json!(12))),
    );
    page.event("kn.pivot", "drill", json!({"row": "r0", "column": 0}));
    let drill = page.model(KEY)["drill"].to_string();
    assert!(drill.contains("The figure is now"), "{drill}");
}

#[test]
fn sharing_saves_each_change_at_once() {
    let share = |id: &str, access: &str| {
        json!({"type": "report-shares", "id": id, "attributes": {"access": access,
            "includeBelow": false, "granteeName": "Grace"},
            "relationships": {"user": {"data": {"type": "users", "id": "u2"}}}})
    };
    let mut page = page();
    page.server.insert(
        "GET /api/report-shares".to_owned(),
        (200, json!({"data": []})),
    );
    page.event(KEY, "action", json!({"key": "share"}));
    assert_eq!(page.model(KEY)["share"]["mode"], "private");
    page.event(KEY, "mode", json!({"key": "people"}));
    page.server.insert(
        "GET /api/report-grantees".to_owned(),
        (
            200,
            json!({"data": [{"type": "report-grantees", "id": "u2",
            "attributes": {"kind": "user", "name": "Grace", "email": "grace@example.com"}}]}),
        ),
    );
    assert!(http(&page.event(KEY, "search", json!({"text": "g"})), "GET").is_empty());
    page.event(KEY, "search", json!({"text": "gr"}));
    fire(&mut page, 250);
    assert_eq!(
        page.model(KEY)["share"]["search"]["results"][0]["name"],
        "Grace"
    );
    page.server.insert(
        "POST /api/report-shares".to_owned(),
        (201, json!({"data": share("s9", "open")})),
    );
    let effects = page.event(KEY, "add", json!({"id": "u2"}));
    assert_eq!(
        attributes(http(&effects, "POST")[0]),
        &json!({"access": "open"})
    );
    let shown = page.model(KEY)["share"].clone();
    assert_eq!(shown["people"][0]["accessText"], "Can open");
    assert_eq!(shown["search"]["results"][0]["added"], true);
    page.server.insert(
        "PATCH /api/report-shares/s9".to_owned(),
        (200, json!({"data": share("s9", "edit")})),
    );
    page.event(KEY, "access", json!({"id": "s9", "access": "edit"}));
    assert_eq!(page.model(KEY)["share"]["people"][0]["access"], "edit");
    // Back to "Only me" takes something from someone: it is asked first.
    let effects = page.event(KEY, "mode", json!({"key": "private"}));
    assert!(http(&effects, "DELETE").is_empty());
    page.server.insert(
        "DELETE /api/report-shares/s9".to_owned(),
        (204, Value::Null),
    );
    let effects = page.event(KEY, "submit", json!({}));
    assert_eq!(http(&effects, "DELETE").len(), 1);
    assert_eq!(page.model(KEY)["share"]["people"], json!([]));
}

#[test]
fn a_narrow_page_has_chips_and_an_outline() {
    let mut page = open(server(ALL), json!({"p.stage": "won"}), "compact");
    let model = page.model(KEY);
    assert_eq!(model["compact"], true);
    assert_eq!(model["parameters"]["items"][1]["text"], "Won");
    assert_eq!(model["parameters"]["open"], false);
    page.event(KEY, "sheet", json!({"open": true}));
    assert_eq!(page.model(KEY)["parameters"]["open"], true);
    assert_eq!(page.model("kn.pivot")["mode"], "outline");
    let rows = page.model("kn.pivot")["outline"].clone();
    page.event("kn.pivot", "toggle", json!({"row": rows[0]["key"]}));
    let more = page.model("kn.pivot")["outline"].clone();
    assert!(more.as_array().map(Vec::len) > rows.as_array().map(Vec::len));
    // A row of the last level opens its columns, and closes them.
    let last = more[1]["key"].clone();
    page.event("kn.pivot", "toggle", json!({"row": last}));
    let split = page.model("kn.pivot")["outline"].clone();
    assert_eq!(split[2]["label"], "Open", "{split}");
    page.event("kn.pivot", "toggle", json!({"row": last}));
    assert_eq!(page.model("kn.pivot")["outline"], more);
    page.send(json!({"kind": "resize", "session": "s1", "sizeClass": "regular"}));
    assert_eq!(page.model("kn.pivot")["mode"], "grid");
}

#[test]
fn a_report_that_is_gone_is_not_found() {
    let mut server = server(ALL);
    server.insert(
        "GET /api/reports/rpt1".to_owned(),
        (404, json!({"errors": []})),
    );
    let page = open(server, json!({}), "regular");
    let root = page.core.tree("s1").expect("the session")["root"].clone();
    assert!(root.to_string().contains("VIEW_NOT_FOUND"), "{root}");
    assert!(manifest()["routes"].is_array());
}

#[test]
fn an_address_cannot_name_a_record_the_reader_may_not_open() {
    for multiple in [false, true] {
        let mut own = resource(ALL);
        own["data"]["attributes"]["page"]["parameters"] = json!([{"key": "deal",
            "type": "reference", "label": "Deal", "required": false, "multiple": multiple,
            "collection": "deals", "displayField": "name", "default": null}]);
        let mut server = server(ALL);
        server.insert("GET /api/reports/rpt1".to_owned(), (200, own));
        server.insert("GET /api/deals/d9".to_owned(), (404, json!({"errors": []})));
        server.insert("GET /api/deals".to_owned(), (200, json!({"data": []})));
        let page = open(server, json!({"p.deal": "d9"}), "regular");
        let key = if multiple {
            "kn.tag-input"
        } else {
            "kn.record-input"
        };
        assert!(
            page.model(key).to_string().contains("Record unavailable"),
            "{}",
            page.model(key)
        );
        if !multiple {
            let chip = page.model(KEY)["parameters"]["items"][0]["text"].clone();
            assert_eq!(chip, "Record unavailable");
        }
    }
}

#[test]
fn paper_opens_every_tab_and_writes_a_chosen_list_out() {
    let stages = ["a", "b", "c", "d", "e"];
    let server = || {
        let mut own = resource(ALL);
        let page = &mut own["data"]["attributes"]["page"];
        page["parameters"] = json!([{"key": "stage", "type": "choice", "label": "Stage",
            "required": false, "multiple": true, "default": stages,
            "options": stages.map(|s| json!({"value": s, "label": s.to_uppercase()}))}]);
        let mut nodes = page["layout"]["nodes"].as_array().cloned().unwrap();
        let tab = |id: &str, children: Vec<Value>| {
            json!({"id": id, "kind": "component", "type": "kn.tab", "componentVersion": "1.0.0",
                "props": {"key": id, "label": id}, "slots": {"children": children}, "events": {}})
        };
        let second = nodes.split_off(1);
        page["layout"]["nodes"] = json!([{"id": "tabs", "kind": "component", "type": "kn.tabs",
            "componentVersion": "2.0.0", "props": {"label": "Parts"}, "events": {},
            "slots": {"tabs": [tab("one", nodes), tab("two", second)]}}]);
        let mut server = server(ALL);
        server.insert("GET /api/reports/rpt1".to_owned(), (200, own));
        server
    };
    let input = || {
        json!({"kind": "open", "sizeClass": "regular", "readOnly": true,
            "target": {"reportPage": {"id": "rpt1"}, "query": {}}})
    };
    let chosen = |page: &Page| page.model(KEY)["parameters"]["items"][0]["text"].clone();
    let drawn = |page: &Page| page.core.tree("s1").unwrap()["root"].to_string();

    let screen = open_as(server(), input());
    assert_eq!(chosen(&screen), "5 chosen");
    assert!(drawn(&screen).contains("\"kn.stat\"") && !drawn(&screen).contains("\"kn.pivot\""));

    let paper = open_paper(server(), input());
    assert_eq!(chosen(&paper), "A, B, C, D, E");
    assert!(drawn(&paper).contains("\"kn.stat\"") && drawn(&paper).contains("\"kn.pivot\""));
}

// ---- fixtures ----
//
// `KN_WRITE_REPORT_FIXTURES=1 cargo test -p kn-ui-core report_fixtures` writes the inputs of
// `render/models/kn.report-page.*` and `kn.pivot.*` from the runs below; `KN_WRITE_CORE_FIXTURES=1`
// with `KN_FIXTURE=kn.report-page` and `…=kn.pivot` then records their `expect`, which a reviewer
// reads like code.

pub(crate) fn record(name: &str, description: &str, page: &Page) {
    let host = (manifest(), crate::models::report_harness::context());
    record_in(name, description, page, host);
}

/// [`record`] on another host: its manifest and its context.
pub(crate) fn record_in(
    name: &str,
    description: &str,
    page: &Page,
    (mut manifest, context): (Value, Value),
) {
    use crate::models::report_harness::catalog;
    let path = format!(
        "{}/../../../kn-protocol/ui/conformance/render/models/{name}.json",
        env!("CARGO_MANIFEST_DIR")
    );
    let used = [
        KEY,
        "kn.pivot",
        "kn.stat",
        "kn.chart",
        "kn.date-range-input",
        "kn.choice-input",
        "kn.text-input",
        crate::models::report_ask::KEY,
        "kn.page-header",
        "kn.section",
        "kn.record-list",
        crate::models::report_block::KEY,
        crate::models::record_reports::KEY,
        crate::models::home_reports::KEY,
    ];
    // A fixture carries what its own pages draw.
    let drawn = page.core.tree("s1").expect("the session").to_string();
    // The core writes a record's page with what the catalog has.
    let record = drawn.contains("\"kn.record-detail\"");
    let mut entries = catalog();
    if let Some(all) = entries.as_array_mut() {
        all.retain(|entry| {
            let key = entry["key"].as_str().unwrap_or_default();
            drawn.contains(&format!("\"{key}\"")) && used.contains(&key)
                || record
                    && [
                        "kn.accordion",
                        "kn.accordion-item",
                        "kn.card",
                        "kn.record-composer",
                        "kn.record-detail",
                        "kn.record-field",
                        "kn.record-header",
                        "kn.record-section",
                        "kn.related-list",
                        "kn.stage-path",
                        "kn.timeline",
                    ]
                    .contains(&key)
        });
    }
    let steps: Vec<Value> = page
        .inputs
        .iter()
        .map(|input| json!({"input": input, "expect": {}}))
        .collect();
    // The fixture locale's words are the keys: no message is needed.
    manifest["messages"] = json!({});
    let file = json!({"description": description, "runners": ["core"], "context": context,
        "manifest": manifest, "catalog": entries, "steps": steps});
    let text = serde_json::to_string_pretty(&file).expect("json");
    std::fs::write(path, format!("{text}\n")).expect("written");
}

#[test]
fn report_fixtures() {
    if std::env::var("KN_WRITE_REPORT_FIXTURES").as_deref() != Ok("1") {
        return;
    }
    let mut one = page();
    choose(&mut one, "won");
    fire(&mut one, 300);
    one.event(KEY, "action", json!({"key": "rename"}));
    one.event(KEY, "input", json!({"value": "Pipeline"}));
    one.event(KEY, "close", json!({}));
    one.server.insert(
        "GET /api/report-folders".to_owned(),
        (
            200,
            json!({"data": [{"type": "report-folders", "id": "f1",
            "attributes": {"displayName": "Monthly"}}]}),
        ),
    );
    one.event(KEY, "action", json!({"key": "move"}));
    one.event(KEY, "choose", json!({"value": "f1"}));
    one.event(KEY, "close", json!({}));
    one.server.insert(
        "POST /api/report-transfers".to_owned(),
        (
            200,
            transferred(json!({"removedShares": 2,
            "warnings": [{"code": "NAMES_RECORD", "detail": "x", "label": "One deal"}]})),
        ),
    );
    one.event(KEY, "action", json!({"key": "publish"}));
    record(
        "kn.report-page",
        "A report's page (kn-dev spec p11/02 R29, R34, R35): one run fills every block, a changed parameter runs again and goes into the address, then the rename, move and publish questions.",
        &one,
    );

    let late = json!({"key": "sales", "kind": "groups", "status": "timedOut"});
    let mut server = server(ALL);
    server.insert("POST /api/report-runs".to_owned(), ran(vec![late]));
    let mut messages = open(
        server,
        json!({"p.stage": "lost", "p.period": "2026-01-01..2026-02-01"}),
        "regular",
    );
    messages.server.insert(
        "POST /api/report-runs".to_owned(),
        (202, background("queued", false)),
    );
    messages.server.insert(
        "GET /api/report-runs/run9".to_owned(),
        (200, background("completed", true)),
    );
    messages.event("kn.pivot", "$background", json!({}));
    fire(&mut messages, 3000);
    messages.server.insert(
        "GET /api/report-runs/run9/result".to_owned(),
        (
            200,
            json!({"data": {"type": "report-results", "id": "run9",
            "attributes": result(vec![dataset()])}}),
        ),
    );
    messages.event(KEY, "notice", json!({"key": "background"}));
    record(
        "kn.report-page.messages",
        "A report's messages (kn-dev spec p11/02 R29, R36): an address value left out, a dataset that took too long, a run in the background that its notice opens, and what is hidden under a block.",
        &messages,
    );

    let mut shared = page();
    shared.server.insert(
        "GET /api/report-shares".to_owned(),
        (
            200,
            json!({"data": [{"type": "report-shares", "id": "s1", "attributes": {"access": "open",
            "includeBelow": true, "granteeName": "Sales"},
            "relationships": {"orgNode": {"data": {"type": "org-nodes", "id": "n1"}}}}]}),
        ),
    );
    shared.server.insert("GET /api/report-grantees".to_owned(), (200, json!({"data": [
        {"type": "report-grantees", "id": "u2", "attributes": {"kind": "user", "name": "Grace", "email": "grace@example.com"}},
        {"type": "report-grantees", "id": "n1", "attributes": {"kind": "orgNode", "name": "Sales"}}]})));
    shared.server.insert(
        "POST /api/report-shares".to_owned(),
        (
            201,
            json!({"data": {"type": "report-shares", "id": "s2", "attributes": {"access": "open",
            "granteeName": "Grace"},
            "relationships": {"user": {"data": {"type": "users", "id": "u2"}}}}}),
        ),
    );
    shared.server.insert(
        "POST /api/report-transfers".to_owned(),
        (
            200,
            transferred(json!({"removedShares": 2, "warnings": []})),
        ),
    );
    shared.event(KEY, "action", json!({"key": "share"}));
    shared.event(KEY, "search", json!({"text": "gr"}));
    fire(&mut shared, 250);
    shared.event(KEY, "add", json!({"id": "u2"}));
    shared.event(KEY, "mode", json!({"key": "everyone"}));
    shared.event(KEY, "cancel", json!({}));
    shared.event(KEY, "mode", json!({"key": "private"}));
    record(
        "kn.report-page.share",
        "The share dialog (kn-dev spec p11/02 R40): the present list, a search, one person added at once, and the two questions before Everyone and Only me.",
        &shared,
    );

    let mut several = server_of(ALL);
    several.insert("POST /api/report-runs".to_owned(), ran(vec![two_values()]));
    let mut narrow = open(several, json!({}), "compact");
    narrow.event(KEY, "sheet", json!({"open": true}));
    narrow.event(KEY, "sheet", json!({"open": false}));
    for at in [0, 1] {
        let row = narrow.model("kn.pivot")["outline"][at]["key"].clone();
        narrow.event("kn.pivot", "toggle", json!({"row": row}));
    }
    record(
        "kn.report-page.compact",
        "A report's page in a compact size (kn-dev spec p11/02 R38): the parameter chips and their sheet, and the pivot as a list with every value, whose rows open the next level and then their columns.",
        &narrow,
    );

    let mut cross = page();
    cross.server.insert(
        "POST /api/report-drills".to_owned(),
        (200, drilled(json!(12))),
    );
    cross.event("kn.pivot", "drill", json!({"row": "r0", "column": 0}));
    cross.event(KEY, "close", json!({}));
    record(
        "kn.pivot",
        "A pivot (kn-dev spec p11/02 R37, R39): two row keys with subtotals, one column key, totals and changes; a figure opens its records and says that it moved.",
        &cross,
    );

    let mut shaded = resource(ALL);
    let nodes = &mut shaded["data"]["attributes"]["page"]["layout"]["nodes"];
    nodes[2]["props"]["shading"] = json!("change");
    let mut size = nodes[2].clone();
    size["id"] = json!("size");
    size["props"]["shading"] = json!("size");
    size["props"]["title"] = json!("By size");
    *nodes = json!([nodes[2].clone(), size]);
    let mut server = server_of(ALL);
    server.insert("GET /api/reports/rpt1".to_owned(), (200, shaded));
    record(
        "kn.pivot.shading",
        "A pivot's two shadings (kn-dev spec p11/02 R37): by change and by size; a subtotal and a total have none.",
        &open(server, json!({}), "regular"),
    );
}
