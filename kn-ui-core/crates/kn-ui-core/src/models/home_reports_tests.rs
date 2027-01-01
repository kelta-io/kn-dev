//! A person's own reports on Home (kn-dev spec p11/07 R9, R10).

use serde_json::{Value, json};

use crate::UiCore;
use crate::models::entry_harness::{Page, Server, http};
use crate::models::report_harness::{
    ALL, catalog, context, fire, manifest as report_manifest, open_as, server as report_server,
};
use crate::models::report_page::tests::record;

const VALUES: &str = "GET /api/me/setting-values";
const REPORTS: &str = "GET /api/reports";
const PATCH: &str = "PATCH /api/me/setting-values/s1";

fn stored(entries: &[Value]) -> (u16, Value) {
    (
        200,
        json!({"data": [{"type": "setting-values", "id": "s1",
            "attributes": {"key": "ui.home.reports", "value": entries}}]}),
    )
}

fn entry(id: &str, parameters: Value) -> Value {
    json!({"report": id, "parameters": parameters})
}

fn server(entries: &[Value], titles: &[(&str, &str)]) -> Server {
    let rows: Vec<Value> = titles
        .iter()
        .map(|(id, title)| {
            json!({"type": "reports", "id": id,
                "attributes": {"displayName": title, "ownerName": "Ada", "visibility": "private"}})
        })
        .collect();
    Server::from([
        (VALUES.to_owned(), stored(entries)),
        (REPORTS.to_owned(), (200, json!({"data": rows}))),
        (PATCH.to_owned(), (200, json!({"data": {}}))),
    ])
}

fn open_with(server: Server, max: Option<u64>, area: &str) -> Page {
    let mut manifest = report_manifest();
    if let Some(max) = max {
        manifest["settings"]["ui.home.max-reports"] = json!(max);
    }
    let mut page = Page {
        core: UiCore::new(&catalog(), manifest, context()),
        server,
        effects: Vec::new(),
        inputs: Vec::new(),
    };
    page.send(json!({"kind": "open", "sizeClass": "regular", "target": {
        "definition": {"schemaVersion": 1, "sources": {}, "state": {}, "actions": {}, "nodes": [
            {"id": "home", "kind": "component", "type": super::KEY, "componentVersion": "1.0.0",
                "props": {}, "slots": {}, "events": {}}]},
        "name": "core.home", "area": area}}));
    page
}

fn open(server: Server) -> Page {
    open_with(server, None, "app")
}

fn cards(page: &Page) -> Vec<Value> {
    page.model(super::KEY)["cards"]
        .as_array()
        .cloned()
        .unwrap_or_default()
}

fn titles(page: &Page) -> Vec<String> {
    cards(page)
        .iter()
        .map(|card| card["title"].as_str().unwrap_or_default().to_owned())
        .collect()
}

fn menu(page: &Page, at: usize) -> Vec<String> {
    cards(page)[at]["menu"]
        .as_array()
        .expect("menu")
        .iter()
        .map(|item| item["key"].as_str().unwrap_or_default().to_owned())
        .collect()
}

fn press(page: &mut Page, at: usize, action: &str) -> Vec<Value> {
    let key = cards(page)[at]["key"].clone();
    page.event(super::KEY, "menu", json!({"key": key, "action": action}))
}

fn written(effects: &[Value]) -> Value {
    http(effects, "PATCH")[0]["body"]["data"]["attributes"]["value"].clone()
}

#[test]
fn cards_and_their_titles_in_one_read() {
    let page = open(server(
        &[
            entry(
                "a",
                json!({"stage": "won", "period": {"preset": "this-month"}}),
            ),
            entry("b", json!({})),
            entry("a", json!({})),
            entry("a", json!({})),
            json!({"malformed": true}),
        ],
        &[("a", "Aging"), ("b", "Bookings")],
    ));
    let reads = http(&page.effects, "GET");
    assert_eq!(reads.len(), 2, "the setting and the titles");
    assert!(
        reads[1]["query"]
            .as_array()
            .expect("query")
            .contains(&json!(["filter[id][in]", "a,b"]))
    );
    assert_eq!(titles(&page), ["Aging", "Bookings", "Aging"]);
    let first = &cards(&page)[0];
    assert_eq!(
        first["target"]["reportPage"]["embed"],
        json!({"id": "a", "compact": true, "maxAgeSeconds": 900,
            "parameters": {"stage": "won", "period": {"preset": "this-month"}}})
    );
    assert_eq!(
        first["menu"][0]["link"],
        json!({"route": "core.app.report", "params": {"id": "a"},
            "query": {"p.period": "this-month", "p.stage": "won"}})
    );
    assert_eq!(menu(&page, 0), ["open", "refresh", "moveDown", "remove"]);
    assert_eq!(
        menu(&page, 1),
        ["open", "refresh", "moveUp", "moveDown", "remove"]
    );
    assert_eq!(menu(&page, 2), ["open", "refresh", "moveUp", "remove"]);
}

#[test]
fn without_any_only_the_button() {
    let page = open(server(&[], &[]));
    assert_eq!(http(&page.effects, "GET").len(), 1, "one request more");
    let model = page.model(super::KEY);
    assert_eq!(model["cards"], json!([]));
    assert_eq!(
        model["add"],
        json!({"label": "Add a report", "disabled": null})
    );
}

#[test]
fn move_remove_and_what_another_tab_stored() {
    let (a, b, c) = (
        entry("a", json!({})),
        entry("b", json!({})),
        entry("c", json!({})),
    );
    let names = [("a", "Aging"), ("b", "Bookings"), ("c", "Calls")];
    let mut page = open(server(&[a.clone(), b.clone()], &names));
    // Another tab added one meanwhile: it stays.
    page.server.insert(
        VALUES.to_owned(),
        stored(&[a.clone(), b.clone(), c.clone()]),
    );
    let effects = press(&mut page, 1, "moveUp");
    assert_eq!(titles(&page), ["Bookings", "Aging"]);
    assert_eq!(page.model(super::KEY)["said"], "Bookings is now 1 of 2.");
    assert_eq!(written(&effects), json!([b, a, c]));
    assert!(press(&mut page, 0, "moveUp").is_empty());

    let effects = press(&mut page, 1, "remove");
    assert_eq!(titles(&page), ["Bookings"]);
    assert_eq!(page.model(super::KEY)["said"], "Aging was removed.");
    assert_eq!(written(&effects), json!([b, c]));
}

#[test]
fn changes_wait_for_the_write_before() {
    let (a, b, c) = (
        entry("a", json!({})),
        entry("b", json!({})),
        entry("c", json!({})),
    );
    let mut all = server(
        &[a.clone(), b.clone(), c.clone()],
        &[("a", "A"), ("b", "B"), ("c", "C")],
    );
    all.remove(PATCH);
    let mut page = open(all);
    let first = press(&mut page, 0, "remove");
    assert!(press(&mut page, 1, "moveUp").is_empty());
    assert_eq!(titles(&page), ["C", "B"]);
    page.server
        .insert(VALUES.to_owned(), stored(&[b.clone(), c.clone()]));
    let id = http(&first, "PATCH")[0]["id"].clone();
    let next = page.answer(&id, 200, json!({"data": {}}));
    assert_eq!(written(&next), json!([c, b]));
}

#[test]
fn a_full_home_says_so_when_another_window_filled_it() {
    let many: Vec<Value> = (0..6)
        .map(|at| entry(&format!("r{at}"), json!({})))
        .collect();
    let rows: Vec<(String, String)> = (0..6)
        .map(|at| (format!("r{at}"), format!("R{at}")))
        .collect();
    let mut rows: Vec<(&str, &str)> = rows
        .iter()
        .map(|(id, title)| (id.as_str(), title.as_str()))
        .collect();
    rows.push(("c", "Calls"));
    let mut page = open(server(&many[..5], &rows));
    page.event(super::KEY, "add", json!({}));
    // The sixth came from elsewhere.
    page.server.insert(VALUES.to_owned(), stored(&many));
    let effects = page.event(super::KEY, "choose", json!({"key": "c"}));
    assert_eq!(written(&effects), Value::Array(many));
    assert_eq!(titles(&page), ["R0", "R1", "R2", "R3", "R4", "R5"]);
    let model = page.model(super::KEY);
    assert!(
        model["problem"].as_str().expect("words").contains('6'),
        "{model}"
    );
    assert_eq!(model["said"], "");
}

#[test]
fn a_failed_write_shows_what_is_stored() {
    let mut all = server(&[entry("a", json!({}))], &[("a", "Aging")]);
    all.insert(PATCH.to_owned(), (500, json!({})));
    let mut page = open(all);
    press(&mut page, 0, "remove");
    assert_eq!(titles(&page), ["Aging"]);
    let model = page.model(super::KEY);
    assert_eq!(model["problem"], "That wasn't saved. Try again.");
    assert_eq!(model["said"], "");
}

#[test]
fn no_longer_available() {
    let page = open(server(
        &[entry("a", json!({})), entry("gone", json!({}))],
        &[("a", "Aging")],
    ));
    let card = &cards(&page)[1];
    assert_eq!(card["gone"], true);
    assert_eq!(card["title"], "This report is no longer available to you");
    assert_eq!(card["target"], Value::Null);
    assert_eq!(menu(&page, 1), ["remove"]);
}

#[test]
fn six_at_most() {
    let entries: Vec<Value> = (0..8)
        .map(|at| entry(&format!("r{at}"), json!({})))
        .collect();
    let mut page = open(server(&entries, &[]));
    assert_eq!(cards(&page).len(), 6);
    let add = page.model(super::KEY)["add"]["disabled"].clone();
    assert!(add.as_str().expect("a reason").contains('6'), "{add}");
    page.event(super::KEY, "add", json!({}));
    assert_eq!(page.model(super::KEY)["picker"], Value::Null);

    let page = open_with(server(&entries, &[]), Some(2), "app");
    assert_eq!(cards(&page).len(), 2);
}

#[test]
fn add_from_the_list() {
    let mut page = open(server(
        &[entry("a", json!({})), entry("b", json!({"stage": "won"}))],
        &[("a", "Aging"), ("b", "Bookings")],
    ));
    page.event(super::KEY, "add", json!({}));
    // The one that is there with the same values is not offered again.
    let picker = page.model(super::KEY)["picker"].clone();
    assert_eq!(
        picker["items"],
        json!([{"key": "b", "label": "Bookings", "owner": "Ada"}])
    );
    page.event(super::KEY, "search", json!({"text": " book "}));
    let effects = fire(&mut page, 300);
    assert!(
        http(&effects, "GET")[0]["query"]
            .as_array()
            .expect("query")
            .contains(&json!(["filter[displayName][icontains]", "book"]))
    );
    let effects = page.event(super::KEY, "choose", json!({"key": "b"}));
    assert_eq!(written(&effects).as_array().map(Vec::len), Some(3));
    let model = page.model(super::KEY);
    assert_eq!(model["picker"], Value::Null);
    assert_eq!(model["said"], "Bookings was added.");
    assert_eq!(titles(&page), ["Aging", "Bookings", "Bookings"]);
}

#[test]
fn refresh_asks_for_figures_of_now() {
    let mut page = open(server(&[entry("a", json!({}))], &[("a", "Aging")]));
    assert!(press(&mut page, 0, "refresh").is_empty());
    let card = &cards(&page)[0];
    assert_eq!(card["generation"], 1);
    assert!(card["target"]["reportPage"]["embed"]["maxAgeSeconds"].is_null());
}

#[test]
fn hidden_where_it_cannot_be_read() {
    for status in [403, 404] {
        let refused = Server::from([(VALUES.to_owned(), (status, json!({})))]);
        assert_eq!(open(refused).model(super::KEY)["status"], "hidden");
    }
    let broken = Server::from([(VALUES.to_owned(), (500, json!({})))]);
    let mut page = open(broken);
    assert_eq!(page.model(super::KEY)["status"], "error");
    page.server = server(&[entry("a", json!({}))], &[("a", "Aging")]);
    page.event(super::KEY, "$retry", json!({}));
    assert_eq!(titles(&page), ["Aging"]);
}

#[test]
fn a_report_page_adds_itself_with_its_values() {
    let add = |entries: &[Value]| {
        let mut all = report_server(ALL);
        all.extend(server(entries, &[]));
        let mut page = open_as(
            all,
            json!({"kind": "open", "target": {"reportPage": {"id": "rpt1"}, "query": {"p.stage": "won"}}}),
        );
        let model = page.model(crate::models::report_page::KEY);
        let action = model["actions"]
            .as_array()
            .expect("actions")
            .iter()
            .find(|action| action["key"] == "addToHome")
            .cloned()
            .expect("the action");
        assert_eq!(action["place"], "menu");
        let effects = page.event(
            crate::models::report_page::KEY,
            "action",
            json!({"key": "addToHome"}),
        );
        let notices = page.model(crate::models::report_page::KEY)["notices"].clone();
        (effects, notices[0]["text"].clone())
    };
    let own = entry("rpt1", json!({"stage": "won"}));
    let (effects, said) = add(&[entry("rpt1", json!({}))]);
    assert_eq!(written(&effects), json!([entry("rpt1", json!({})), own]));
    assert_eq!(said, "Added to your Home.");

    let (effects, said) = add(std::slice::from_ref(&own));
    assert!(http(&effects, "PATCH").is_empty());
    assert_eq!(
        said,
        "Your Home has this report with these choices already."
    );

    let full: Vec<Value> = (0..6)
        .map(|at| entry(&format!("r{at}"), json!({})))
        .collect();
    let (effects, said) = add(&full);
    assert!(http(&effects, "PATCH").is_empty());
    assert!(said.as_str().expect("words").contains('6'), "{said}");
}

/// Writes the fixture's inputs; see `report_page_tests.rs`.
#[test]
fn home_report_fixtures() {
    if std::env::var("KN_WRITE_REPORT_FIXTURES").as_deref() != Ok("1") {
        return;
    }
    let mut page = open(server(
        &[
            entry("rpt1", json!({"stage": "won"})),
            entry("gone", json!({})),
            entry("b", json!({})),
        ],
        &[("rpt1", "Aging"), ("b", "Bookings"), ("c", "Calls")],
    ));
    press(&mut page, 2, "moveUp");
    press(&mut page, 0, "refresh");
    page.event(super::KEY, "add", json!({}));
    page.event(super::KEY, "choose", json!({"key": "c"}));
    press(&mut page, 2, "remove");
    record(
        "kn.home-reports",
        "A person's reports on Home (kn-dev spec p11/07 R9, R10): three entries, one no longer open to them; one is moved up, one refreshed, one added from the list and the gone one removed.",
        &page,
    );
}
