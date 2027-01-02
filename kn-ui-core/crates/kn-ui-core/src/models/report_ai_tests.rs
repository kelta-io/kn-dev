//! Kn-dev spec p11/03: the question, a draft's page, the summary and what changed.

use serde_json::{Value, json};

use super::tests::{attributes, choose, record, runs};
use super::{KEY, report_ask};
use crate::models::entry_harness::{Page, Server, http};
use crate::models::report_harness::{
    ALL, dataset, fire, layout, open, open_as, open_building, parameters, ran, resource, result,
    server,
};

fn options(ask: bool, summaries: bool) -> (u16, Value) {
    (
        200,
        json!({"data": {"type": "report-options", "id": "mine",
            "attributes": {"ask": ask, "summaries": summaries}}}),
    )
}

/// The report with its summary on, and what the workspace allows.
fn summarized() -> Server {
    let mut report = resource(ALL);
    report["data"]["attributes"]["page"]["summary"] = json!(true);
    let (status, mut run) = ran(vec![dataset()]);
    run["data"]["relationships"]["summary"] =
        json!({"data": {"type": "report-summaries", "id": "sum1"}});
    let mut server = server(ALL);
    server.insert("GET /api/reports/rpt1".to_owned(), (200, report));
    server.insert("GET /api/report-options".to_owned(), options(true, true));
    server.insert("POST /api/report-runs".to_owned(), (status, run));
    server.insert(
        "GET /api/report-summaries/sum1".to_owned(),
        summary("running", json!({})),
    );
    server
}

fn summary(status: &str, more: Value) -> (u16, Value) {
    let mut attributes = json!({"status": status, "createdAt": "2026-03-31T12:00:00Z"});
    for (name, value) in more.as_object().into_iter().flatten() {
        attributes[name] = value.clone();
    }
    (
        200,
        json!({"data": {"type": "report-summaries", "id": "sum1", "attributes": attributes}}),
    )
}

fn written() -> (u16, Value) {
    summary(
        "completed",
        json!({"language": "en", "partial": true, "parts": [
            {"text": "Sales came to "},
            {"column": dataset()["values"][0], "value": "76"},
            {"text": ", most of it in "},
            {"keys": [{"column": dataset()["rowKeys"][0], "key": {"value": "South"}}]},
            {"text": "."}]}),
    )
}

fn sent<'a>(effects: &'a [Value], path: &str) -> Vec<&'a Value> {
    http(effects, "POST")
        .into_iter()
        .filter(|effect| effect["path"] == path)
        .collect()
}

fn page() -> Page {
    open(summarized(), json!({}), "regular")
}

// ---- the summary (R30, R35, R36) ----

#[test]
fn opening_asks_for_the_summary_and_the_figures_do_not_wait() {
    let page = page();
    let run = runs(&page.effects);
    assert_eq!(run.len(), 1, "one run holds both");
    assert_eq!(attributes(&run[0])["summary"], true);
    let model = page.model(KEY);
    assert_eq!(model["busy"], false);
    assert!(page.model("kn.stat").to_string().contains("76"));
    assert_eq!(model["summary"]["status"], "writing");
    assert_eq!(model["summary"]["text"], Value::Null);
}

#[test]
fn a_summary_formats_its_own_values_and_says_who_wrote_it() {
    let mut page = page();
    page.server
        .insert("GET /api/report-summaries/sum1".to_owned(), written());
    fire(&mut page, 1000);
    let summary = page.model(KEY)["summary"].clone();
    assert_eq!(summary["status"], "ready");
    let text = summary["text"].as_str().expect("text");
    assert!(text.starts_with("Sales came to ") && text.ends_with(", most of it in South."));
    assert!(text.contains("76"), "{text}");
    assert_eq!(summary["language"], "en");
    assert_eq!(
        summary["label"],
        "Written by AI from the figures on this page. Every number is taken from the report."
    );
    assert_eq!(summary["partial"], "It covers only the parts you can see.");
}

#[test]
fn a_changed_parameter_offers_a_summary_and_refresh_asks_for_one() {
    let mut page = page();
    page.server
        .insert("GET /api/report-summaries/sum1".to_owned(), written());
    fire(&mut page, 1000);
    page.server
        .insert("POST /api/report-runs".to_owned(), ran(vec![dataset()]));
    choose(&mut page, "won");
    let run = runs(&fire(&mut page, 300));
    assert!(attributes(&run[0]).get("summary").is_none());
    let model = page.model(KEY);
    assert_eq!(model["summary"]["status"], "offer");
    assert_eq!(model["summary"]["offer"], "Summarize these figures");
    let run = runs(&page.event(KEY, "summarize", json!({})));
    assert_eq!(attributes(&run[0])["summary"], true);
    assert_eq!(attributes(&run[0])["parameters"], json!({"stage": "won"}));
    let run = runs(&page.event(KEY, "action", json!({"key": "refresh"})));
    assert_eq!(attributes(&run[0])["summary"], true);
}

#[test]
fn no_summary_leaves_nothing_in_its_place() {
    for answer in [
        summary("none", json!({})),
        summary("failed", json!({})),
        (
            404,
            json!({"errors": [{"status": "404", "code": "NOT_FOUND"}]}),
        ),
    ] {
        let mut server = summarized();
        server.insert("GET /api/report-summaries/sum1".to_owned(), answer);
        let page = open(server, json!({}), "regular");
        assert_eq!(page.model(KEY)["summary"], Value::Null);
    }
}

#[test]
fn slow_options_do_not_hold_the_figures() {
    let mut server = summarized();
    server.remove("GET /api/report-options");
    let mut page = open(server, json!({}), "regular");
    assert!(runs(&page.effects).is_empty());
    assert_eq!(page.model(KEY)["busy"], true);
    page.server
        .insert("POST /api/report-runs".to_owned(), ran(vec![dataset()]));
    let run = runs(&fire(&mut page, 400));
    assert_eq!(run.len(), 1);
    assert!(attributes(&run[0]).get("summary").is_none());
    let id = page
        .effects
        .iter()
        .find(|effect| effect["path"] == report_ask::OPTIONS)
        .expect("the read")["id"]
        .clone();
    let (status, body) = options(true, true);
    page.answer(&id, status, body);
    assert_eq!(page.model(KEY)["summary"]["status"], "offer");
}

#[test]
fn a_report_with_its_summary_off_or_switched_off_has_none() {
    let mut server = server(ALL);
    server.insert("GET /api/report-options".to_owned(), options(false, true));
    let plain = open(server, json!({}), "regular");
    assert!(
        attributes(&runs(&plain.effects)[0])
            .get("summary")
            .is_none()
    );
    assert_eq!(plain.model(KEY)["summary"], Value::Null);
    let mut server = summarized();
    server.insert("GET /api/report-options".to_owned(), options(false, false));
    server.insert("POST /api/report-runs".to_owned(), ran(vec![dataset()]));
    let off = open(server, json!({}), "regular");
    assert!(attributes(&runs(&off.effects)[0]).get("summary").is_none());
    assert_eq!(off.model(KEY)["summary"], Value::Null);
    assert_eq!(off.model(KEY)["ask"], Value::Null);
}

// ---- the question (R40, R42, R43) ----

fn queued(id: &str) -> (u16, Value) {
    (202, draft(id, json!({"status": "queued"})))
}

fn draft(id: &str, more: Value) -> Value {
    let mut attributes = json!({"question": "Sales by region", "earlier": [],
        "createdAt": "2026-03-31T12:00:00Z"});
    for (name, value) in more.as_object().into_iter().flatten() {
        attributes[name] = value.clone();
    }
    json!({"data": {"type": "report-drafts", "id": id, "attributes": attributes,
        "relationships": {"report": {"data": null}, "previous": {"data": null}},
        "meta": {"personalFieldsLeftOut": true}}})
}

fn navigated(effects: &[Value]) -> Vec<&Value> {
    effects
        .iter()
        .filter(|effect| effect["kind"] == "navigate")
        .collect()
}

#[test]
fn a_question_about_a_report_opens_its_draft() {
    let mut page = page();
    let ask = page.model(KEY)["ask"].clone();
    assert_eq!(ask["label"], "Ask about this report, or change it");
    let note = ask["note"].to_string();
    assert!(note.contains("not your records"), "{note}");
    assert!(
        note.contains("totals with the names of their groups"),
        "{note}"
    );
    assert!(sent(&page.event(KEY, "ask", json!({})), report_ask::DRAFTS).is_empty());
    assert_eq!(
        page.model(KEY)["ask"]["error"],
        "Write what you want to know."
    );
    page.event(KEY, "question", json!({"value": "Only won ones"}));
    page.server
        .insert("POST /api/report-drafts".to_owned(), queued("d1"));
    let effects = page.event(KEY, "ask", json!({}));
    let asked = sent(&effects, report_ask::DRAFTS)[0];
    assert_eq!(attributes(asked)["question"], "Only won ones");
    assert_eq!(attributes(asked)["timeZone"], "Europe/Berlin");
    assert_eq!(
        asked["body"]["data"]["relationships"],
        json!({"report": {"data": {"type": "reports", "id": "rpt1"}}})
    );
    let to = navigated(&effects)[0];
    assert_eq!(to["route"], "core.app.report-draft");
    assert_eq!(to["params"], json!({"id": "d1"}));
}

#[test]
fn a_refused_question_stays_and_says_why() {
    let mut page = page();
    for (status, code, words) in [
        (409, "REPORT_AI_OFF", "switched off"),
        (429, "REPORT_AI_LIMIT", "many questions"),
        (409, "REPORT_USES_HIDDEN_FIELDS", "fields you can't see"),
        (500, "INTERNAL", "wasn't sent"),
    ] {
        page.server.insert(
            "POST /api/report-drafts".to_owned(),
            (
                status,
                json!({"errors": [{"status": status.to_string(), "code": code}]}),
            ),
        );
        page.event(KEY, "question", json!({"value": "Why?"}));
        page.event(KEY, "ask", json!({}));
        let ask = page.model(KEY)["ask"].clone();
        assert_eq!(ask["value"], "Why?");
        assert_eq!(ask["status"], "ready");
        let error = ask["error"].as_str().expect("a reason");
        assert!(error.contains(words), "{code}: {error}");
    }
}

#[test]
fn a_report_whose_definition_is_not_served_takes_no_question() {
    let mut server = summarized();
    let mut report = resource(ALL);
    report["data"]["attributes"]["definition"] = Value::Null;
    server.insert("GET /api/reports/rpt1".to_owned(), (200, report));
    let page = open(server, json!({}), "regular");
    assert_eq!(page.model(KEY)["ask"], Value::Null);
}

fn library(answer: (u16, Value)) -> Page {
    library_in(answer, open_as)
}

fn library_in(answer: (u16, Value), open: fn(Server, Value) -> Page) -> Page {
    let mut server = Server::new();
    server.insert("GET /api/report-options".to_owned(), answer);
    open(
        server,
        json!({"kind": "open", "sizeClass": "regular", "target": {"definition": {
            "schemaVersion": 1, "state": {"hint": {"schema": {"type": "string", "maxLength": 500}, "default": ""}}, "sources": {},
            "actions": {}, "nodes": [{"id": "ask", "kind": "component", "type": report_ask::KEY,
                "componentVersion": "1.0.0", "slots": {}, "events": {},
                "props": {"hintState": "hint", "hint": "Above.", "hintOff": "Elsewhere."}},
                {"id": "text", "kind": "component", "type": "kn.page-header",
                "componentVersion": "1.0.0", "slots": {}, "events": {},
                "props": {"title": {"$state": "hint"}}}]}}}),
    )
}

#[test]
fn the_library_asks_says_what_to_set_or_draws_nothing() {
    let mut on = library(options(true, false));
    let model = on.model(report_ask::KEY);
    assert_eq!(model["ask"]["label"], "What do you want to know?");
    assert_eq!(model["ask"]["submit"], "Draft report");
    assert_eq!(
        model["ask"]["note"],
        json!([
            "The model sees your question and the names, descriptions and choices of the fields you can open, not your records."
        ])
    );
    assert_eq!(on.node("kn.page-header")["props"]["title"], "Above.");
    on.event(report_ask::KEY, "question", json!({"value": "Open deals"}));
    on.server
        .insert("POST /api/report-drafts".to_owned(), queued("d1"));
    let effects = on.event(report_ask::KEY, "ask", json!({}));
    assert!(
        sent(&effects, report_ask::DRAFTS)[0]["body"]["data"]
            .get("relationships")
            .is_none()
    );
    assert_eq!(navigated(&effects)[0]["route"], "core.app.report-draft");

    let plain = library(options(false, false));
    assert_eq!(
        plain.model(report_ask::KEY),
        json!({"ask": null, "setup": null, "create": null})
    );
    assert_eq!(plain.node("kn.page-header")["props"]["title"], "Elsewhere.");

    let (status, mut body) = options(false, false);
    body["data"]["attributes"]["missing"] = json!([
        {"code": "MODEL_MISSING", "by": "workspace", "setting": "reports.ai.model"}]);
    let admin = library((status, body)).model(report_ask::KEY);
    assert_eq!(admin["ask"], Value::Null);
    let setup = admin["setup"].as_str().expect("one line");
    assert!(setup.contains("reports.ai.model"), "{setup}");

    // **New report** does not need Ask (kn-dev spec p11/04 R1).
    let builds = library_in(options(false, false), open_building);
    assert_eq!(
        builds.model(report_ask::KEY),
        json!({"ask": null, "setup": null, "create": {"label": "New report",
            "link": {"route": "core.app.report-new", "params": {}}}})
    );
}

// ---- a draft's page (R41) ----

fn draft_page() -> Value {
    json!({"title": "Sales by region", "parameters": parameters(),
        "datasets": [{"key": "sales", "title": "Sales", "kind": "groups", "status": "ok",
            "source": "deals", "drill": true}],
        "layout": layout(), "actions": []})
}

fn completed() -> Value {
    json!({"status": "completed", "title": "Sales by region", "definition": {"schemaVersion": 1},
        "earlier": ["What is open?"], "page": draft_page(),
        "reading": [{"dataset": "sales", "title": "Sales", "rows": [
            {"kind": "measure", "text": "the amount of deals"},
            {"kind": "period", "text": "this month"}]}],
        "assumptions": ["Amount means the amount field."], "questions": [],
        "suggestions": ["Split it by stage"], "endedAt": "2026-03-31T12:00:09Z"})
}

fn drafts(answer: Value) -> Server {
    Server::from([
        ("GET /api/report-drafts/d1".to_owned(), (200, answer)),
        (
            "POST /api/report-previews".to_owned(),
            (
                201,
                json!({"data": {"type": "report-previews", "id": "p1",
                    "attributes": result(vec![dataset()])}}),
            ),
        ),
    ])
}

fn open_draft(answer: Value, size: &str) -> Page {
    open_as(
        drafts(answer),
        json!({"kind": "open", "sizeClass": size, "target": {"reportPage": {"draft": "d1"}}}),
    )
}

fn keys(page: &Page) -> Vec<String> {
    page.model(KEY)["actions"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|action| action["key"].as_str().map(str::to_owned))
        .collect()
}

/// The ways into the report builder (kn-dev spec p11/04 R1, R5, R34).
#[test]
fn the_builder_opens_only_where_it_can_run() {
    let edit = |page: &Page| {
        page.model(KEY)["actions"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|action| action["key"] == "edit")
            .cloned()
            .unwrap_or(Value::Null)
    };
    let saved = |size: &str| {
        json!({"kind": "open", "sizeClass": size,
            "target": {"reportPage": {"id": "rpt1"}, "query": {}}})
    };
    assert_eq!(edit(&page()), Value::Null, "a host with no builder");
    assert_eq!(
        edit(&open_building(server(ALL), saved("regular"))),
        json!({"key": "edit", "label": "Edit", "place": "bar",
            "link": {"route": "core.app.report-edit", "params": {"id": "rpt1"}}})
    );
    assert_eq!(
        edit(&open_building(server(ALL), saved("compact"))),
        Value::Null,
        "a phone"
    );
    assert_eq!(
        edit(&open_building(server(&["copy"]), saved("regular"))),
        Value::Null,
        "a reader"
    );
    let mut hidden = server(&[]);
    let mut withheld = resource(&[]);
    withheld["data"]["attributes"]["page"]["editWithheld"] = json!(true);
    hidden.insert("GET /api/reports/rpt1".to_owned(), (200, withheld));
    let off = edit(&open_building(hidden, saved("regular")));
    assert_eq!(
        off["disabled"]["reason"],
        "This report uses fields you can't see, so you can't edit it"
    );
    assert_eq!(off["link"], Value::Null);

    let drafted = json!({"kind": "open", "sizeClass": "regular",
        "target": {"reportPage": {"draft": "d1"}}});
    let mut answer = draft("d1", completed());
    let of_draft = edit(&open_building(drafts(answer.clone()), drafted.clone()));
    assert_eq!(of_draft["label"], "Edit in builder");
    assert_eq!(
        of_draft["link"],
        json!({"route": "core.app.report-new", "params": {}, "query": {"draft": "d1"}})
    );
    answer["data"]["relationships"]["report"] = json!({"data": {"type": "reports", "id": "rpt1"}});
    let mut changing = drafts(answer);
    changing.insert("GET /api/reports/rpt1".to_owned(), (200, resource(ALL)));
    assert_eq!(
        edit(&open_building(changing, drafted))["link"],
        json!({"route": "core.app.report-edit", "params": {"id": "rpt1"},
            "query": {"draft": "d1"}})
    );
}

#[test]
fn a_draft_says_what_it_does_and_opens_its_report_in_place() {
    let mut page = open_draft(draft("d1", json!({"status": "queued"})), "regular");
    let model = page.model(KEY);
    assert_eq!(model["title"], "Draft report");
    assert_eq!(model["draft"]["progress"], "Waiting to start");
    assert_eq!(model["draft"]["stop"], "Stop");
    assert_eq!(model["draft"]["empty"], "The report appears here.");
    assert_eq!(model["ask"]["status"], "waiting");
    assert!(sent(&page.effects, "/api/report-previews").is_empty());
    page.server.insert(
        "GET /api/report-drafts/d1".to_owned(),
        (
            200,
            draft("d1", json!({"status": "running", "step": "repairing"})),
        ),
    );
    fire(&mut page, 1000);
    assert_eq!(
        page.model(KEY)["draft"]["progress"],
        "Checking and correcting the report"
    );
    page.event(KEY, "question", json!({"value": "And then"}));
    page.server.insert(
        "GET /api/report-drafts/d1".to_owned(),
        (200, draft("d1", completed())),
    );
    let effects = fire(&mut page, 1500);
    let run = sent(&effects, "/api/report-previews");
    assert_eq!(run.len(), 1);
    assert_eq!(
        attributes(run[0])["definition"],
        json!({"schemaVersion": 1})
    );
    assert!(attributes(run[0]).get("mode").is_none());
    let model = page.model(KEY);
    assert_eq!(model["title"], "Sales by region");
    assert_eq!(model["draft"]["empty"], Value::Null);
    assert_eq!(model["draft"]["progress"], Value::Null);
    assert_eq!(model["draft"]["earlier"], json!(["What is open?"]));
    assert_eq!(
        model["draft"]["reading"]["datasets"][0]["rows"][1],
        json!({"label": "Period", "text": "this month"})
    );
    assert_eq!(
        model["draft"]["personal"],
        "Fields with personal data were kept from the model."
    );
    assert_eq!(model["ask"]["value"], "And then", "what was typed stays");
    assert_eq!(keys(&page), ["save", "refresh"]);
    assert_eq!(page.model("kn.pivot")["data"], "ready");
    assert!(runs(&page.effects).is_empty());
    assert_eq!(model["summary"], Value::Null, "a draft has no summary");
}

#[test]
fn change_answers_and_suggestions_ask_again_from_this_draft() {
    let mut page = open_draft(draft("d1", completed()), "regular");
    page.server
        .insert("POST /api/report-drafts".to_owned(), queued("d2"));
    page.event(KEY, "change", json!({"dataset": 0, "row": 1}));
    assert_eq!(page.model(KEY)["ask"]["value"], "Instead of “this month”: ");
    let effects = page.event(KEY, "suggest", json!({"index": 0}));
    let asked = sent(&effects, report_ask::DRAFTS)[0];
    assert_eq!(attributes(asked)["question"], "Split it by stage");
    assert_eq!(
        asked["body"]["data"]["relationships"],
        json!({"previous": {"data": {"type": "report-drafts", "id": "d1"}}})
    );
    let to = navigated(&effects)[0];
    assert_eq!(to["params"], json!({"id": "d2"}));
    assert_ne!(to["replace"], true, "Back returns to this draft");

    let asks = json!({"status": "needsAnswer", "questions": [
        {"question": "Which date?", "answers": ["Created", "Closed"]},
        {"question": "Which currency?", "answers": ["All", "Own"]}]});
    let mut page = open_draft(draft("d1", asks), "regular");
    page.server
        .insert("POST /api/report-drafts".to_owned(), queued("d2"));
    let effects = page.event(KEY, "answer", json!({"question": 0, "answer": 1}));
    assert!(sent(&effects, report_ask::DRAFTS).is_empty());
    assert_eq!(
        page.model(KEY)["draft"]["questions"][0]["answers"][1],
        json!({"text": "Closed", "chosen": true})
    );
    let effects = page.event(KEY, "answer", json!({"question": 1, "answer": 0}));
    assert_eq!(
        attributes(sent(&effects, report_ask::DRAFTS)[0])["question"],
        "Which date? Closed\nWhich currency? All"
    );
}

/// Found by the nightly's fuzzing: writing into an answer whose attributes are not an object panics.
#[test]
fn an_answer_that_is_no_draft_does_not_stop_the_core() {
    for bad in [
        json!({"data": "text"}),
        json!({"data": 7}),
        json!({"data": {"type": "report-drafts", "id": "d1", "attributes": "text"}}),
        json!({"data": {"type": "report-drafts", "id": "d1", "attributes": [1]}}),
    ] {
        open_draft(bad, "regular");
    }
}

#[test]
fn a_draft_stops_and_every_reason_says_what_to_do() {
    let mut page = open_draft(
        draft("d1", json!({"status": "running", "step": "drafting"})),
        "regular",
    );
    page.server.insert(
        "PATCH /api/report-drafts/d1".to_owned(),
        (200, draft("d1", json!({"status": "cancelled"}))),
    );
    let effects = page.event(KEY, "stop", json!({}));
    let stop = http(&effects, "PATCH")[0];
    assert_eq!(attributes(stop), &json!({"status": "cancelled"}));
    let model = page.model(KEY);
    assert_eq!(model["draft"]["status"], "cancelled");
    assert_eq!(model["draft"]["stop"], Value::Null);
    assert_eq!(model["ask"]["status"], "ready");

    let mut told = std::collections::BTreeSet::new();
    for reason in [
        "AI_OFF",
        "MODEL_UNAVAILABLE",
        "LIMIT_REACHED",
        "NOT_UNDERSTOOD",
        "TIMED_OUT",
    ] {
        let page = open_draft(
            draft("d1", json!({"status": "failed", "reason": reason})),
            "regular",
        );
        let message = page.model(KEY)["draft"]["message"].clone();
        assert_eq!(message["tone"], "danger");
        assert!(!message["text"].as_str().expect("text").contains(reason));
        told.insert(message["text"].to_string());
        assert_eq!(keys(&page), Vec::<String>::new());
    }
    assert_eq!(told.len(), 5, "each reason has its own words");
}

#[test]
fn an_outdated_draft_takes_a_question_and_a_missing_one_is_not_found() {
    let refused = |status: u16, code: &str| {
        let mut server = drafts(Value::Null);
        server.insert(
            "GET /api/report-drafts/d1".to_owned(),
            (
                status,
                json!({"errors": [{"status": status.to_string(), "code": code}]}),
            ),
        );
        open_as(
            server,
            json!({"kind": "open", "sizeClass": "regular",
                "target": {"reportPage": {"draft": "d1"}}}),
        )
    };
    let mut page = refused(409, "REPORT_RESULT_OUTDATED");
    let text = page.model(KEY)["draft"]["message"]["text"].to_string();
    assert!(text.contains("no longer shown"), "{text}");
    page.server
        .insert("POST /api/report-drafts".to_owned(), queued("d2"));
    page.event(KEY, "question", json!({"value": "Again"}));
    let effects = page.event(KEY, "ask", json!({}));
    assert!(
        sent(&effects, report_ask::DRAFTS)[0]["body"]["data"]
            .get("relationships")
            .is_none(),
        "nothing of the old one is named"
    );
    let gone = refused(404, "NOT_FOUND");
    let tree = gone.core.tree("s1").expect("the session");
    assert!(tree.to_string().contains("VIEW_NOT_FOUND"), "{tree}");
}

#[test]
fn a_draft_saves_as_private_or_into_the_report_it_changes() {
    let mut page = open_draft(draft("d1", completed()), "regular");
    page.event(KEY, "action", json!({"key": "save"}));
    let dialog = page.model(KEY)["dialog"].clone();
    assert_eq!(dialog["kind"], "save");
    assert_eq!(dialog["input"]["value"], "Sales by region");
    page.event(KEY, "input", json!({"value": "Regions"}));
    page.server.insert(
        "POST /api/reports".to_owned(),
        (
            201,
            json!({"data": {"type": "reports", "id": "rpt9", "attributes": {}}}),
        ),
    );
    let effects = page.event(KEY, "submit", json!({}));
    assert_eq!(
        attributes(sent(&effects, "/api/reports")[0]),
        &json!({"displayName": "Regions", "definition": {"schemaVersion": 1}})
    );
    let to = navigated(&effects)[0];
    assert_eq!(to["route"], "core.app.report");
    assert_eq!(to["params"], json!({"id": "rpt9"}));

    let of = |actions: &[&str]| {
        let mut answer = draft("d1", completed());
        answer["data"]["relationships"]["report"] =
            json!({"data": {"type": "reports", "id": "rpt1"}});
        let mut server = drafts(answer);
        server.insert("GET /api/reports/rpt1".to_owned(), (200, resource(actions)));
        server.insert(
            "PATCH /api/reports/rpt1".to_owned(),
            (200, resource(actions)),
        );
        open_as(
            server,
            json!({"kind": "open", "sizeClass": "regular",
                "target": {"reportPage": {"draft": "d1"}}}),
        )
    };
    let mut own = of(ALL);
    assert_eq!(keys(&own), ["saveChanges", "saveAsNew", "refresh"]);
    let effects = own.event(KEY, "action", json!({"key": "saveChanges"}));
    assert_eq!(
        attributes(http(&effects, "PATCH")[0]),
        &json!({"definition": {"schemaVersion": 1}})
    );
    assert_eq!(navigated(&effects)[0]["params"], json!({"id": "rpt1"}));
    assert_eq!(
        keys(&of(&["copy"])),
        ["save", "refresh"],
        "another's report"
    );
}

// ---- a page the host was given (R7, R8) ----

fn given(server: Server, given: &Value, read_only: bool) -> Page {
    open_as(
        server,
        json!({"kind": "open", "sizeClass": "regular", "readOnly": read_only,
            "target": {"reportPage": {"given": given}}}),
    )
}

#[test]
fn a_given_page_reads_nothing_but_its_run() {
    let page = given(
        drafts(Value::Null),
        &json!({"page": draft_page(), "definition": {"schemaVersion": 1},
            "parameters": {"stage": "won"}}),
        true,
    );
    assert!(http(&page.effects, "GET").is_empty());
    let run = sent(&page.effects, "/api/report-previews");
    assert_eq!(run.len(), 1);
    assert_eq!(attributes(run[0])["parameters"], json!({"stage": "won"}));
    let model = page.model(KEY);
    assert_eq!(model["title"], "Sales by region");
    assert_eq!(model["ask"], Value::Null);
    assert_eq!(model["summary"], Value::Null);
    assert_eq!(model["draft"], Value::Null);
    assert_eq!(keys(&page), ["refresh"]);
    assert_eq!(page.model("kn.pivot")["data"], "ready");

    let mut summary = draft_page();
    summary["summary"] = json!(true);
    let mut saved = given(server(ALL), &json!({"page": summary, "id": "rpt1"}), true);
    let run = runs(&saved.effects);
    assert_eq!(run.len(), 1);
    assert_eq!(attributes(&run[0])["mode"], "live");
    assert!(attributes(&run[0]).get("summary").is_none());
    let effects = saved.event("kn.pivot", "drill", json!({"row": "r0", "column": 0}));
    assert!(http(&effects, "POST").is_empty(), "no drill here");
}

/// The page and the definition of a builder's preview.
fn building() -> (Value, Value) {
    let mut page = draft_page();
    page["actions"] = json!([]);
    let definition = json!({"schemaVersion": 1, "datasets": [{"key": "sales"}],
        "layout": {"nodes": []}});
    (page, definition)
}

fn changed(page: &mut Page, shown: &Value, definition: &Value) -> Vec<Value> {
    page.send(
        json!({"kind": "reportDefinition", "session": "s1", "page": shown,
        "definition": definition}),
    )
}

/// Kn-dev spec p11/04 R20: a moved block runs nothing and keeps the figures.
#[test]
fn no_run_for_a_move() {
    let (mut shown, mut definition) = building();
    let mut page = given(
        drafts(Value::Null),
        &json!({"page": shown, "definition": definition}),
        false,
    );
    assert_eq!(sent(&page.effects, "/api/report-previews").len(), 1);
    let pivot = page.model("kn.pivot")["rows"].clone();
    let nodes = shown["layout"]["nodes"].as_array_mut().expect("nodes");
    nodes.reverse();
    nodes.pop();
    definition["layout"] = json!({"nodes": ["moved"]});
    let effects = changed(&mut page, &shown, &definition);
    assert!(http(&effects, "POST").is_empty(), "{effects:?}");
    assert_eq!(page.model("kn.pivot")["rows"], pivot);
    assert_eq!(page.model("kn.pivot")["data"], "ready");

    definition["datasets"] = json!([{"key": "sales", "title": "Other"}]);
    let effects = changed(&mut page, &shown, &definition);
    let run = sent(&effects, "/api/report-previews");
    assert_eq!(run.len(), 1, "the data part changed");
    assert_eq!(attributes(run[0])["definition"], definition);
}

/// Kn-dev spec p11/04 R20: the choices and the blocks' own state stay with a changed definition.
#[test]
fn definition_input_keeps_the_session() {
    let (shown, mut definition) = building();
    let mut page = given(
        drafts(Value::Null),
        &json!({"page": shown, "definition": definition, "parameters": {"stage": "won"}}),
        false,
    );
    page.event("kn.pivot", "toggle", json!({"row": "r2"}));
    let folded = page.model("kn.pivot")["rows"].clone();
    definition["datasets"][0]["title"] = json!("Other");
    let effects = changed(&mut page, &shown, &definition);
    let run = sent(&effects, "/api/report-previews");
    assert_eq!(attributes(run[0])["parameters"], json!({"stage": "won"}));
    assert_eq!(page.model("kn.pivot")["rows"], folded);

    // A page that cannot be drawn, and a session of another kind, change nothing.
    let before = page.model(KEY);
    let mut broken = shown.clone();
    broken["layout"]["nodes"][0]["type"] = json!("kn.nothing");
    assert!(http(&changed(&mut page, &broken, &definition), "POST").is_empty());
    assert_eq!(page.model(KEY), before);
    let mut saved = open(server(ALL), Value::Null, "regular");
    assert!(http(&changed(&mut saved, &shown, &definition), "POST").is_empty());
}

#[test]
fn a_result_past_the_relays_limit_says_where_to_open_it() {
    let mut server = drafts(Value::Null);
    server.insert(
        "POST /api/report-previews".to_owned(),
        (
            413,
            json!({"errors": [{"status": "413", "code": "RESULT_TOO_LARGE"}]}),
        ),
    );
    let page = given(
        server,
        &json!({"page": draft_page(), "definition": {"schemaVersion": 1}}),
        true,
    );
    let notices = page.model(KEY)["notices"].to_string();
    assert!(
        notices.contains("This report is too large to show here. Open it in Kelta."),
        "{notices}"
    );
}

// ---- what changed (R43) ----

fn drivers() -> (u16, Value) {
    let datum = |value: i64| Value::from(value.to_string());
    let row = |key: &str, value: i64, previous: i64, ratio: Value, share: Value| {
        json!({"key": {"value": key}, "value": datum(value), "previous": datum(previous),
            "delta": datum(value - previous), "deltaRatio": ratio, "share": share})
    };
    (
        200,
        json!({"data": {"type": "report-drivers", "id": "x", "attributes": {
            "ranAt": "2026-03-31T12:00:00Z", "timeZone": "Europe/Berlin", "dataset": "sales",
            "value": dataset()["values"][0], "goodDirection": "up",
            "total": {"value": datum(76), "previous": datum(40), "delta": datum(36), "deltaRatio": "0.9"},
            "dimensions": [
                {"field": "region", "column": dataset()["rowKeys"][0], "status": "ok", "more": true,
                    "values": [row("South", 41, 2, json!("19.5"), json!("1.083")),
                        row("North", 35, 38, json!("-0.079"), json!("-0.083"))]},
                {"field": "stage", "column": dataset()["columnKeys"][0], "status": "tooLarge",
                    "more": false, "values": []}]}}}),
    )
}

#[test]
fn what_changed_opens_from_a_figure() {
    let mut page = page();
    page.server.insert(
        "POST /api/report-drills".to_owned(),
        (200, super::tests::drilled(json!(10))),
    );
    page.server
        .insert("POST /api/report-drivers".to_owned(), drivers());
    page.event("kn.pivot", "drill", json!({"row": "r0", "column": 0}));
    let changed = page.model(KEY)["drill"]["changed"].clone();
    assert_eq!(changed["status"], "idle");
    assert_eq!(changed["title"], "What changed");
    let effects = page.event(KEY, "explain", json!({}));
    let asked = sent(&effects, "/api/report-drivers")[0];
    assert_eq!(attributes(asked)["row"], dataset()["rows"][0]);
    assert_eq!(attributes(asked)["value"], "amount");
    let changed = page.model(KEY)["drill"]["changed"].clone();
    assert_eq!(changed["status"], "ready");
    let rows = changed["rows"].as_array().expect("rows");
    assert_eq!(
        (&rows[0]["label"], &rows[0]["bar"]),
        (&json!("South"), &json!(100))
    );
    assert_eq!(
        (&rows[1]["bar"], &rows[1]["tone"]),
        (&json!(8), &json!("negative"))
    );
    assert!(rows[0]["delta"].as_str().expect("text").starts_with('+'));
    assert!(rows[0]["share"].is_string());
    assert_eq!(
        changed["choice"]["options"].as_array().map(Vec::len),
        Some(2)
    );
    assert_eq!(changed["note"], "Only the largest changes are shown.");
    page.event(KEY, "explainBy", json!({"value": "stage"}));
    let changed = page.model(KEY)["drill"]["changed"].clone();
    assert_eq!(changed["choice"]["value"], "stage");
    assert_eq!(changed["rows"], json!([]));
    assert!(
        changed["note"]
            .as_str()
            .expect("why")
            .contains("too many groups")
    );
}

/// A figure with no earlier one beside it has no change to explain.
#[test]
fn what_changed_needs_an_earlier_figure() {
    let mut page = page();
    let mut alone = dataset();
    alone["cells"][0][0] = json!([{"value": 10}]);
    page.server.insert(
        "POST /api/report-runs".to_owned(),
        crate::models::report_harness::ran(vec![alone]),
    );
    page.event(KEY, "action", json!({"key": "refresh"}));
    page.event("kn.pivot", "drill", json!({"row": "r0", "column": 0}));
    assert_eq!(page.model(KEY)["drill"]["changed"], Value::Null);
    page.event(KEY, "close", json!({}));
    page.event("kn.pivot", "drill", json!({"row": "r0", "column": 1}));
    assert_eq!(page.model(KEY)["drill"]["changed"]["status"], "idle");
}

#[test]
fn a_moved_figure_with_no_field_left_never_says_nothing_changed() {
    let mut page = page();
    page.server.insert(
        "POST /api/report-drills".to_owned(),
        (200, super::tests::drilled(json!(10))),
    );
    let (status, mut answer) = drivers();
    answer["data"]["attributes"]["dimensions"] = json!([]);
    page.server
        .insert("POST /api/report-drivers".to_owned(), (status, answer));
    page.event("kn.pivot", "drill", json!({"row": "r0", "column": 0}));
    page.event(KEY, "explain", json!({}));
    let changed = page.model(KEY)["drill"]["changed"].clone();
    assert_eq!(
        changed["note"],
        "There is no other field to split this figure by."
    );
}

// ---- fixtures (see `report_page_tests.rs`) ----

#[test]
fn report_ai_fixtures() {
    if std::env::var("KN_WRITE_REPORT_FIXTURES").as_deref() != Ok("1") {
        return;
    }
    let mut one = page();
    one.server
        .insert("GET /api/report-summaries/sum1".to_owned(), written());
    fire(&mut one, 1000);
    one.server
        .insert("POST /api/report-runs".to_owned(), ran(vec![dataset()]));
    choose(&mut one, "won");
    fire(&mut one, 300);
    one.server.insert(
        "POST /api/report-drills".to_owned(),
        (200, super::tests::drilled(json!(10))),
    );
    one.server
        .insert("POST /api/report-drivers".to_owned(), drivers());
    one.event("kn.pivot", "drill", json!({"row": "r0", "column": 0}));
    one.event(KEY, "explain", json!({}));
    record(
        "kn.report-page.summary",
        "The summary of a report's figures and what changed (kn-dev spec p11/03 R30, R36, R43): it is written after the figures are shown, a changed parameter offers another, and a figure's change is split by its groups.",
        &one,
    );

    let mut two = open_draft(
        draft("d1", json!({"status": "running", "step": "drafting"})),
        "regular",
    );
    two.server.insert(
        "GET /api/report-drafts/d1".to_owned(),
        (200, draft("d1", completed())),
    );
    fire(&mut two, 1000);
    two.event(KEY, "change", json!({"dataset": 0, "row": 1}));
    two.event(KEY, "action", json!({"key": "save"}));
    record(
        "kn.report-page.draft",
        "A draft report's page (kn-dev spec p11/03 R41): it says what it is doing, opens the report in place beside the conversation, puts a phrase into the input and asks for a title before it saves.",
        &two,
    );

    let asks = json!({"status": "needsAnswer", "questions": [
        {"question": "Which date?", "answers": ["Created", "Closed"]},
        {"question": "Which currency?", "answers": ["All", "Own"]}]});
    let mut three = open_draft(draft("d1", asks), "compact");
    three.event(KEY, "answer", json!({"question": 0, "answer": 1}));
    record(
        "kn.report-page.draft-questions",
        "A draft that needs an answer, in a compact size (kn-dev spec p11/03 R20, R41): the model's questions as buttons, one of them answered, and no report yet.",
        &three,
    );

    let mut four = library(options(true, true));
    four.event(report_ask::KEY, "ask", json!({}));
    record(
        "kn.report-ask",
        "The library's question (kn-dev spec p11/03 R40, R42): what the model sees, an empty question refused, and the hint of the empty list in the view's state.",
        &four,
    );
}
