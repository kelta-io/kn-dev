use serde_json::{Value, json};

use crate::models::entry_harness::{Page, http};
use crate::models::report_harness::{ALL, fire, open_saving, resource, saving, server};
use crate::models::report_page::{KEY, tests::record_in};

const LIBRARY: &str = "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet";

const CAPABILITIES: &[&str] = &["save-files"];
const PERMISSIONS: &[&str] = &["EXPORT_REPORTS"];

fn file(status: &str, more: Value) -> Value {
    let mut attributes = json!({"status": status, "format": "pdf", "emailMe": false, "mailed": false,
        "createdAt": "2026-03-31T12:00:00Z", "expiresAt": "2026-04-01T12:00:00Z"});
    for (name, value) in more.as_object().into_iter().flatten() {
        attributes[name] = value.clone();
    }
    json!({"data": {"type": "report-files", "id": "f1", "attributes": attributes,
        "relationships": {"report": {"data": {"type": "reports", "id": "rpt1"}}}}})
}

/// A page whose files answer `made` when asked for and `looked` when looked at.
fn page(made: (u16, Value), looked: (u16, Value), query: Value) -> Page {
    let mut server = server(ALL);
    server.insert("POST /api/report-files".to_owned(), made);
    server.insert("GET /api/report-files/f1".to_owned(), looked.clone());
    server.insert("PATCH /api/report-files/f1".to_owned(), looked);
    server.insert("DELETE /api/report-files/f1".to_owned(), (204, Value::Null));
    open_saving(server, query, CAPABILITIES, PERMISSIONS)
}

fn queued() -> (u16, Value) {
    (202, file("queued", json!({})))
}

fn said(page: &Page) -> Value {
    page.model(KEY)["notices"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|notice| notice["key"] == "file")
        .cloned()
        .unwrap_or(Value::Null)
}

fn sent(effects: &[Value], method: &str) -> Vec<Value> {
    http(effects, method)
        .into_iter()
        .filter(|effect| {
            effect["path"]
                .as_str()
                .is_some_and(|path| path.starts_with("/api/report-files"))
        })
        .cloned()
        .collect()
}

fn attributes(effect: &Value) -> &Value {
    &effect["body"]["data"]["attributes"]
}

fn saves(effects: &[Value]) -> Vec<Value> {
    effects
        .iter()
        .filter(|effect| effect["kind"] == "files.save")
        .cloned()
        .collect()
}

fn answer(page: &mut Page, effect: &Value, result: Value) {
    page.send(json!({"kind": "answer", "id": effect["id"], "result": result}));
}

fn choose(page: &mut Page, key: &str) -> Vec<Value> {
    page.event(KEY, "download", json!({"key": key}))
}

fn press(page: &mut Page) -> Vec<Value> {
    page.event(KEY, "notice", json!({"key": "file"}))
}

fn keys(page: &Page) -> Vec<String> {
    page.model(KEY)["download"]["items"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|item| item["key"].as_str().map(str::to_owned))
        .collect()
}

/// Kn-dev spec p11/05 R18, R27: what the menu holds, by permission, host and data set.
#[test]
fn the_menu_is_the_readers() {
    let open = |capabilities: &[&str], permissions: &[&str], more: Option<Value>| {
        let mut server = server(ALL);
        let mut resource = resource(ALL);
        if let Some(more) = more {
            resource["data"]["attributes"]["page"]["datasets"]
                .as_array_mut()
                .unwrap()
                .extend(more.as_array().unwrap().iter().cloned());
        }
        server.insert("GET /api/reports/rpt1".to_owned(), (200, resource));
        open_saving(server, json!({}), capabilities, permissions)
    };
    let one = open(&["save-files"], &["EXPORT_REPORTS"], None);
    assert_eq!(keys(&one), ["pdf", "xlsx", "csv", "email"]);
    let labels: Vec<Value> = one.model(KEY)["download"]["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item["label"].clone())
        .collect();
    assert_eq!(labels, ["PDF", "Excel", "CSV", "Email it to me (PDF)"]);
    let email = |page: &Page| page.model(KEY)["actions"].to_string().contains("\"email\"");
    assert!(!email(&one), "the menu has it");
    // No permission: nothing, and no event of its own does it.
    let mut none = open(&["save-files"], &[], None);
    assert_eq!(none.model(KEY)["download"], Value::Null);
    assert!(sent(&choose(&mut none, "pdf"), "POST").is_empty());
    // A host that cannot save a file has the mail alone.
    let mut phone = open(&[], &["EXPORT_REPORTS"], None);
    assert_eq!(phone.model(KEY)["download"], Value::Null);
    assert!(email(&phone));
    assert!(sent(&choose(&mut phone, "pdf"), "POST").is_empty());
    let asked = phone.event(KEY, "action", json!({"key": "email"}));
    assert_eq!(attributes(&sent(&asked, "POST")[0])["emailMe"], true);
    // Several data sets: a CSV each, off where records need their own permission.
    let more = json!([
        {"key": "deals", "title": "Deals", "kind": "records", "status": "ok", "source": "b", "drill": false},
        {"key": "pay", "title": "Pay", "kind": "groups", "status": "noAccess", "source": "c", "drill": false}]);
    let several = open(&["save-files"], &["EXPORT_REPORTS"], Some(more.clone()));
    assert_eq!(
        keys(&several),
        ["pdf", "xlsx", "csv:sales", "csv:deals", "email"]
    );
    let items = several.model(KEY)["download"]["items"].clone();
    assert_eq!(items[2]["label"], "CSV: Sales");
    assert_eq!(
        items[3]["disabled"]["reason"],
        "This lists records. You need permission to export records."
    );
    let both = open(
        &["save-files"],
        &["EXPORT_REPORTS", "EXPORT_RECORDS"],
        Some(more),
    );
    assert!(
        both.model(KEY)["download"]["items"][3]
            .get("disabled")
            .is_none()
    );
}

/// R27: the file is of the values now chosen, and the host saves it once it is there.
#[test]
fn a_file_is_made_and_saved() {
    let done = (
        200,
        file("completed", json!({"name": "Sales.xlsx", "bytes": 9})),
    );
    let mut page = page(queued(), done, json!({"p.stage": "won"}));
    let asked = sent(&choose(&mut page, "xlsx"), "POST");
    assert_eq!(asked.len(), 1);
    assert_eq!(
        attributes(&asked[0]),
        &json!({"format": "xlsx", "timeZone": "Europe/Berlin", "parameters": {"stage": "won"}})
    );
    assert_eq!(
        asked[0]["body"]["data"]["relationships"]["report"]["data"]["id"],
        "rpt1"
    );
    assert_eq!(said(&page)["text"], "Making your file…");
    assert_eq!(said(&page)["action"], "Stop");
    let looked = fire(&mut page, 1000);
    let saves = saves(&looked);
    assert_eq!(saves.len(), 1, "{looked:?}");
    assert_eq!(saves[0]["path"], "/api/report-files/f1/content");
    assert_eq!(saves[0]["accept"], LIBRARY);
    assert_eq!(said(&page)["text"], "Downloading…");
    answer(&mut page, &saves[0], json!({"status": 200, "headers": {}}));
    assert_eq!(said(&page)["text"], "Your file was downloaded.");
    // A connection that broke loses nothing: the button saves the same file again.
    choose(&mut page, "csv:sales");
    let looked = fire(&mut page, 1000);
    let save = self::saves(&looked).remove(0);
    assert_eq!(save["accept"], "text/csv");
    answer(&mut page, &save, json!({"failure": "network"}));
    assert_eq!(said(&page)["action"], "Download");
    assert_eq!(self::saves(&press(&mut page)).len(), 1);
}

/// R27: ten seconds are enough to wait: it is mailed, unless the reader takes that back.
#[test]
fn a_slow_file_is_mailed() {
    let running = (200, file("running", json!({})));
    let mut page = page(queued(), running, json!({}));
    choose(&mut page, "pdf");
    let slow = sent(&fire(&mut page, 10_000), "PATCH");
    assert_eq!(attributes(&slow[0]), &json!({"emailMe": true}));
    assert_eq!(said(&page)["text"], "Still working. We'll email it to you.");
    assert_eq!(said(&page)["action"], "Wait here instead");
    let back = sent(&press(&mut page), "PATCH");
    assert_eq!(attributes(&back[0]), &json!({"emailMe": false}));
    assert_eq!(said(&page)["text"], "Making your file…");
    // Stopped: core stops too.
    assert_eq!(sent(&press(&mut page), "DELETE").len(), 1);
    assert_eq!(said(&page), Value::Null);

    choose(&mut page, "pdf");
    fire(&mut page, 10_000);
    let done = (200, file("completed", json!({"name": "Sales.pdf"})));
    page.server
        .insert("GET /api/report-files/f1".to_owned(), done);
    let looked = fire(&mut page, 1000);
    assert!(saves(&looked).is_empty(), "it goes by mail");
    assert_eq!(said(&page)["text"], "We're sending it to your email.");
    assert_eq!(said(&page)["action"], "Download");
    assert_eq!(saves(&press(&mut page)).len(), 1);
}

/// An answer that names no file is as good as none: the page looks again, and mails it in time.
#[test]
fn an_unreadable_answer_is_asked_for_again() {
    let mut page = page(queued(), (200, json!("cut sh")), json!({}));
    choose(&mut page, "pdf");
    assert_eq!(sent(&fire(&mut page, 1000), "GET").len(), 1);
    assert_eq!(sent(&fire(&mut page, 5000), "GET").len(), 1);
    assert_eq!(sent(&fire(&mut page, 10_000), "PATCH").len(), 1);
}

/// R26: "Email it to me" keeps nobody waiting.
#[test]
fn mailed_at_once() {
    let mut page = page(queued(), queued(), json!({}));
    let asked = sent(&choose(&mut page, "email"), "POST");
    assert_eq!(
        attributes(&asked[0]),
        &json!({"format": "pdf", "timeZone": "Europe/Berlin", "emailMe": true})
    );
    assert_eq!(
        said(&page)["text"],
        "Making the PDF. We'll email it to you."
    );
}

/// R8, R9, R16 to R18: why there is no file, in words the reader can act on.
#[test]
fn a_refusal_says_why() {
    for (status, code, text) in [
        (
            403,
            "REPORT_RECORDS_NOT_EXPORTABLE",
            "This lists records. You need permission to export records.",
        ),
        (
            429,
            "REPORT_FILE_LIMIT",
            "You made as many files as you may for now. Try again later.",
        ),
        (
            409,
            "REPORT_FILE_STORAGE_FULL",
            "This workspace keeps as many files as it may. Try again later.",
        ),
        (503, "X", "The file couldn't be made. Try again."),
    ] {
        let refused = (
            status,
            json!({"errors": [{"code": code, "detail": "secret"}]}),
        );
        let mut page = page(refused, queued(), json!({}));
        choose(&mut page, "pdf");
        assert_eq!(
            (&said(&page)["text"], &said(&page)["tone"]),
            (&json!(text), &json!("danger"))
        );
    }
    for (problem, text) in [
        (
            json!({"code": "REPORT_FILE_TOO_LARGE", "of": "pages", "limit": 100}),
            "It has more than 100 pages. Choose a shorter period, or download Excel.",
        ),
        (
            json!({"code": "REPORT_FILE_TOO_LARGE", "of": "content"}),
            "A table in it is too large for a PDF. Download Excel, or choose a shorter period.",
        ),
        (
            json!({"code": "REPORT_FILE_NOT_ALLOWED"}),
            "What you can open changed, so the file wasn't made.",
        ),
    ] {
        let failed = (200, file("failed", json!({"problem": problem})));
        let mut page = page(queued(), failed, json!({}));
        choose(&mut page, "pdf");
        fire(&mut page, 1000);
        assert_eq!(said(&page)["text"], text);
    }
}

/// R26: a mail's link opens the report with its file, which a press saves.
#[test]
fn a_link_names_its_file() {
    let link = json!({"file": "f1"});
    let done = (
        200,
        file("completed", json!({"name": "Sales 2026-03-31.pdf"})),
    );
    let mut there = page(queued(), done, link.clone());
    assert_eq!(said(&there)["text"], "Sales 2026-03-31.pdf is ready.");
    assert!(saves(&there.effects).is_empty(), "no page saves by itself");
    assert_eq!(saves(&press(&mut there))[0]["accept"], "application/pdf");
    // Still being made, and nobody asked for it by mail: it is offered once it is there.
    let running = (200, file("running", json!({})));
    let mut early = page(queued(), running, link.clone());
    assert_eq!(said(&early)["text"], "Making your file…");
    let done = (200, file("completed", json!({"name": "Sales.pdf"})));
    early
        .server
        .insert("GET /api/report-files/f1".to_owned(), done);
    assert!(saves(&fire(&mut early, 1000)).is_empty());
    assert_eq!(said(&early)["text"], "Sales.pdf is ready.");
    for (status, code, text) in [
        (
            404,
            "NOT_FOUND",
            "This file is no longer kept. Download the report again.",
        ),
        (
            409,
            "REPORT_RESULT_OUTDATED",
            "What you can open, or the report, changed since this file was made. Download it again.",
        ),
    ] {
        let gone = (status, json!({"errors": [{"code": code}]}));
        let page = page(queued(), gone, link.clone());
        assert_eq!(said(&page)["text"], text);
    }
}

/// Run with `KN_WRITE_REPORT_FIXTURES=1`, as `report_page_tests.rs`'s.
#[test]
fn download_fixture() {
    if std::env::var("KN_WRITE_REPORT_FIXTURES").as_deref() != Ok("1") {
        return;
    }
    let running = (200, file("running", json!({})));
    let mut page = page(queued(), running, json!({}));
    choose(&mut page, "pdf");
    fire(&mut page, 10_000);
    let done = (200, file("completed", json!({"name": "Sales.pdf"})));
    page.server
        .insert("GET /api/report-files/f1".to_owned(), done);
    fire(&mut page, 1000);
    record_in(
        "kn.report-page.download",
        "The Download menu (kn-dev spec p11/05 R27): a PDF that takes more than ten seconds is mailed instead, and can still be downloaded.",
        &page,
        saving(CAPABILITIES, PERMISSIONS),
    );
}
