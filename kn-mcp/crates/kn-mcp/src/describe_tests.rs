//! Kn-dev spec p8/41's test map, R1–R9: short arguments, `describe_tool` and the checked form.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::path::Path;

use super::*;
use crate::schema_deref::{self, Components};
use crate::servers::Address;
use crate::transport::Settings;
use crate::transport::tests::{budget_definitions, budget_list};

fn settings(address: Address) -> Settings {
    Settings {
        address,
        ..Settings::default()
    }
}

/// Every packaged tool and one module action, as a caller with every gate has them.
fn every_definition() -> Vec<Definition> {
    Address::ALL
        .into_iter()
        .flat_map(|address| budget_definitions(&settings(address), &[], 1))
        .collect()
}

fn definition(name: &str) -> Definition {
    every_definition()
        .into_iter()
        .find(|definition| definition.name() == name)
        .unwrap_or_else(|| panic!("{name}"))
}

fn listed_at(definition: &Definition, limit: usize) -> Value {
    definition.listed(limit, |tool| tool)
}

fn listed_default(name: &str) -> Value {
    listed_at(&definition(name), DEFAULT_MAX_LISTED_TOOL_BYTES)
}

/// A tool whose arguments `a`… have enums of `sizes` bytes, about.
fn tool_of(sizes: &[(&str, usize)]) -> Value {
    let properties: Map<String, Value> = sizes
        .iter()
        .map(|(name, size)| {
            let values: Vec<String> = (0..size / 10).map(|i| format!("v{i:06}")).collect();
            (
                (*name).to_owned(),
                json!({"type": "string", "enum": values}),
            )
        })
        .collect();
    json!({"name": "t", "inputSchema": {"type": "object", "properties": properties}})
}

fn is_short_at(tool: &Value, argument: &str) -> bool {
    is_short(&tool["inputSchema"]["properties"][argument])
}

/// Every object and array below `value`.
fn each<'a>(value: &'a Value, visit: &mut impl FnMut(&'a Value)) {
    visit(value);
    match value {
        Value::Object(members) => members.values().for_each(|v| each(v, visit)),
        Value::Array(items) => items.iter().for_each(|v| each(v, visit)),
        _ => {}
    }
}

// --- K1, K3, R1 -----------------------------------------------------------------------------------

/// K1: what the list shows of a tool differs from what a call is checked against only in its short
/// arguments: any other argument is the checked one with its references opened.
#[test]
fn the_listed_and_the_checked_schema_differ_only_in_short_arguments() {
    let mut whole_arguments = 0;
    for definition in every_definition() {
        let name = definition.name().to_owned();
        let listed = listed_at(&definition, DEFAULT_MAX_LISTED_TOOL_BYTES);
        let checked = definition.checked().whole();
        let input = &listed["inputSchema"];
        assert_eq!(input["required"], checked["required"], "{name}");
        assert_eq!(
            input["additionalProperties"], checked["additionalProperties"],
            "{name}"
        );
        let keys = |schema: &Value| -> Vec<String> {
            schema["properties"]
                .as_object()
                .into_iter()
                .flat_map(Map::keys)
                .cloned()
                .collect()
        };
        assert_eq!(keys(input), keys(&checked), "{name}");
        let empty = Map::new();
        let defs = checked["$defs"].as_object().unwrap_or(&empty);
        let mut same = |at: &str, listed: &Value, checked: &Value| {
            if is_short(listed) {
                return;
            }
            let mut whole = copied_whole(checked, defs).unwrap_or_else(|| panic!("{name} {at}"));
            tidy(&mut whole);
            assert_eq!(*listed, whole, "{name} {at}");
            whole_arguments += 1;
        };
        for argument in keys(input) {
            let (listed, checked) = (
                &input["properties"][&argument],
                &checked["properties"][&argument],
            );
            let member_by_member =
                definition.checked().is_body() && argument == "attributes" && named_members(listed);
            if member_by_member {
                assert_eq!(keys(listed), keys(checked), "{name}");
                for member in keys(listed) {
                    same(
                        &format!("/attributes/{member}"),
                        &listed["properties"][&member],
                        &checked["properties"][&member],
                    );
                }
            } else {
                same(&argument, listed, checked);
            }
        }
    }
    assert!(whole_arguments > 300, "{whole_arguments}");
}

/// K3: some clients do not resolve a `$ref` or draw a tool with a top-level combinator.
#[test]
fn no_listed_schema_has_a_ref_or_a_top_level_combinator() {
    for limit in [2_048, DEFAULT_MAX_LISTED_TOOL_BYTES, 65_536] {
        for definition in every_definition() {
            let listed = listed_at(&definition, limit);
            let input = &listed["inputSchema"];
            assert_eq!(input["type"], "object", "{}", definition.name());
            assert!(!schema_deref::has_ref(input), "{}", definition.name());
            assert!(input.get("$defs").is_none(), "{}", definition.name());
            for keyword in TOP_LEVEL_COMBINATORS {
                assert!(input.get(keyword).is_none(), "{}", definition.name());
            }
        }
    }
}

#[test]
fn largest_argument_first() {
    let tool = tool_of(&[("a", 1_000), ("b", 4_000), ("c", 2_000)]);
    let one = fit(tool.clone(), 5_000, false);
    assert!(is_short_at(&one, "b"));
    assert!(!is_short_at(&one, "a") && !is_short_at(&one, "c"));
    let two = fit(tool.clone(), 2_500, false);
    assert!(is_short_at(&two, "b") && is_short_at(&two, "c"));
    assert!(!is_short_at(&two, "a"));
    // An argument whose short form is no smaller is left, whatever the limit.
    let small = json!({"name": "t", "inputSchema": {"properties": {"n": {"type": "integer"}}}});
    assert_eq!(fit(small.clone(), 10, false), small);
}

#[test]
fn ties_go_by_pointer() {
    let mut tool = tool_of(&[("b", 2_000), ("a", 2_000), ("c", 2_000)]);
    assert_eq!(
        size_of(&tool["inputSchema"]["properties"]["a"]),
        size_of(&tool["inputSchema"]["properties"]["b"])
    );
    let one = fit(tool.clone(), 5_500, false);
    assert!(is_short_at(&one, "a"), "{one}");
    assert!(!is_short_at(&one, "b") && !is_short_at(&one, "c"));
    let two = fit(tool.take(), 3_500, false);
    assert!(is_short_at(&two, "a") && is_short_at(&two, "b") && !is_short_at(&two, "c"));
}

/// R1: a generated body's arguments are the members of `attributes`.
#[test]
fn attributes_members_not_attributes() {
    let listed = listed_default("preview_document");
    let attributes = &listed["inputSchema"]["properties"]["attributes"];
    assert!(!is_short(attributes));
    assert!(is_short(&attributes["properties"]["definition"]));
    assert_eq!(attributes["properties"]["dpi"]["maximum"], 200);
    let views = listed_default("create_own_list_view");
    let attributes = &views["inputSchema"]["properties"]["attributes"]["properties"];
    assert!(is_short(&attributes["filters"]), "{attributes}");
    assert!(!is_short(&attributes["name"]));
}

#[test]
fn a_small_tool_is_unchanged() {
    let small = definition("list_records");
    let listed = listed_at(&small, DEFAULT_MAX_LISTED_TOOL_BYTES);
    assert_eq!(listed, small.whole());
    let tool = tool_of(&[("a", 100)]);
    assert_eq!(fit(tool.clone(), size_of(&tool), false), tool);
}

/// R1: a module's action is held to the bound too.
#[test]
fn an_action_tool_is_shortened() {
    let mut action = crate::automation::tests::action("acme.do", false);
    let mut parameters = Map::new();
    for i in 0..200 {
        parameters.insert(
            format!("member-{i}"),
            json!({"type": "string", "description": "What it is for."}),
        );
    }
    action["attributes"]["inputSchema"] = json!({"type": "object", "properties": parameters});
    let automation =
        crate::automation::tests::automation(&[], &[action], crate::automation::Limits::default());
    let definition = automation
        .definitions()
        .find(|d| d.name() == "acme.do")
        .unwrap();
    let listed = listed_at(&definition, DEFAULT_MAX_LISTED_TOOL_BYTES);
    assert!(size_of(&listed) <= DEFAULT_MAX_LISTED_TOOL_BYTES);
    assert!(is_short_at(&listed, "parameters"), "{listed}");
    assert_eq!(
        definition.checked().whole()["properties"]["parameters"]["properties"]["member-7"]["type"],
        "string"
    );
}

/// R1: a tenant's own data is held to it as well: 500 flows.
#[test]
fn a_long_flow_enum_is_shortened() {
    let settings = Settings::default();
    let catalog = crate::catalog::Catalog::of(
        &[crate::catalog::tests::definition(
            "orders",
            false,
            json!({}),
        )],
        &crate::automation::tests::permissions(&[], json!({})),
        500,
    );
    let flows: Vec<Value> = (0..500)
        .map(|i| crate::automation::tests::flow(&format!("f-{i}"), &format!("monthly-close-{i}")))
        .collect();
    let automation = crate::automation::Automation::of(
        true,
        &flows,
        Some("u-1".into()),
        &catalog,
        &[],
        settings.automation_limits(),
    );
    let run = automation
        .definitions()
        .find(|d| d.name() == "run_flow")
        .unwrap();
    let listed = listed_at(&run, DEFAULT_MAX_LISTED_TOOL_BYTES);
    assert!(size_of(&listed) <= DEFAULT_MAX_LISTED_TOOL_BYTES);
    let flow = &listed["inputSchema"]["properties"]["flow"];
    assert!(is_short(flow));
    let text = flow["description"].as_str().unwrap();
    assert!(text.contains("One of 500 values."), "{text}");
    // The call is still checked against the names.
    assert!(
        !run.checked()
            .problems(&json!({"flow": "no-such-flow"}))
            .is_empty()
    );
    assert!(
        run.checked()
            .problems(&json!({"flow": "monthly-close-7"}))
            .is_empty()
    );
}

// --- R2 -------------------------------------------------------------------------------------------

#[test]
fn the_short_form_keeps_type_and_required() {
    let listed = listed_default("preview_document");
    let definition = &listed["inputSchema"]["properties"]["attributes"]["properties"]["definition"];
    assert_eq!(definition["type"], "object");
    let keys: Vec<&String> = definition.as_object().unwrap().keys().collect();
    assert_eq!(keys, ["type", "description"], "it holds nothing else");
    let mut seen = 0;
    for definition in every_definition() {
        let listed = listed_at(&definition, DEFAULT_MAX_LISTED_TOOL_BYTES);
        let whole = definition.checked().whole();
        for pointer in shorts(&listed) {
            let argument = whole.pointer(&place(&pointer)).unwrap();
            let short = listed["inputSchema"].pointer(&place(&pointer)).unwrap();
            let types = types_of(argument, &whole, 0).map(|types| {
                let types: Vec<String> = types.into_iter().collect();
                if types.len() == 1 {
                    json!(types[0])
                } else {
                    json!(types)
                }
            });
            assert_eq!(
                short.get("type"),
                types.as_ref(),
                "{} {pointer}",
                definition.name()
            );
            seen += 1;
        }
    }
    assert!(seen >= 10, "{seen}");
    let views = listed_default("create_own_list_view");
    let filters = &views["inputSchema"]["properties"]["attributes"]["properties"]["filters"];
    assert_eq!(filters["type"], json!(["array", "null"]));
}

#[test]
fn its_description_names_members_and_describe_tool() {
    let listed = listed_default("preview_document");
    let text = listed["inputSchema"]["properties"]["attributes"]["properties"]["definition"]
        ["description"]
        .as_str()
        .unwrap();
    assert!(
        text.starts_with("An unsaved template item, the editor's working copy"),
        "{text}"
    );
    assert!(text.contains("Members: "), "{text}");
    assert!(text.contains("body"), "{text}");
    assert!(
        text.ends_with(
            "Read its schema with describe_tool {\"tool\": \"preview_document\", \"argument\": \"/attributes/definition\"} before you write it."
        ),
        "{text}"
    );
    let mut own = json!({"type": "object", "description": "word ".repeat(200), "properties": {}});
    for i in 0..100 {
        own["properties"][format!("member{i:03}")] = json!({});
    }
    let short = short("t", "/a", &own, &own);
    let text = short["description"].as_str().unwrap();
    let (before, after) = text.split_once("Members: ").unwrap();
    assert!(
        before.chars().count() <= MAX_OWN_DESCRIPTION + 1,
        "{before}"
    );
    let members = after.split_once(". Read its").unwrap().0;
    assert!(members.chars().count() <= MAX_MEMBERS, "{members}");
    assert!(members.starts_with("member000, member001"), "{members}");
    assert!(members.ends_with(" more"), "{members}");
}

// --- R3, R4 ---------------------------------------------------------------------------------------

/// R3: a definition two arguments share is given once, and every one that is given is used.
#[test]
fn every_definition_is_given_once() {
    for definition in every_definition() {
        let answer = answer(definition.name(), definition.checked(), None).unwrap();
        let schema = &answer["schema"];
        let mut used = BTreeSet::new();
        let mut nested = 0;
        each(schema, &mut |node| {
            if let Some(reference) = node.get("$ref").and_then(Value::as_str) {
                used.insert(reference.strip_prefix(LOCAL).unwrap().to_owned());
            }
            nested += usize::from(node.get("$defs").is_some_and(Value::is_object));
        });
        let given: BTreeSet<String> = schema["$defs"]
            .as_object()
            .into_iter()
            .flat_map(Map::keys)
            .cloned()
            .collect();
        assert_eq!(used, given, "{}", definition.name());
        assert_eq!(
            nested,
            usize::from(!given.is_empty()),
            "{}",
            definition.name()
        );
        let bodies: Vec<&Value> = schema["$defs"]
            .as_object()
            .into_iter()
            .flat_map(Map::values)
            .filter(|body| size_of(body) > 400)
            .collect();
        for (index, body) in bodies.iter().enumerate() {
            assert!(!bodies[..index].contains(body), "{}", definition.name());
        }
    }
}

/// R3: the answer is the schema the call is checked against, enums included, and a part of it is
/// that part with what it reaches.
#[test]
fn the_answer_is_the_checked_schema() {
    let records = definition("list_records");
    let whole = answer("list_records", records.checked(), None).unwrap();
    assert_eq!(whole["tool"], "list_records");
    assert!(whole.get("argument").is_none());
    let names = whole["schema"]["properties"]["collection"]["enum"]
        .as_array()
        .unwrap();
    // The list describes an enum this long and does not repeat it (p8/37 R23).
    assert!(names.len() > 60 && names.contains(&json!("project-collection-07")));
    let listed = budget_list(&settings(Address::User), &[], 0);
    let listed = listed.iter().find(|t| t["name"] == "list_records").unwrap();
    assert!(
        listed["inputSchema"]["properties"]["collection"]
            .get("enum")
            .is_none()
    );
    let document = definition("preview_document");
    let at = "/attributes/definition/body";
    let part = answer("preview_document", document.checked(), Some(at)).unwrap();
    assert_eq!(part["argument"], at);
    let schema = &part["schema"];
    assert_eq!(schema["type"], "array");
    assert!(schema["$defs"].is_object());
    let validator = jsonschema::draft202012::options().build(schema).unwrap();
    let letter = example("documents/examples/valid/letter.json");
    assert!(validator.is_valid(&letter["body"]));
    assert!(!validator.is_valid(&json!([{"type": "typst", "source": "x"}])));
    // The schema of the answer is the contract kn-protocol publishes for it.
    let contract: Value = serde_json::from_str(SCHEMA).unwrap();
    let mut result = contract["$defs"]["answer"].clone();
    result["$defs"] = contract["$defs"].clone();
    let contract = jsonschema::draft202012::options().build(&result).unwrap();
    for given in [&whole, &part] {
        assert!(contract.is_valid(given));
    }
}

/// R3, R18: every packaged tool's whole schema fits a result the model reads.
#[test]
fn the_answer_fits_the_model_bound() {
    let mut sizes: Vec<(usize, String)> = every_definition()
        .iter()
        .map(|definition| {
            let answer = answer(definition.name(), definition.checked(), None).unwrap();
            (size_of(&answer), definition.name().to_owned())
        })
        .collect();
    sizes.sort_by(|a, b| b.cmp(a));
    assert!(
        sizes[0].0 <= crate::results::DEFAULT_MAX_MODEL_RESULT_BYTES,
        "{:?}",
        &sizes[..5]
    );
}

#[test]
fn an_unknown_argument_names_its_siblings() {
    let document = definition("preview_document");
    let refused = |argument: &str| {
        answer("preview_document", document.checked(), Some(argument))
            .unwrap_err()
            .structured["errors"][0]
            .clone()
    };
    let error = refused("/attributes/definitions/body");
    assert_eq!(error["code"], INVALID_ARGUMENT);
    assert_eq!(error["source"]["pointer"], "/argument");
    let detail = error["detail"].as_str().unwrap();
    assert!(detail.contains("/attributes: "), "{detail}");
    for name in ["definition", "dpi", "pages", "record", "template"] {
        assert!(detail.contains(name), "{detail}");
    }
    let top = refused("/attribute");
    assert!(
        top["detail"]
            .as_str()
            .unwrap()
            .contains("the arguments: attributes"),
        "{top}"
    );
}

/// R4: an answered `describe_tool` sends nothing but the reads of the caller's own catalog, and a
/// refused one not even those.
#[tokio::test]
async fn no_platform_request_is_sent() {
    let tenant = crate::fixture::Tenant::new(crate::fixture::rows());
    for (arguments, parts) in [
        (json!({"tool": "list_records"}), true),
        (
            json!({"tool": "create_own_list_view", "argument": "/attributes/filters"}),
            true,
        ),
        (json!({"tool": "no_such_tool"}), false),
        (json!({"tool": "plan_config"}), false),
        (json!({"tool": 7}), false),
        (json!({}), false),
    ] {
        let rpc = crate::transport::Rpc {
            id: json!(1),
            method: "tools/call".to_owned(),
            params: json!({"name": DESCRIBE_TOOL, "arguments": arguments}),
            version: crate::transport::LATEST,
        };
        let answer = crate::transport::answer(
            &rpc,
            &tenant,
            &Settings::default(),
            "1.0.0",
            &crate::metrics::Metrics::global(),
            None,
            &crate::transport::Host::default(),
        )
        .await;
        assert_eq!(answer["result"]["isError"] == true, !parts, "{answer}");
        let (read, others) = tenant.take_parts();
        assert!(others.is_empty(), "{arguments}: {others:?}");
        assert_eq!(!read.is_empty(), parts, "{arguments}: {read:?}");
    }
}

// --- R6, R7 ---------------------------------------------------------------------------------------

/// kn-protocol `schemas/<path>`.
fn example(path: &str) -> Value {
    let file = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../kn-protocol/schemas")
        .join(path);
    let text = std::fs::read_to_string(&file).unwrap_or_else(|e| panic!("{path}: {e}"));
    serde_json::from_str(&text).unwrap()
}

fn examples(directory: &str) -> Vec<(String, Value)> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../kn-protocol/schemas")
        .join(directory);
    let mut out: Vec<(String, Value)> = std::fs::read_dir(path)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .filter(|name| name.ends_with(".json") && name != "expectations.json")
        .map(|name| (name.clone(), example(&format!("{directory}/{name}"))))
        .collect();
    out.sort_by(|a, b| a.0.cmp(&b.0));
    assert!(!out.is_empty(), "{directory}");
    out
}

/// The references of one document to itself.
struct Alone<'a>(&'a Value);

impl Resolver for Alone<'_> {
    fn resolve(&self, reference: &str, _base: &'static str) -> Option<(&'static str, &Value)> {
        Some(("alone", self.0.pointer(reference.strip_prefix('#')?)?))
    }
}

const TODAY: schema_deref::Options = schema_deref::Options {
    open_cycles: true,
    drop_identifiers: true,
};

/// The copy a call was checked against before R6: every reference inlined, a recursive one "any
/// value".
fn inlined_body(operation: &str) -> Value {
    let doc: Value = serde_json::from_str(crate::operations::AGENT_TOOLS).unwrap();
    let entry = doc["operations"]
        .as_array()
        .unwrap()
        .iter()
        .find(|entry| entry["operationId"] == operation)
        .unwrap();
    let body = schema_deref::inline(
        &entry["body"]["schema"],
        "components",
        &Components(doc["components"].as_object().unwrap()),
        TODAY,
    )
    .unwrap();
    body.pointer("/properties/data/properties/attributes")
        .unwrap()
        .clone()
}

/// `value` with one change at a time: a member taken away or renamed, and each value replaced by
/// one of another type.
fn mutants(value: &Value) -> Vec<Value> {
    let mut out = Vec::new();
    match value {
        Value::Object(members) => {
            for (key, member) in members {
                let mut less = members.clone();
                less.remove(key);
                out.push(Value::Object(less.clone()));
                less.insert(format!("{key}X"), member.clone());
                out.push(Value::Object(less));
                for mutant in mutants(member) {
                    let mut changed = members.clone();
                    changed.insert(key.clone(), mutant);
                    out.push(Value::Object(changed));
                }
            }
        }
        Value::Array(items) => {
            for (index, item) in items.iter().enumerate() {
                for mutant in mutants(item) {
                    let mut changed = items.clone();
                    changed[index] = mutant;
                    out.push(Value::Array(changed));
                }
            }
        }
        Value::String(_) => out.extend([json!(7), json!("")]),
        _ => out.push(json!("no")),
    }
    out.push(if value.is_array() {
        json!({})
    } else {
        json!([])
    });
    out
}

/// R6: everything the inlined copy refused, the references refuse. Kn-protocol's valid and invalid
/// examples of each contract, and every valid one with each of its parts broken in turn.
#[test]
fn the_new_check_refuses_what_the_inlined_copy_refused() {
    let mut refused = 0;
    let mut stricter = 0;
    let mut compare = |what: &str,
                       old: &Value,
                       new: &Checked,
                       wrap: &dyn Fn(Value) -> Value,
                       cases: Vec<Value>| {
        let old = jsonschema::draft202012::options().build(old).unwrap();
        let mut accepted = 0;
        for case in cases {
            let was = old.is_valid(&case);
            let is = new.problems(&wrap(case.clone())).is_empty();
            assert!(was || !is, "{what}: accepted now, refused before: {case}");
            refused += usize::from(!was);
            stricter += usize::from(was && !is);
            accepted += usize::from(is);
        }
        assert!(accepted > 0, "{what}: some case is valid");
    };
    let with_mutants = |valid: Vec<Value>, more: Vec<Value>| -> Vec<Value> {
        let broken: Vec<Value> = valid.iter().flat_map(mutants).collect();
        valid.into_iter().chain(broken).chain(more).collect()
    };
    let documents = |directory: &str| -> Vec<Value> {
        examples(directory).into_iter().map(|(_, d)| d).collect()
    };
    let previewed = |definitions: Vec<Value>| -> Vec<Value> {
        definitions
            .into_iter()
            .map(|d| json!({"definition": d, "record": "ord_0000000000000000000001"}))
            .collect()
    };
    let attributes = |case: Value| json!({"attributes": case});

    compare(
        "document",
        &inlined_body("previewDocument"),
        definition("preview_document").checked(),
        &attributes,
        previewed(with_mutants(
            documents("documents/examples/valid"),
            documents("documents/examples/invalid"),
        )),
    );
    compare(
        "form",
        &inlined_body("previewFormTemplate"),
        definition("preview_form_template").checked(),
        &attributes,
        previewed(with_mutants(
            documents("documents/examples/form-template/valid"),
            documents("documents/examples/form-template/invalid"),
        )),
    );
    let list_view = json!({"name": "open-orders", "displayName": "Open", "columns": ["title", "total"],
        "filters": [{"field": "status", "op": "eq", "value": "open"},
            {"field": "total", "op": "gt", "value": 10}],
        "sort": [{"field": "title", "direction": "asc"}], "isDefault": false});
    let views = definition("create_own_list_view");
    assert_valid(&views, &list_view);
    // The collection is the relationship argument (spec p8/05 N8), before as now.
    let mut attributes_of_view = inlined_body("createOwnListView");
    attributes_of_view["properties"]
        .as_object_mut()
        .unwrap()
        .remove("collectionId");
    attributes_of_view["required"]
        .as_array_mut()
        .unwrap()
        .retain(|name| name != "collectionId");
    compare(
        "list view",
        &attributes_of_view,
        views.checked(),
        &|case| json!({"attributes": case, "relationships": {"collectionId": "col_0000000000000000000001"}}),
        with_mutants(vec![list_view], Vec::new()),
    );
    let menu = json!({"name": "mine", "displayName": "Mine", "items": [
        {"key": "work", "label": "Work", "children": [
            {"key": "orders", "label": "Orders", "route": "collection.list", "params": {"collection": "orders"}}]}]});
    compare(
        "menu",
        &inlined_body("createOwnMenu"),
        definition("create_own_menu").checked(),
        &attributes,
        with_mutants(
            vec![menu.clone(), json!({"name": "mine", "displayName": "Mine"})],
            Vec::new(),
        ),
    );

    let view: Value = serde_json::from_str(crate::view::VIEW_SCHEMA).unwrap();
    let corpus = example("ui/view-corpus.v1.json");
    let definitions: Vec<Value> = corpus["cases"]
        .as_array()
        .unwrap()
        .iter()
        .map(|case| case["definition"].clone())
        .collect();
    let first = definitions[0].clone();
    compare(
        "view",
        &schema_deref::inline(&view, "alone", &Alone(&view), TODAY).unwrap(),
        definition("show_view").checked(),
        &|case| json!({"definition": case}),
        with_mutants(vec![first], definitions),
    );

    let plan: Value = serde_json::from_str(crate::config_schema::PLAN_SCHEMA).unwrap();
    let mut items = plan["$defs"]["PlanRequestAttributes"]["properties"]["items"].clone();
    items = schema_deref::inline(&items, "alone", &Alone(&plan), TODAY).unwrap();
    compare(
        "config",
        &items,
        definition("plan_config").checked(),
        &|case| json!({"items": case}),
        with_mutants(
            vec![
                json!([{"configType": "global-picklists", "content": {"name": "a", "values": [{"value": "low"}]}}]),
            ],
            Vec::new(),
        ),
    );
    assert!(refused > 1_000, "{refused}");
    assert!(stricter > 0, "a wrong nested value is refused now");
}

fn assert_valid(definition: &Definition, attributes: &Value) {
    let arguments = json!({"attributes": attributes,
        "relationships": {"collectionId": "col_0000000000000000000001"}});
    let problems = definition.checked().problems(&arguments);
    assert!(problems.is_empty(), "{problems:?}");
}

/// R6: the inlined copy ended at the first recursion, so a wrong block inside a block passed.
#[test]
fn a_wrong_block_in_a_nested_block_is_refused() {
    let when = json!({"path": "total", "op": "gt", "value": 1});
    let document = |block: Value| {
        json!({"key": "x", "label": "X", "collection": "orders", "body": [
            {"type": "if", "when": when, "then": [{"type": "if", "when": when, "then": [block]}]}]})
    };
    let given = |block: Value| json!({"definition": document(block), "record": "ord_0000000000000000000001"});
    let wrong = given(json!({"type": "typst", "source": "x"}));
    let old = jsonschema::draft202012::options()
        .build(&inlined_body("previewDocument"))
        .unwrap();
    let tool = definition("preview_document");
    let problems = |case: &Value| tool.checked().problems(&json!({"attributes": case}));
    assert!(old.is_valid(&wrong), "today it passes");
    let found = problems(&wrong);
    assert_eq!(
        found[0].0, "/attributes/definition/body/0/then/0/then/0/type",
        "{found:?}"
    );
    let right = given(json!({"type": "spacer", "height": 4}));
    assert!(problems(&right).is_empty(), "{:?}", problems(&right));
}

/// R6: no call compiles a packaged contract again, whoever makes it.
#[test]
fn each_schema_is_compiled_once() {
    let arguments = json!({"attributes": {"definition": {}, "record": "x"}});
    let compiled = || COMPILED.with(std::cell::Cell::get);
    let before = compiled();
    for _ in 0..5 {
        // A new definition each time, as each call has.
        assert!(
            !definition("preview_document")
                .checked()
                .problems(&arguments)
                .is_empty()
        );
    }
    assert_eq!(compiled() - before, 1);
}

/// R7: one whole list, from nothing kept, allocates less than one inlined copy did.
#[test]
fn the_list_never_builds_an_inlined_copy() {
    for address in Address::ALL {
        // The contracts themselves are read before.
        let every = budget_definitions(&settings(address), &[], 1);
        let list = || -> (usize, (usize, String)) {
            let mut all = 0;
            let mut worst = (0, String::new());
            for definition in &every {
                let region = crate::catalog::tests::alloc_probe::region();
                let listed = listed_at(definition, DEFAULT_MAX_LISTED_TOOL_BYTES);
                let allocated = region.change().bytes_allocated;
                drop(listed);
                all += allocated;
                if allocated > worst.0 {
                    worst = (allocated, definition.name().to_owned());
                }
            }
            (all, worst)
        };
        // The first list of the process reads each contract once; the next ones copy what it kept.
        let (first, worst) = list();
        let (next, _) = list();
        assert!(worst.0 < 500_000, "{worst:?}");
        assert!(first < 4_000_000, "{first}");
        assert!(next < 2_000_000, "{next}");
    }
}

// --- R9, R23 --------------------------------------------------------------------------------------

/// R9: an argument that is a plain object with a pointer to its own describing tool is a contract
/// that is short already.
#[test]
fn a_plain_object_is_left_as_it_is() {
    let plain = json!({"type": "object",
        "description": "The definition. Call describe_report_format for its format."});
    let tool = json!({"name": "preview_report", "inputSchema": {"type": "object",
        "properties": {"definition": plain, "page": {"type": "integer"}}}});
    let definition = Definition::own(tool.clone());
    for limit in [2_048, DEFAULT_MAX_LISTED_TOOL_BYTES] {
        assert_eq!(listed_at(&definition, limit), tool);
    }
    let mut large = tool;
    large["inputSchema"]["properties"]["page"] =
        tool_of(&[("page", 8_000)])["inputSchema"]["properties"]["page"].clone();
    let listed = listed_at(&Definition::own(large), DEFAULT_MAX_LISTED_TOOL_BYTES);
    assert!(is_short_at(&listed, "page"));
    assert_eq!(listed["inputSchema"]["properties"]["definition"], plain);
}

#[test]
fn no_tool_declares_an_output_schema() {
    for definition in every_definition() {
        assert!(
            definition.whole().get("outputSchema").is_none(),
            "{}",
            definition.name()
        );
    }
}

/// R8: a value no branch admits is not told that only the constant branch would do.
#[test]
fn a_union_with_one_constant_keeps_its_own_message() {
    let schema = json!({
        "type": "object",
        "properties": {
            "to": {"oneOf": [{"type": "integer", "minimum": 1}, {"const": "current"}]}
        }
    });
    let problems = problems(&schema, &json!({"to": "2"}));
    let [(pointer, detail)] = problems.as_slice() else {
        panic!("{problems:?}");
    };
    assert_eq!(pointer, "/to");
    assert!(detail.contains("oneOf"), "{detail}");
    assert!(!detail.contains("was expected"), "{detail}");
}
