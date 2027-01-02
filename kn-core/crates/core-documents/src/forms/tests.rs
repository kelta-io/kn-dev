#![allow(clippy::unwrap_used)]

use core_model::SystemCollectionRegistry;
use jiff::tz::TimeZone;
use serde_json::json;

use super::content::{Content, Frozen, Signed, blank_items, frozen_items, preview_items, write_body};
use super::pattern::Pattern;
use super::values::{self, Filled, Found, Snapshot, Source, reasons};
use super::*;

/// People, their user and their salary; employments of a person; elections, which a form writes.
fn model() -> Model {
    let registry: SystemCollectionRegistry = crate::templates::tests::registry();
    let user = |spec| crate::templates::tests::user(&registry, spec);
    let people = user(json!({
        "name": "people", "displayName": "People", "table": "people", "kind": "data", "displayField": "name",
        "fields": [
            {"name": "name", "type": "STRING"},
            {"name": "born", "type": "DATE"},
            {"name": "bio", "type": "RICH_TEXT"},
            {"name": "taxNumber", "type": "STRING", "encrypted": true},
            {"name": "taxLabel", "type": "FORMULA", "formula": {"expression": "UPPER(taxNumber)", "returnType": "TEXT"}},
            {"name": "note", "type": "STRING", "classification": "secret"},
            {"name": "pin", "type": "STRING", "classification": "secret", "serverOnly": true},
            {"name": "user", "type": "LOOKUP", "reference": {"collection": "users"}}
        ]
    }));
    let employment = user(json!({
        "name": "employment", "displayName": "Employment", "table": "employment", "kind": "data",
        "fields": [
            {"name": "title", "type": "STRING"},
            {"name": "hours", "type": "INTEGER"},
            {"name": "startsAt", "type": "DATETIME"},
            {"name": "startsOn", "type": "DATE"},
            {"name": "remote", "type": "BOOLEAN"},
            {"name": "pay", "type": "MONEY", "money": {"currency": {"mode": "fixed", "code": "EUR"}}},
            {"name": "person", "type": "LOOKUP", "reference": {"collection": "people"}}
        ]
    }));
    let elections = user(json!({
        "name": "elections", "displayName": "Elections", "table": "elections", "kind": "data", "flowAccess": "write",
        "fields": [
            {"name": "employment", "type": "LOOKUP", "required": true, "reference": {"collection": "employment"}},
            {"name": "status", "type": "STRING"},
            {"name": "extra", "type": "MONEY", "money": {"currency": {"mode": "fixed", "code": "EUR"}}},
            {"name": "exempt", "type": "BOOLEAN"},
            {"name": "count", "type": "INTEGER"},
            {"name": "signedAt", "type": "DATETIME"},
            {"name": "form", "type": "STRING"},
            {"name": "taxNumber", "type": "STRING", "encrypted": true},
            {"name": "label", "type": "FORMULA", "formula": {"expression": "UPPER(status)", "returnType": "TEXT"}}
        ]
    }));
    let locked = user(json!({
        "name": "closed", "displayName": "Closed", "table": "closed", "kind": "data", "flowAccess": "read",
        "fields": [{"name": "status", "type": "STRING"}]
    }));
    Model::new(&registry, vec![people, employment, elections, locked])
}

const PAGES: [(f64, f64); 2] = [(612.0, 792.0), (612.0, 792.0)];

fn place() -> Value {
    json!({"page": 1, "x": 10, "y": 10, "width": 100, "height": 14})
}

fn text(name: &str) -> Value {
    json!({"name": name, "label": name, "type": "text", "place": place()})
}

fn with(mut base: Value, more: Value) -> Value {
    for (name, value) in more.as_object().unwrap() {
        base[name] = value.clone();
    }
    base
}

fn template(fields: Value) -> Map<String, Value> {
    json!({
        "key": "election", "label": "Election", "collection": "employment", "signer": "person.user",
        "source": "AAAA", "fields": fields,
        "signature": {"statement": "I declare that this is true.", "place": place()}
    })
    .as_object()
    .unwrap()
    .clone()
}

fn set(mut item: Map<String, Value>, name: &str, value: Value) -> Map<String, Value> {
    item.insert(name.to_owned(), value);
    item
}

fn run(item: &Map<String, Value>) -> Vec<(String, String)> {
    check(&model(), item, &Limits::default(), Some(&PAGES))
        .iter()
        .map(|e| (e.pointer(), e.code().to_owned()))
        .collect()
}

fn one(item: &Map<String, Value>) -> (String, String) {
    let mut found = run(item);
    assert_eq!(found.len(), 1, "{found:?}");
    found.remove(0)
}

fn at(pointer: &str, code: &str) -> (String, String) {
    (format!("/data/attributes/{pointer}"), code.to_owned())
}

fn choice(name: &str) -> Value {
    json!({"name": name, "label": name, "type": "choice", "options": [
        {"value": "single", "label": "Single", "place": place()},
        {"value": "joint", "label": "Joint", "place": place()}
    ]})
}

/// The spec's worked example saves.
fn example() -> Map<String, Value> {
    let item = template(json!([
        with(text("taxNumber"), json!({"prefill": "person.taxNumber", "required": true, "hintLength": 4,
            "maxLength": 11, "pattern": "[0-9]{3}-[0-9]{2}-[0-9]{4}"})),
        with(text("fullName"), json!({"prefill": "person.name", "mode": "locked"})),
        with(choice("status"), json!({"required": true})),
        {"name": "extra", "label": "Extra", "type": "money", "min": "0", "place": place()},
        {"name": "exempt", "label": "Exempt", "type": "checkbox", "place": place()}
    ]));
    let item = set(
        item,
        "rules",
        json!([{"name": "alone", "field": "exempt", "message": "No other amount.", "when": {"all": [
            {"path": "exempt", "op": "eq", "value": true}, {"path": "extra", "op": "isNotNull"}]}}]),
    );
    let item = set(item, "runAs", json!("automation@example.com"));
    set(
        item,
        "writes",
        json!([{"collection": "elections", "set": {
            "employment": {"path": "id"}, "status": {"answer": "status"}, "extra": {"answer": "extra"},
            "exempt": {"answer": "exempt"}, "signedAt": {"signedAt": true}, "form": {"formDocument": true},
            "count": {"value": 1}, "taxNumber": {"answer": "taxNumber"}}}]),
    )
}

#[test]
fn a_valid_template_has_no_problems() {
    assert_eq!(run(&example()), Vec::new());
}

#[test]
fn places() {
    let outside = |place: Value| run(&template(json!([with(text("a"), json!({"place": place}))])));
    assert_eq!(
        outside(json!({"page": 2, "x": 0, "y": 0, "width": 612, "height": 792})),
        []
    );
    for place in [
        json!({"page": 3, "x": 0, "y": 0, "width": 1, "height": 1}),
        json!({"page": 1, "x": 600, "y": 0, "width": 13, "height": 1}),
        json!({"page": 1, "x": 0, "y": 790, "width": 1, "height": 3}),
        json!({"page": 1, "x": 0, "y": 0, "width": 9, "height": 9, "border": "comb"}),
    ] {
        assert_eq!(outside(place.clone()), [at("fields/0/place", PLACE_INVALID)], "{place}");
    }
    let comb = json!({"page": 1, "x": 0, "y": 0, "width": 90, "height": 9, "border": "comb"});
    assert_eq!(
        run(&template(json!([with(
            text("a"),
            json!({"place": comb, "maxLength": 9})
        )]))),
        []
    );
    let far = json!({"page": 9, "x": 0, "y": 0, "width": 1, "height": 1});
    let mut option = choice("c");
    option["options"][1]["place"] = far.clone();
    assert_eq!(
        one(&template(json!([option]))),
        at("fields/0/options/1/place", PLACE_INVALID)
    );
    let signature = json!({"statement": "Yes.", "place": far, "datePlace": far});
    assert_eq!(
        run(&set(template(json!([text("a")])), "signature", signature)),
        [
            at("signature/place", PLACE_INVALID),
            at("signature/datePlace", PLACE_INVALID)
        ]
    );
}

#[test]
fn options() {
    let mut twice = choice("c");
    twice["options"][1]["value"] = json!("single");
    assert_eq!(
        one(&template(json!([twice]))),
        at("fields/0/options/1/value", FIELD_DUPLICATE)
    );
    let mut single = choice("c");
    single["options"].as_array_mut().unwrap().pop();
    assert_eq!(run(&template(json!([single]))).len(), 1);
    assert_eq!(
        one(&template(json!([text("a"), text("a")]))),
        at("fields/1/name", FIELD_DUPLICATE)
    );
    let few = Limits {
        max_fields: 1,
        ..Limits::default()
    };
    let item = template(json!([text("a"), text("b")]));
    let found = check(&model(), &item, &few, None);
    assert_eq!(found[0].code(), templates::TOO_COMPLEX);
}

#[test]
fn locked_needs_prefill() {
    assert_eq!(
        one(&template(json!([with(text("a"), json!({"mode": "locked"}))]))),
        at("fields/0/mode", LOCKED_WITHOUT_PREFILL)
    );
}

#[test]
fn prefill_types() {
    let filled = |kind: &str, path: &str, more: Value| {
        let field = json!({"name": "a", "label": "A", "type": kind, "prefill": path, "place": place()});
        run(&template(json!([with(field, more)])))
    };
    for (kind, path) in [
        ("text", "title"),
        ("text", "hours"),
        ("text", "startsOn"),
        ("text", "startsAt"),
        ("text", "pay"),
        ("text", "person.taxNumber"),
        ("text", "person.taxLabel"),
        ("number", "hours"),
        ("money", "pay"),
        ("date", "startsOn"),
        ("checkbox", "remote"),
    ] {
        assert_eq!(filled(kind, path, json!({})), [], "{kind} {path}");
    }
    for (kind, path) in [
        ("number", "title"),
        ("money", "hours"),
        ("date", "startsAt"),
        ("checkbox", "title"),
        ("text", "person.bio"),
    ] {
        assert_eq!(
            filled(kind, path, json!({})),
            [at("fields/0/prefill", PREFILL_TYPE)],
            "{kind} {path}"
        );
    }
    assert_eq!(
        filled("text", "remote", json!({})),
        [at("fields/0/prefill", templates::FORMAT_INVALID)]
    );
    assert_eq!(
        filled("text", "remote", json!({"labels": {"true": "Yes", "false": "No"}})),
        []
    );
    assert_eq!(
        filled("text", "title", json!({"labels": {"true": "Yes", "false": "No"}})),
        [at("fields/0/labels", templates::FORMAT_INVALID)]
    );
    assert_eq!(
        filled("checkbox", "remote", json!({"labels": {"true": "Yes", "false": "No"}})),
        [at("fields/0/labels", templates::FORMAT_INVALID)]
    );
    assert_eq!(
        filled("text", "person.nope", json!({})),
        [at("fields/0/prefill", templates::PATH_UNKNOWN)]
    );
    assert_eq!(
        filled("text", "person", json!({})),
        [at("fields/0/prefill", templates::PATH_NOT_ALLOWED)]
    );
    // A secret field is refused whoever asks; an encrypted one is not.
    // A tenant's own secret field is server-only.
    let pin = template(json!([with(text("a"), json!({"prefill": "person.pin"}))]));
    let found = check(&model(), &pin, &Limits::default(), None);
    assert_eq!(found[0].meta["reason"], "secret");
    let secret = template(json!([with(text("a"), json!({"prefill": "person.note"}))]));
    let found = check(&model(), &secret, &Limits::default(), None);
    assert_eq!(found[0].code(), templates::FIELD_NOT_MERGEABLE);
    assert_eq!(found[0].meta["reason"], "secret");
}

#[test]
fn a_sensitive_field_needs_a_guard() {
    let sensitive = template(json!([with(text("a"), json!({"sensitive": true}))]));
    assert_eq!(one(&sensitive), at("fields/0/sensitive", SENSITIVE_UNGUARDED));
    assert_eq!(run(&set(sensitive, "readPermission", json!("READ_FORMS"))), []);
    for path in ["person.taxNumber", "person.taxLabel"] {
        let guarded = template(json!([with(text("a"), json!({"sensitive": true, "prefill": path}))]));
        assert_eq!(run(&guarded), [], "{path}");
    }
}

#[test]
fn rule_fields() {
    let ruled = |field: &str, when: Value| {
        run(&set(
            template(json!([text("a"), choice("c"), {"name": "n", "label": "N", "type": "number", "place": place()}])),
            "rules",
            json!([{"name": "r", "field": field, "message": "No.", "when": when}]),
        ))
    };
    assert_eq!(ruled("a", json!({"path": "a", "op": "eq", "value": "x"})), []);
    assert_eq!(
        ruled("z", json!({"path": "a", "op": "isNull"})),
        [at("rules/0/field", RULE_FIELD_UNKNOWN)]
    );
    assert_eq!(
        ruled("a", json!({"not": {"any": [{"path": "zz", "op": "isNull"}]}})),
        [at("rules/0/when/not/any/0/path", RULE_FIELD_UNKNOWN)]
    );
    for when in [
        json!({"path": "c", "op": "gt", "value": "single"}),
        json!({"path": "c", "op": "eq", "value": "none"}),
        json!({"path": "n", "op": "contains", "value": "1"}),
        json!({"path": "n", "op": "gt", "value": "one"}),
    ] {
        assert_eq!(
            ruled("a", when.clone()),
            [at("rules/0/when/path", templates::CONDITION_INVALID)],
            "{when}"
        );
    }
}

#[test]
fn the_signer_path_ends_at_a_user() {
    let signed_by = |path: &str| run(&set(template(json!([text("a")])), "signer", json!(path)));
    assert_eq!(signed_by("person.user"), []);
    assert_eq!(signed_by("createdBy"), []);
    for path in ["person", "person.name", "person.user.email", "nope"] {
        assert_eq!(signed_by(path), [at("signer", SIGNER_PATH)], "{path}");
    }
}

#[test]
fn write_targets() {
    let written = |entry: Value| run(&set(example(), "writes", json!([entry])));
    let employment = json!({"path": "id"});
    let of = |target: &str, source: Value| {
        written(json!({"collection": "elections", "set": {"employment": employment, target: source}}))
    };
    for (target, source, code) in [
        ("status", json!({"answer": "taxNumber"}), WRITE_UNPROTECTED),
        ("status", json!({"path": "person.taxNumber"}), WRITE_UNPROTECTED),
        ("status", json!({"path": "person.taxLabel"}), WRITE_UNPROTECTED),
        ("status", json!({"answer": "nope"}), WRITE_TARGET),
        ("nope", json!({"answer": "status"}), WRITE_TARGET),
        ("label", json!({"answer": "status"}), WRITE_TARGET),
        ("count", json!({"answer": "status"}), WRITE_TARGET),
        ("signedAt", json!({"value": "today"}), WRITE_TARGET),
        ("status", json!({"signedAt": true}), WRITE_TARGET),
        ("status", json!({"path": "id"}), WRITE_TARGET),
    ] {
        assert_eq!(
            of(target, source.clone()),
            [at(&format!("writes/0/set/{target}"), code)],
            "{target} {source}"
        );
    }
    assert_eq!(of("status", json!({"path": "title"})), []);
    assert_eq!(
        written(json!({"collection": "elections", "set": {"status": {"value": "x"}}})),
        [at("writes/0/set", WRITE_TARGET)]
    );
    assert_eq!(
        written(json!({"collection": "closed", "set": {"status": {"value": "x"}}})),
        [at("writes/0/collection", WRITE_TARGET)]
    );
    assert_eq!(
        written(json!({"collection": "users", "set": {"email": {"value": "x"}}})),
        [at("writes/0/collection", WRITE_TARGET)]
    );
    let mut nobody = example();
    nobody.remove("runAs");
    assert_eq!(one(&nobody), at("runAs", RUN_AS_REQUIRED));
}

#[test]
fn the_file_name_never_holds_a_protected_value() {
    let named = |inline: Value| run(&set(example(), "fileName", json!([inline])));
    assert_eq!(named(json!({"type": "field", "path": "person.name"})), []);
    assert_eq!(
        named(json!({"type": "field", "path": "person.taxLabel"})),
        [at("fileName/0/path", templates::FIELD_NOT_MERGEABLE)]
    );
    assert!(!named(json!({"type": "lineBreak"})).is_empty());
}

#[test]
fn a_pin_knows_what_is_protected_and_the_currency() {
    let pinned = pin(&model(), &example()).unwrap();
    assert!(!pinned.contains_key("source"));
    let form = Form::of(&pinned).unwrap();
    assert!(form.field("taxNumber").unwrap().protected);
    assert!(!form.field("fullName").unwrap().protected);
    assert_eq!(form.field("extra").unwrap().currency.as_deref(), Some("EUR"));
    let used = fields_used(&model(), &example());
    for (collection, field) in [
        ("employment", "person"),
        ("people", "user"),
        ("people", "taxNumber"),
        ("elections", "status"),
    ] {
        assert!(
            used.contains(&(collection.to_owned(), field.to_owned())),
            "{collection}.{field}"
        );
    }
}

/// Kn-dev spec p6/18 R27: without its marks a protected value would be served and drawn in full.
#[test]
fn an_item_that_does_not_parse_is_not_pinned() {
    let mut item = example();
    item["fields"][0]["type"] = json!("barcode");
    assert!(pin(&model(), &item).is_err());
}

/// Kn-dev spec p6/18 R15: the schema cannot ask for a place since a layout has none, and an answer
/// without one would never be drawn.
#[test]
fn a_place_belongs_to_a_source() {
    let mut item = template(json!([text("a"), choice("b")]));
    item["fields"][0].as_object_mut().unwrap().remove("place");
    item["fields"][1]["options"][1].as_object_mut().unwrap().remove("place");
    item["signature"].as_object_mut().unwrap().remove("place");
    let found = check(&model(), &item, &Limits::default(), Some(&PAGES));
    assert!(found.iter().all(|e| e.meta["reason"] == "missing"), "{found:?}");
    assert_eq!(
        run(&item),
        [
            at("fields/0/place", PLACE_INVALID),
            at("fields/1/options/1/place", PLACE_INVALID),
            at("signature/place", PLACE_INVALID)
        ]
    );
}

// ---- Patterns --------------------------------------------------------------------------------

#[test]
fn patterns_are_rfc_9485() {
    let matches = |pattern: &str, text: &str| Pattern::parse(pattern).unwrap().matches(text);
    assert!(matches("[0-9]{3}-[0-9]{2}-[0-9]{4}", "123-45-6789"));
    assert!(!matches("[0-9]{3}-[0-9]{2}-[0-9]{4}", "x123-45-6789"));
    assert!(!matches("[0-9]{3}", "123\n"));
    assert!(matches("a|bc", "bc") && !matches("a|bc", "abc"));
    assert!(matches("(ab)*c?", "abab"));
    assert!(matches(r"\p{Lu}\p{Ll}+", "Ada"));
    assert!(matches(r"[^a-c\]&~]+", "xyz") && !matches(r"[^a-c\]&~]+", "&"));
    assert!(matches("[-a]+", "-a") && matches("[a-]+", "a-"));
    assert!(matches("a&&b", "a&&b") && matches("#x y", "#x y"));
    assert!(!matches(".", "\n"));
    for bad in [
        r"\d",
        r"\w+",
        "^a",
        "a$",
        "(?i)a",
        "a*?",
        "a++",
        "[",
        "[]",
        "a{",
        "a{,2}",
        "*a",
        "(a",
        "a)",
        r"\p{Greek}",
        "[a--b]",
        "[[a]]",
        r"\",
        "(a{1000}){1000}",
    ] {
        assert!(Pattern::parse(bad).is_err(), "{bad}");
    }
    let deep = format!("{}a{}", "(".repeat(100), ")".repeat(100));
    assert!(Pattern::parse(&deep).is_err());
}

// ---- Values ----------------------------------------------------------------------------------

fn form() -> Form {
    Form::of(&pin(&model(), &example()).unwrap()).unwrap()
}

#[test]
fn answers_have_their_type_and_limits() {
    let form = form();
    let answer = |name: &str, value: Value| values::answer(form.field(name).unwrap(), &value);
    assert_eq!(answer("taxNumber", json!("123-45-6789")), Ok(json!("123-45-6789")));
    assert_eq!(answer("taxNumber", json!("")), Ok(json!("")));
    assert_eq!(answer("taxNumber", json!(5)), Err(reasons::TYPE));
    assert_eq!(answer("taxNumber", json!("123-45-67890")), Err(reasons::LENGTH));
    assert_eq!(answer("taxNumber", json!("abc")), Err(reasons::PATTERN));
    assert_eq!(answer("status", json!("joint")), Ok(json!("joint")));
    assert_eq!(answer("status", json!("other")), Err(reasons::OPTION));
    assert_eq!(answer("exempt", json!(true)), Ok(json!(true)));
    assert_eq!(answer("exempt", json!("")), Err(reasons::TYPE));
    let euros = |amount: &str| json!({"amount": amount, "currency": "EUR"});
    assert_eq!(answer("extra", euros("5")), Ok(euros("5.00")));
    assert_eq!(answer("extra", json!({"amount": "5"})), Ok(euros("5.00")));
    assert_eq!(answer("extra", euros("-1")), Err(reasons::RANGE));
    assert_eq!(answer("extra", euros("1.005")), Err(reasons::RANGE));
    assert_eq!(
        answer("extra", json!({"amount": "1", "currency": "USD"})),
        Err(reasons::TYPE)
    );
    let field = |more: Value| -> FormField {
        let base = json!({"name": "f", "label": "F", "place": place()});
        serde_json::from_value(with(base, more)).unwrap()
    };
    let number = field(json!({"type": "number", "min": "1", "max": "10", "decimals": 1}));
    assert_eq!(values::answer(&number, &json!("05.10")), Ok(json!("5.1")));
    assert_eq!(values::answer(&number, &json!("1e1")), Err(reasons::TYPE));
    assert_eq!(values::answer(&number, &json!("5.25")), Err(reasons::RANGE));
    assert_eq!(values::answer(&number, &json!("11")), Err(reasons::RANGE));
    let date = field(json!({"type": "date", "min": "2027-01-01"}));
    assert_eq!(values::answer(&date, &json!("2027-02-28")), Ok(json!("2027-02-28")));
    assert_eq!(values::answer(&date, &json!("2027-02-30")), Err(reasons::TYPE));
    assert_eq!(values::answer(&date, &json!("2026-12-31")), Err(reasons::RANGE));
}

fn record() -> Value {
    json!({
        "data": {"type": "employment", "id": "emp_1", "attributes": {"title": "Baker", "hours": 40,
                 "startsAt": "2027-01-11T23:30:00Z", "remote": false},
                 "relationships": {"person": {"data": {"type": "people", "id": "peo_1"}}}},
        "included": [{"type": "people", "id": "peo_1",
            "attributes": {"name": "Ada", "taxNumber": "123-45-6789", "born": null},
            "relationships": {"user": {"data": {"type": "users", "id": "usr_1"}}}}]
    })
}

#[test]
fn a_snapshot_finds_values_and_says_what_is_hidden() {
    let model = model();
    let mut document = record();
    let snapshot = Snapshot::new(&model, "employment", &document);
    assert!(matches!(snapshot.find("person.name"), Found::Value(_, v) if v == "Ada"));
    assert!(matches!(snapshot.find("person.born"), Found::Empty));
    assert!(matches!(snapshot.find("person.user"), Found::Reference(r) if r["id"] == "usr_1"));
    assert_eq!(snapshot.identifier(), json!({"type": "employment", "id": "emp_1"}));
    document["included"][0]["meta"] = json!({"unavailableFields": ["taxNumber"]});
    assert!(matches!(
        Snapshot::new(&model, "employment", &document).find("person.taxNumber"),
        Found::Unavailable
    ));
    document["included"] = json!([]);
    assert!(matches!(
        Snapshot::new(&model, "employment", &document).find("person.name"),
        Found::Hidden
    ));
}

#[test]
fn a_prefill_has_a_plain_value_and_a_drawing() {
    let model = model();
    let employment = model.get("employment").unwrap();
    let zone = crate::shape::time_zone("Europe/Berlin").unwrap();
    let fill = |kind: &str, name: &str, raw: Value| {
        let field: FormField =
            serde_json::from_value(json!({"name": "f", "label": "F", "type": kind, "place": place()})).unwrap();
        values::prefilled(employment, &field, employment.own_field(name).unwrap(), &raw, &zone)
    };
    let hours = fill("text", "hours", json!(40));
    assert_eq!(hours.value, json!("40"));
    assert_eq!(hours.draw, json!({"type": "integer", "value": "40"}));
    assert_eq!(
        fill("text", "startsAt", json!("2027-01-11T23:30:00Z")).value,
        json!("2027-01-12T00:30:00+01:00")
    );
    let pay = json!({"amount": "12.50", "currency": "EUR"});
    assert_eq!(fill("money", "pay", pay.clone()).value, pay);
    assert_eq!(fill("text", "pay", pay).value, json!("12.50 EUR"));
    assert_eq!(fill("checkbox", "remote", json!(false)).value, json!(false));
    let status: FormField = serde_json::from_value(choice("c")).unwrap();
    let title = employment.own_field("title").unwrap();
    let chosen = |raw| values::prefilled(employment, &status, title, &raw, &zone);
    assert_eq!(chosen(json!("joint")).value, json!("joint"));
    assert_eq!(chosen(json!("other")), Filled::none());
}

#[test]
fn answers_lie_over_the_record() {
    let form = form();
    let record = |name: &str, value: &str| {
        (
            name.to_owned(),
            Filled {
                source: values::Source::Record,
                value: json!(value),
                draw: json!({"type": "text", "value": value}),
            },
        )
    };
    let prefill: BTreeMap<_, _> = [record("taxNumber", "123-45-6789"), record("fullName", "Ada")].into();
    let given = json!({"taxNumber": "", "fullName": "Eve", "exempt": true});
    let filled = values::filled(&form, prefill.clone(), given.as_object().unwrap());
    // An empty string leaves the box blank; a locked field takes no answer.
    assert_eq!(filled["taxNumber"].value, json!(""));
    assert_eq!(filled["taxNumber"].draw, Value::Null);
    assert_eq!(filled["fullName"].value, json!("Ada"));
    assert_eq!(filled["status"], Filled::none());
    let number = form.field("taxNumber").unwrap();
    assert_eq!(values::judge(number, &json!("")), [reasons::REQUIRED]);
    assert_eq!(values::judge(number, &json!("1")), [reasons::PATTERN]);
    // A protected value is present or not, with a hint only when it is long enough.
    let shown = values::filled(&form, prefill, &Map::new());
    assert_eq!(
        values::served(number, &shown["taxNumber"]),
        json!({"source": "record", "present": true, "hint": "6789"})
    );
    assert_eq!(
        values::served(number, &filled["taxNumber"]),
        json!({"source": "answer", "present": false})
    );
    assert_eq!(
        values::served(form.field("fullName").unwrap(), &filled["fullName"]),
        json!({"source": "record", "value": "Ada"})
    );
    assert_eq!(values::hint(&json!("1234567"), 4), None);
    assert_eq!(values::hint(&json!("12345678"), 4).as_deref(), Some("5678"));
    assert_eq!(values::hint(&json!("12345678"), 0), None);
    let required: FormField = serde_json::from_value(
        json!({"name": "f", "label": "F", "type": "checkbox", "required": true, "place": place()}),
    )
    .unwrap();
    assert_eq!(values::judge(&required, &json!(false)), [reasons::REQUIRED]);
}

#[test]
fn rules_judge_the_final_values() {
    let form = form();
    let holds = |answers: Value| {
        let filled = values::filled(&form, BTreeMap::new(), answers.as_object().unwrap());
        values::holds(&form, &form.rules[0].when, &filled)
    };
    let extra = json!({"amount": "0.00", "currency": "EUR"});
    assert!(holds(json!({"exempt": true, "extra": extra})));
    assert!(!holds(json!({"exempt": true})));
    assert!(!holds(json!({"exempt": true, "extra": ""})));
    assert!(!holds(json!({"extra": extra})));
    let judged = |when: Value, answers: Value| {
        let filled = values::filled(&form, BTreeMap::new(), answers.as_object().unwrap());
        values::holds(&form, &when, &filled)
    };
    let amount = json!({"extra": {"amount": "10.00", "currency": "EUR"}});
    assert!(judged(json!({"path": "extra", "op": "gt", "value": 9}), amount.clone()));
    assert!(judged(
        json!({"path": "extra", "op": "in", "value": ["10", 11]}),
        amount
    ));
    assert!(judged(json!({"path": "exempt", "op": "eq", "value": false}), json!({})));
    assert!(judged(
        json!({"path": "status", "op": "ne", "value": "single"}),
        json!({"status": "joint"})
    ));
    // A blank value fails every comparison but `isNull`.
    assert!(!judged(
        json!({"path": "status", "op": "ne", "value": "single"}),
        json!({})
    ));
}

// ---- The content -----------------------------------------------------------------------------

fn frozen(salt: &str) -> Frozen {
    Frozen {
        content: Content {
            form_document: "fdo_1".into(),
            template: "election".into(),
            template_version: 3,
            source: "ab".repeat(32),
            fields: [
                ("status".to_owned(), json!("joint")),
                ("extra".to_owned(), json!({"currency": "EUR", "amount": "5.00"})),
                ("exempt".to_owned(), Value::Null),
                ("taxNumber".to_owned(), json!("é\n")),
            ]
            .into(),
            statement: "I declare that this is true.".into(),
            signer: "usr_1".into(),
            locale: "en_US".into(),
            time_zone: "UTC".into(),
            salt: salt.into(),
        },
        draw: [(
            "extra".to_owned(),
            json!({"type": "currency", "value": "5.00", "currency": "EUR"}),
        )]
        .into(),
        sources: [("status".to_owned(), Source::Answer)].into(),
        paths: [(
            "id".to_owned(),
            json!({"reference": {"type": "employment", "id": "emp_1"}}),
        )]
        .into(),
        file_name: "Election.pdf".into(),
    }
}

/// RFC 8785: sorted members, no whitespace, the characters as they are.
#[test]
fn canonical_content() {
    let content = frozen("c2FsdA").content;
    assert_eq!(
        content.canonical(),
        format!(
            concat!(
                r#"{{"fields":{{"exempt":null,"extra":{{"amount":"5.00","currency":"EUR"}},"status":"joint","#,
                r#""taxNumber":"é\n"}},"formDocument":"fdo_1","locale":"en_US","salt":"c2FsdA","signer":"usr_1","#,
                r#""source":"{}","statement":"I declare that this is true.","template":"election","#,
                r#""templateVersion":3,"timeZone":"UTC"}}"#
            ),
            "ab".repeat(32)
        )
    );
    let again: Content = serde_json::from_str(&content.canonical()).unwrap();
    assert_eq!(again.digest(), content.digest());
}

#[test]
fn digest_is_salted() {
    let (a, b) = (frozen("YQ").content, frozen("Yg").content);
    assert_ne!(a.digest(), b.digest());
    assert_eq!(a.digest().len(), 64);
}

#[test]
fn items_draw_exactly_the_content() {
    let form = form();
    let items = |text: String| -> Vec<Value> {
        let value: Value = serde_json::from_str(&text).unwrap();
        value["items"].as_array().unwrap().clone()
    };
    let signed = frozen_items(&form, &frozen("YQ"), Signed::Typed("Ada", "2027-01-11"));
    let preview = preview_items(&form, &BTreeMap::new(), "2027-01-11");
    for text in [&signed, &preview, &blank_items(&form)] {
        // `form-render.v1`: every member, on every item.
        for item in items(text.clone()) {
            let mut names: Vec<&String> = item.as_object().unwrap().keys().collect();
            names.sort();
            assert_eq!(names, ["align", "cells", "content", "field", "lines", "place"]);
        }
    }
    let signed = items(signed);
    // Two text boxes, two options, the amount, the checkbox and the signature.
    assert_eq!(signed.len(), 7);
    assert_eq!(signed[2]["content"], Value::Null);
    assert_eq!(signed[3]["content"], json!({"type": "mark"}));
    assert_eq!(signed[4]["content"]["value"]["value"], "5.00");
    assert_eq!(signed[6]["content"]["value"]["value"], "Ada");
    assert!(items(blank_items(&form)).iter().all(|item| item["content"].is_null()));
    // A preview never shows a protected value, not even its length.
    let mut given = BTreeMap::new();
    given.insert(
        "taxNumber".to_owned(),
        Filled {
            source: values::Source::Record,
            value: json!("123-45-6789"),
            draw: json!({"type": "text", "value": "123-45-6789"}),
        },
    );
    let preview = preview_items(&form, &given, "2027-01-11");
    assert!(!preview.contains("6789"));
    assert_eq!(items(preview)[0]["content"]["value"]["value"], "••••••••");
}

#[test]
fn a_write_takes_the_frozen_values() {
    let form = form();
    let (attributes, relationships) = write_body(&form.writes[0], &frozen("YQ"), "2027-01-11T10:00:00Z");
    assert_eq!(
        relationships["employment"],
        json!({"data": {"type": "employment", "id": "emp_1"}})
    );
    assert_eq!(attributes["status"], "joint");
    assert_eq!(attributes["signedAt"], "2027-01-11T10:00:00Z");
    assert_eq!(attributes["form"], "fdo_1");
    assert_eq!(attributes["count"], 1);
    // A blank answer leaves the field to its default.
    assert!(!attributes.contains_key("exempt"));
}

#[test]
fn values_never_print() {
    let filled = Filled {
        source: values::Source::Answer,
        value: json!("123-45-6789"),
        draw: Value::Null,
    };
    assert!(!format!("{filled:?} {:?}", frozen("YQ")).contains("joint"));
    assert!(!format!("{filled:?}").contains("6789"));
    let _ = TimeZone::UTC;
}
