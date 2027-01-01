//! The operation tools' tests (kn-dev spec p8/05 → Test map C1–C8; p8/06 → Test map R17).

#![allow(clippy::unwrap_used, clippy::expect_used)]

use super::*;
use crate::automation::tests::permissions;
use crate::automation::{AUTOMATION_TOOL_NAMES, MANAGE_WORKFLOWS, MODULE_ACTION};
use crate::catalog::TOOL_NAMES;
use crate::catalog::tests::definition;
use crate::platform::ApiError;
use crate::tools::INVALID_ARGUMENT;
use crate::tools::tests::Fake;
use http::StatusCode;

const UUID: &str = "0190f5c4-1111-7000-8000-000000000001";

const FLOW_RUN_ID: &str = "frn_02y92jMBzpuyVNAm2mKVwk";
const FLOW_SIGNAL_ID: &str = "fsi_02y92jMBzpuyVNAm2mKVwk";
const COLLECTION_ID: &str = "col_02y92jMBzpuyVNAm2mKVwk";

/// Every entry of `agent-tools.json`, each of which parses.
fn all() -> Vec<&'static Operation> {
    ALL.iter()
        .map(|op| op.as_ref().unwrap_or_else(|e| panic!("{e}")))
        .collect()
}

fn op(operation_id: &str) -> &'static Operation {
    all()
        .into_iter()
        .find(|op| op.operation_id == operation_id)
        .unwrap_or_else(|| panic!("{operation_id} is not in agent-tools.json"))
}

/// A catalog of `orders` (every action) and `notes` (read only), and a system collection.
fn catalog(system: &[&str]) -> Catalog {
    catalog_with(permissions(system, objects()))
}

fn objects() -> Value {
    json!({
        "orders": {"canCreate": true, "canRead": true, "canEdit": true, "canDelete": true},
        "notes": {"canCreate": false, "canRead": true, "canEdit": false, "canDelete": false}
    })
}

fn catalog_with(permissions: Value) -> Catalog {
    Catalog::of(
        &[
            definition("orders", false, json!({})),
            definition("notes", false, json!({})),
            definition("users", true, json!({})),
        ],
        &permissions,
        500,
    )
}

/// Every system permission a gate names: a caller who holds every gate.
const EVERY_GATE: [&str; 17] = [
    "VIEW_SETUP",
    "CUSTOMIZE_APPLICATION",
    MANAGE_WORKFLOWS,
    "GENERATE_DOCUMENTS",
    "CREATE_REPORTS",
    "SHARE_REPORTS",
    "KN_FILES__USE",
    "MANAGE_APPROVALS",
    "VIEW_CREDENTIALS",
    "MANAGE_CREDENTIALS",
    "MANAGE_MODULES",
    "MANAGE_SANDBOXES",
    "MANAGE_USERS",
    "MANAGE_CONNECTED_APPS",
    "VIEW_EMAIL_LOG",
    "SEND_EMAIL",
    "KN_OBSERVABILITY__READ",
];

/// The operation tools of both addresses (kn-dev spec p8/41 R15): a gate is the same on either.
fn listed(catalog: &Catalog, limits: &Limits) -> Vec<&'static str> {
    Address::ALL
        .into_iter()
        .flat_map(|address| Operations::of(&catalog.clone().at(address), limits).names())
        .collect()
}

fn input_of(operations: &Operations, name: &str) -> Value {
    operations.tool(name).unwrap()["inputSchema"].clone()
}

/// The MCP snake_case of an `operationId`, as kn-protocol's `snakeCase` writes it.
fn snake(operation_id: &str) -> String {
    let chars: Vec<char> = operation_id.chars().collect();
    let mut out = String::new();
    for (i, c) in chars.iter().enumerate() {
        if c.is_ascii_uppercase() && i > 0 {
            let before = chars[i - 1];
            let next_lower = chars.get(i + 1).is_some_and(char::is_ascii_lowercase);
            if before.is_ascii_lowercase()
                || before.is_ascii_digit()
                || (before.is_ascii_uppercase() && next_lower)
            {
                out.push('_');
            }
        }
        out.push(if *c == '-' {
            '_'
        } else {
            c.to_ascii_lowercase()
        });
    }
    out
}

/// A synthetic entry of `agent-tools.json`.
fn entry(tag: Value, path: &str, method: &str, parameters: Value, body: Option<Value>) -> Value {
    json!({
        "name": "widget_tool", "operationId": "widgetTool", "server": TENANT_SERVER,
        "method": method, "path": path, "file": "openapi/core/widgets.yaml", "tag": tag,
        "summary": "A widget.", "description": "", "parameters": parameters,
        "body": body.map(|schema| json!({"mediaType": JSON_API, "required": true, "schema": schema})),
        "success": 200, "successMediaType": JSON_API
    })
}

// --- C1, C2 ---------------------------------------------------------------------------------------

/// C1 (with p8/06 R18, p8/05 C9): only `/{tenantSlug}` operations under `/api/`, kn-identity's
/// issuer base below `/{slug}/`, and the `GET` reads of a module the manifest consents to in
/// `moduleRoutes` are generated; another module route and `/{slug}/modules/` never are. The issuer
/// base's `slug` is never an argument: the caller's tenant fills it.
#[test]
fn other_servers_are_never_generated() {
    for op in all() {
        let consented = op
            .module
            .as_ref()
            .is_some_and(|m| CONSENTED_MODULES.contains(m));
        if op.server != TENANT_SERVER && op.server != ISSUER_SERVER && !consented {
            assert_ne!(op.exclusion(), None, "{} on {}", op.operation_id, op.server);
            assert!(!op.drafted(), "{}", op.operation_id);
        }
    }
    for op in GENERATED.iter().chain(DRAFTS.iter()) {
        match op.server.as_str() {
            TENANT_SERVER => assert!(op.path.starts_with("/api/"), "{}", op.path),
            server if server.starts_with(MODULE_SERVER_PREFIX) => {
                assert!(
                    CONSENTED_MODULES.contains(op.module.as_deref().unwrap()),
                    "{}",
                    op.name
                );
                assert_eq!(
                    (op.method.clone(), op.tier),
                    (Method::GET, Tier::Read),
                    "{}",
                    op.name
                );
                assert!(!op.drafted(), "{}", op.name);
            }
            ISSUER_SERVER => {
                assert!(op.path.starts_with("/{slug}/"), "{}", op.path);
                assert!(!op.path.starts_with("/{slug}/modules/"), "{}", op.path);
                assert!(
                    op.input()["properties"].get("slug").is_none(),
                    "{}",
                    op.name
                );
            }
            other => panic!("{}: {other}", op.name),
        }
    }
    let grants = generated("list_connected_app_grants").expect("an issuer read is generated");
    let request = request_of(grants, &json!({"filter": {"active": true}})).unwrap();
    assert_eq!(
        (request.base, request.segments.clone()),
        (Base::Issuer, vec!["connected-app-grants".to_owned()])
    );
    let components = Map::new();
    let tag = json!({"expose": "tool", "tier": "read", "gate": "none", "toolset": "me"});
    let slug =
        json!([{"name": "slug", "in": "path", "required": true, "schema": {"type": "string"}}]);
    let mut issuer = entry(tag.clone(), "/{slug}/widgets", "GET", slug.clone(), None);
    issuer["server"] = json!("{issuer}");
    let issuer = Operation::of(&issuer, &components).unwrap();
    assert_eq!(issuer.exclusion(), None);
    assert!(issuer.input()["properties"].get("slug").is_none());
    let mut modules = entry(tag.clone(), "/{slug}/modules/kn-files/x", "GET", slug, None);
    modules["server"] = json!("{issuer}");
    assert_eq!(
        Operation::of(&modules, &components).unwrap().exclusion(),
        Some(Exclusion::Server)
    );
    let mut module = entry(tag.clone(), "/widgets", "GET", json!([]), None);
    module["server"] = json!("/{tenantSlug}/modules/kn-files");
    assert_eq!(
        Operation::of(&module, &components).unwrap().exclusion(),
        None
    );
    module["server"] = json!("/{tenantSlug}/modules/acc-crm");
    assert_eq!(
        Operation::of(&module, &components).unwrap().exclusion(),
        Some(Exclusion::Server),
        "a module the manifest does not consent to"
    );
    let mut write = entry(
        json!({"expose": "tool", "tier": "write", "gate": "none", "toolset": "files"}),
        "/widgets",
        "POST",
        json!([]),
        None,
    );
    write["server"] = json!("/{tenantSlug}/modules/kn-files");
    assert_eq!(
        Operation::of(&write, &components).unwrap().exclusion(),
        Some(Exclusion::Server),
        "only a GET read of a module route"
    );
    let mut bytes = entry(tag, "/api/widgets/{id}/pdf", "GET", json!([]), None);
    bytes["successMediaType"] = json!("application/pdf");
    assert_eq!(
        Operation::of(&bytes, &components).unwrap().exclusion(),
        Some(Exclusion::Server),
        "bytes come only from a module route"
    );
}

/// C9 (p8/06 R7): the manifest consents to kn-files' and kn-observability's routes, their reads
/// are generated, and a call is one `GET` below `/{slug}/modules/<id>/`.
#[test]
fn consented_module_reads_are_generated() {
    assert_eq!(
        CONSENTED_MODULES
            .iter()
            .map(String::as_str)
            .collect::<Vec<_>>(),
        ["kn-files", "kn-observability"]
    );
    for name in [
        "list_attachments",
        "get_attachment",
        "get_attachment_content",
        "list_logs",
        "list_requests",
        "get_request",
        "list_request_spans",
        "get_request_span",
        "list_metric_endpoints",
        "list_metric_series",
        "get_metric_summary",
    ] {
        assert!(generated(name).is_some(), "{name}");
    }
    assert!(generated("get_attachment_content").unwrap().blob);
    assert!(!generated("get_attachment").unwrap().blob);
    for id in [
        "deleteAttachment",
        "createAttachment",
        "createAttachmentDownloadLink",
    ] {
        if let Some(found) = all().into_iter().find(|op| op.operation_id == id) {
            assert_ne!(found.exclusion(), None, "{id}");
        }
    }
    let list = request_of(
        generated("list_attachments").unwrap(),
        &json!({"filter": {"collection": "orders", "record": "o 1"}}),
    )
    .unwrap();
    assert_eq!(
        (list.method.clone(), list.base, list.segments.clone()),
        (
            Method::GET,
            Base::Module,
            vec!["kn-files".to_owned(), "attachments".to_owned()]
        )
    );
    assert_eq!(
        list.query,
        [
            ("filter[collection]".to_owned(), "orders".to_owned()),
            ("filter[record]".to_owned(), "o 1".to_owned()),
        ]
    );
    let span = request_of(
        generated("get_request_span").unwrap(),
        &json!({"traceId": "0af7651916cd43dd8448eb211c80319c", "spanId": "b7ad6b7169203331"}),
    )
    .unwrap();
    assert_eq!(
        span.segments,
        [
            "kn-observability",
            "requests",
            "0af7651916cd43dd8448eb211c80319c",
            "spans",
            "b7ad6b7169203331"
        ]
    );
}

/// C2: an unclaimed operation's name is no hand-written tool's and no module action's (which have a
/// `.`), and no two generated tools share one.
#[test]
fn generated_names_never_collide() {
    let mut seen = std::collections::BTreeSet::new();
    for op in GENERATED.iter() {
        assert!(seen.insert(op.name.clone()), "{} twice", op.name);
        assert!(!TOOL_NAMES.contains(&op.name.as_str()), "{}", op.name);
        assert!(
            !AUTOMATION_TOOL_NAMES.contains(&op.name.as_str()),
            "{}",
            op.name
        );
        assert!(!crate::automation::is_action_name(&op.name), "{}", op.name);
        assert_ne!(op.name, MODULE_ACTION);
    }
    for (tool, _) in CLAIMS {
        assert!(generated(tool).is_none(), "{tool}");
    }
}

/// C2: each name is its `operationId` in snake_case, and each title is the summary.
#[test]
fn names_are_snake_case_operation_ids() {
    assert_eq!(op("listRecordVersions").name, "list_record_versions");
    for op in all() {
        assert_eq!(op.name, snake(&op.operation_id), "{}", op.operation_id);
        assert!(op.title.chars().count() <= MAX_TITLE_CHARS);
    }
    for op in GENERATED.iter() {
        assert!(!op.title.is_empty(), "{}", op.name);
    }
}

/// C2: read is read-only and idempotent; a write's `destructiveHint` is the tag's, else the
/// method's (`PATCH`, `DELETE`); only a `PATCH` is idempotent; every tool is closed-world.
#[test]
fn annotations_follow_tier_method_and_destructive() {
    let hints = |id: &str| op(id).annotations();
    assert_eq!(
        hints("getRecordVersion"),
        json!({"readOnlyHint": true, "idempotentHint": true, "openWorldHint": false})
    );
    let revert = hints("revertRecord");
    assert_eq!(
        (
            revert["destructiveHint"].clone(),
            revert["idempotentHint"].clone()
        ),
        (json!(true), json!(false)),
        "the tag overrides a POST"
    );
    let signal = hints("createFlowSignal");
    assert_eq!(signal["destructiveHint"], true, "a signal resumes a run");
    let cancel = hints("cancelFlowRun");
    assert_eq!(
        (
            cancel["destructiveHint"].clone(),
            cancel["idempotentHint"].clone()
        ),
        (json!(true), json!(true))
    );
    let delete = hints("deleteOwnMenu");
    assert_eq!(
        (
            delete["destructiveHint"].clone(),
            delete["idempotentHint"].clone()
        ),
        (json!(true), json!(false))
    );
    let create = hints("createOwnMenu");
    assert_eq!(
        (
            create["destructiveHint"].clone(),
            create["readOnlyHint"].clone()
        ),
        (json!(false), json!(false))
    );
    for op in GENERATED.iter() {
        assert_eq!(op.annotations()["openWorldHint"], false);
    }
}

// --- C3 -------------------------------------------------------------------------------------------

/// C3 (kn-dev spec p8/41 R6): no generated schema has a top-level combinator; each is a closed object
/// whose required members are its properties.
#[test]
fn schemas_are_closed_objects() {
    for op in GENERATED.iter().chain(DRAFTS.iter()) {
        let input = op.input();
        assert_eq!(
            input["properties"].get("note").is_some(),
            op.tier == Tier::Plan,
            "{}: note is the draft's",
            op.name
        );
        for keyword in crate::config_schema::TOP_LEVEL_COMBINATORS {
            assert!(input.get(keyword).is_none(), "{}: {keyword}", op.name);
        }
        assert_eq!(input["type"], "object");
        assert_eq!(input["additionalProperties"], false);
        for name in input["required"].as_array().into_iter().flatten() {
            assert!(
                input["properties"].get(name.as_str().unwrap()).is_some(),
                "{}: {name}",
                op.name
            );
        }
        assert!(
            jsonschema::draft202012::options().build(input).is_ok(),
            "{}",
            op.name
        );
    }
}

/// C3: each path parameter is a required property of its name.
#[test]
fn path_params_required() {
    let version = op("getRecordVersion").input();
    assert_eq!(version["required"], json!(["collection", "id", "version"]));
    assert_eq!(version["properties"]["version"]["type"], "string");
    let signal = op("getFlowSignal").input();
    assert!(
        signal["required"]
            .as_array()
            .unwrap()
            .contains(&json!("id"))
    );
}

/// C3: the JSON:API families from the operation's family parameters.
#[test]
fn families_from_family_parameters() {
    let signals = op("listFlowSignals").input();
    let props = &signals["properties"];
    assert_eq!(
        props["filter"]["properties"]
            .as_object()
            .unwrap()
            .keys()
            .collect::<Vec<_>>(),
        ["run", "status"]
    );
    assert_eq!(props["filter"]["additionalProperties"], false);
    assert_eq!(props["sort"]["type"], "array");
    assert_eq!(
        props["fields"]["type"], "object",
        "fields[{{type}}] without a collection: by type"
    );
    assert_eq!(
        props["page"]["properties"]
            .as_object()
            .unwrap()
            .keys()
            .collect::<Vec<_>>(),
        ["number", "size"]
    );
    // `filter[recordId][eq]`: an operator object.
    let history = op("listCollectionVersions").input();
    assert!(
        history
            .pointer("/properties/filter/properties/recordId/properties/eq")
            .is_some(),
        "{history}"
    );
    assert!(
        history["properties"].get("sort").is_none(),
        "no sort is admitted"
    );
    // A required filter parameter makes filter and its member required.
    let documents = op("listDocuments").input();
    assert!(
        documents["required"]
            .as_array()
            .unwrap()
            .contains(&json!("filter")),
        "{documents}"
    );
    // A plain query parameter is a property of its name.
    let diff = op("diffRecordVersions").input();
    assert!(diff["properties"].get("fromVersion").is_some());
    assert!(
        diff["properties"].get("If-Match").is_none(),
        "headers are not arguments"
    );
}

/// C3: a templated filter is spec p5/14 C12's open `filter`, with its description and its
/// translation.
#[test]
fn templated_families_reuse_p5_14_filter() {
    let aggregate = op("aggregateRecords").input();
    let records = catalog(&[])
        .checked(crate::catalog::LIST_RECORDS)
        .unwrap()
        .whole();
    assert_eq!(
        aggregate["properties"]["filter"],
        records["properties"]["filter"]
    );
    let request = request_of(
        op("aggregateRecords"),
        &json!({"collection": "orders", "id": UUID, "filter": {"status": "OPEN", "total": {"gt": 3}}, "groupBy": "status"}),
    )
    .unwrap();
    let mut query = request.query.clone();
    query.sort();
    assert_eq!(
        query,
        [
            ("filter[status]".to_owned(), "OPEN".to_owned()),
            ("filter[total][gt]".to_owned(), "3".to_owned()),
            ("groupBy".to_owned(), "status".to_owned()),
        ]
    );
}

/// C3: a JSON:API body is `attributes` and `relationships`; kn-mcp builds the linkage from the
/// schema's `type` const.
#[test]
fn body_as_attributes_and_relationships() {
    let signal = op("createFlowSignal");
    let input = signal.input();
    assert_eq!(input["required"], json!(["attributes", "relationships"]));
    assert_eq!(
        input["properties"]["relationships"]["required"],
        json!(["run"])
    );
    assert!(
        input["properties"]["attributes"]["properties"]
            .get("name")
            .is_some()
    );
    let request = request_of(
        signal,
        &json!({"attributes": {"name": "go"}, "relationships": {"run": FLOW_RUN_ID}}),
    )
    .unwrap();
    assert_eq!(request.method, Method::POST);
    assert_eq!(request.segments, ["flow-signals"]);
    assert_eq!(
        request.body,
        Some(
            json!({"data": {"type": "flow-signals", "attributes": {"name": "go"},
            "relationships": {"run": {"data": {"type": "flow-runs", "id": FLOW_RUN_ID}}}}})
        )
    );
    // A body the contract refuses is INVALID_ARGUMENT at the argument's pointer.
    let refused = request_of(
        signal,
        &json!({"attributes": {"name": "Not A Name"}, "relationships": {"run": FLOW_RUN_ID}}),
    )
    .unwrap_err();
    assert_eq!(refused.structured["errors"][0]["code"], INVALID_ARGUMENT);
    assert_eq!(
        refused.structured["errors"][0]["source"]["pointer"],
        "/attributes/name"
    );
}

/// C3, §10 N8: a reference field that the generated attributes schema also lists (required) is a
/// relationship argument only: absent from `attributes`, and a body with the relationship passes
/// the check.
#[test]
fn reference_attributes_are_relationships() {
    let view = op("createOwnListView");
    let input = view.input();
    let attributes = &input["properties"]["attributes"];
    assert!(
        attributes["properties"].get("collectionId").is_none(),
        "{attributes}"
    );
    let required = attributes["required"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    assert!(!required.contains(&json!("collectionId")), "{attributes}");
    assert!(
        input["properties"]["relationships"]["properties"]
            .get("collectionId")
            .is_some()
    );
    let request = request_of(
        view,
        &json!({"attributes": {"name": "mine", "displayName": "Mine", "columns": ["title"]},
            "relationships": {"collectionId": COLLECTION_ID}}),
    )
    .unwrap();
    assert_eq!(
        request.body.unwrap()["data"]["relationships"]["collectionId"],
        json!({"data": {"type": "collections", "id": COLLECTION_ID}})
    );
}

/// C3: `data` is found through an `allOf`: the members' properties merged, their `required`
/// joined; a to-many relationship is an array of ids.
#[test]
fn body_through_all_of() {
    let components = json!({
        "w.json#/$defs/data": {"type": "object", "required": ["type"], "properties": {"type": {"const": "widgets"}}},
        "w.json#/$defs/more": {"type": "object", "required": ["attributes"], "properties": {
            "attributes": {"type": "object", "properties": {"name": {"type": "string"}}},
            "relationships": {"type": "object", "properties": {"parts": {"type": "object", "properties": {"data": {"type": "array", "items": {"type": "object", "properties": {"type": {"const": "parts"}, "id": {"type": "string"}}}}}}}}
        }}
    });
    let body = json!({"type": "object", "properties": {"data": {"allOf": [{"$ref": "w.json#/$defs/data"}, {"$ref": "w.json#/$defs/more"}]}}});
    let tag = json!({"expose": "tool", "tier": "write", "gate": "none", "toolset": "me"});
    let op = Operation::of(
        &entry(tag, "/api/widgets", "POST", json!([]), Some(body)),
        components.as_object().unwrap(),
    )
    .unwrap();
    assert_eq!(op.input()["required"], json!(["attributes"]));
    assert_eq!(
        op.input()["properties"]["relationships"]["properties"]["parts"]["type"],
        "array"
    );
    let request = request_of(
        &op,
        &json!({"attributes": {"name": "w"}, "relationships": {"parts": [UUID]}}),
    )
    .unwrap();
    assert_eq!(
        request.body.unwrap()["data"],
        json!({"type": "widgets", "attributes": {"name": "w"}, "relationships": {"parts": {"data": [{"type": "parts", "id": UUID}]}}})
    );
}

/// C3: a body whose `data.type` is not a `const` adds a required `type` argument with its enum.
#[test]
fn non_const_type_is_an_argument() {
    let body = json!({"type": "object", "properties": {"data": {"type": "object", "required": ["type"], "properties": {
        "type": {"enum": ["widgets", "gadgets"]}, "attributes": {"type": "object"}}}}});
    let tag = json!({"expose": "tool", "tier": "write", "gate": "none", "toolset": "me"});
    let op = Operation::of(
        &entry(tag, "/api/widgets", "POST", json!([]), Some(body)),
        &Map::new(),
    )
    .unwrap();
    assert_eq!(
        op.input()["properties"]["type"]["enum"],
        json!(["widgets", "gadgets"])
    );
    assert!(
        op.input()["required"]
            .as_array()
            .unwrap()
            .contains(&json!("type"))
    );
    let request = request_of(&op, &json!({"type": "gadgets", "attributes": {}})).unwrap();
    assert_eq!(request.body.unwrap()["data"]["type"], "gadgets");
}

// --- C4 -------------------------------------------------------------------------------------------

/// C4: a `none` gate is listed for every caller who reaches kn-mcp.
#[test]
fn gate_none() {
    let nobody = catalog_with(json!({"systemPermissions": {}, "objectPermissions": {}}));
    let names = listed(&nobody, &Limits::default());
    for tool in [
        "get_me",
        "get_my_permissions",
        "get_approval_assignment",
        "decide_approval_assignment",
        "list_documents",
        "create_own_list_view",
    ] {
        assert!(names.contains(&tool), "{tool}");
    }
}

/// C4: a system gate is listed only when `systemPermissions[<p>] === true`.
#[test]
fn gate_system() {
    let member = listed(&catalog(&[]), &Limits::default());
    let admin = listed(&catalog(&EVERY_GATE), &Limits::default());
    for tool in [
        "list_flow_signals",
        "cancel_flow_run",
        "get_config_graph",
        "create_formula_check",
        "generate_document",
    ] {
        assert!(!member.contains(&tool), "{tool}");
        assert!(admin.contains(&tool), "{tool}");
    }
    let off = catalog_with(
        json!({"systemPermissions": {"MANAGE_WORKFLOWS": false}, "objectPermissions": {}}),
    );
    assert!(!listed(&off, &Limits::default()).contains(&"cancel_flow_run"));
}

/// C4: a named collection gate reads `objectPermissions[<collection>][<action>]`; a missing entry
/// reads as allowed.
#[test]
fn gate_collection_action() {
    let held = json!({"objectPermissions": {"orders": {"canRead": true, "canEdit": false}}});
    assert!(holds_action(&held, "orders", Action::Read));
    assert!(!holds_action(&held, "orders", Action::Edit));
    assert!(
        holds_action(&held, "elsewhere", Action::Delete),
        "a missing entry reads as allowed"
    );
    assert_eq!(
        Gate::of(&json!({"collection": "orders", "action": "edit"})),
        Some(Gate {
            system: None,
            collection: Some((GateCollection::Named("orders".into()), Action::Edit))
        })
    );
    assert_eq!(
        Gate::of(&json!({"collection": "orders"})),
        None,
        "a collection needs its action"
    );
    assert_eq!(Gate::of(&json!("all")), None);
}

/// C4: a `{collection}` gate is the `collection` argument's enum: the user collections whose action
/// the meet holds.
#[test]
fn collection_template_gate_is_an_enum() {
    let operations = Operations::of(&catalog(&[]), &Limits::default());
    let enum_of =
        |name: &str| input_of(&operations, name)["properties"]["collection"]["enum"].clone();
    assert_eq!(enum_of("revert_record"), json!(["orders"]), "edit");
    assert_eq!(
        enum_of("list_record_versions"),
        json!(["notes", "orders"]),
        "read; no system collection"
    );
    // The platform still decides each call: an argument outside the enum sends nothing.
    assert_eq!(
        op("revertRecord").gate.collection,
        Some((GateCollection::PathParameter, Action::Edit))
    );
}

/// C4 (with p8/06 R4, R17): a `read` operation's system gate also passes on the read-only set; a
/// write's never does; a draft's passes on either (R9's union).
#[test]
fn gate_passes_on_read_only_for_reads() {
    let admin = catalog_with(json!({
        "systemPermissions": {},
        "readOnlySystemPermissions": {"MANAGE_SANDBOXES": true, "MANAGE_CONNECTED_APPS": true},
        "objectPermissions": {}
    }));
    let names = listed(&admin, &Limits::default());
    for tool in [
        "list_sandboxes",
        "get_sandbox",
        "list_connected_app_grants",
        "draft_refresh_sandbox",
        "draft_revoke_connected_app_grant",
    ] {
        assert!(names.contains(&tool), "{tool}");
    }
    assert!(
        !names.contains(&"list_credentials"),
        "VIEW_CREDENTIALS is not held"
    );
    let none = catalog_with(json!({"systemPermissions": {}, "objectPermissions": {}}));
    let names = listed(&none, &Limits::default());
    assert!(!names.contains(&"list_sandboxes"));
    assert!(!names.contains(&"draft_refresh_sandbox"));
    assert!(names.contains(&"list_operation_plans"), "gate none");
    let read_only = catalog_with(json!({
        "systemPermissions": {},
        "readOnlySystemPermissions": {"MANAGE_WORKFLOWS": true},
        "objectPermissions": {}
    }));
    let names = listed(&read_only, &Limits::default());
    assert!(names.contains(&"list_flow_signals"));
    assert!(
        !names.contains(&"cancel_flow_run"),
        "a write consults systemPermissions only"
    );
    assert!(!names.contains(&"create_flow_signal"));
}

/// C4: a tool whose collection enum would be empty is left out.
#[test]
fn empty_enum_drops_the_tool() {
    let readers = catalog_with(permissions(
        &[],
        json!({
            "orders": {"canCreate": false, "canRead": true, "canEdit": false, "canDelete": false},
            "notes": {"canCreate": false, "canRead": true, "canEdit": false, "canDelete": false}
        }),
    ));
    let names = listed(&readers, &Limits::default());
    assert!(!names.contains(&"revert_record"));
    assert!(names.contains(&"list_record_versions"));
}

// --- C5 -------------------------------------------------------------------------------------------

/// C5: one request from the arguments: path parameters into the path, the families and plain
/// parameters as their JSON:API query, the body with the path's `id`.
#[test]
fn request_from_arguments() {
    let history = request_of(
        op("listCollectionVersions"),
        &json!({"collection": "orders", "filter": {"recordId": {"eq": UUID}}, "page": {"number": 2, "size": 5}}),
    )
    .unwrap();
    assert_eq!(history.method, Method::GET);
    assert_eq!(history.segments, ["orders", "_history"]);
    assert_eq!(
        history.query,
        [
            ("filter[recordId][eq]".to_owned(), UUID.to_owned()),
            ("page[number]".to_owned(), "2".to_owned()),
            ("page[size]".to_owned(), "5".to_owned()),
        ]
    );
    let diff = request_of(op("diffRecordVersions"), &json!({"collection": "orders", "id": "Order 7/A", "fromVersion": "1", "toVersion": "current"})).unwrap();
    assert_eq!(
        diff.segments,
        ["orders", "Order 7/A", "_diff"],
        "the client percent-encodes each segment"
    );
    assert!(
        diff.query
            .contains(&("fromVersion".to_owned(), "1".to_owned()))
    );
    let revert = request_of(
        op("revertRecord"),
        &json!({"collection": "orders", "id": UUID, "attributes": {"version": 1}}),
    )
    .unwrap();
    assert_eq!(revert.segments, ["orders", UUID, "_revert"]);
    assert_eq!(
        revert.body,
        Some(json!({"data": {"type": "metadata-reverts", "attributes": {"version": 1}}})),
        "no data.id: the revert refuses one"
    );
    let cancel = request_of(
        op("cancelFlowRun"),
        &json!({"id": FLOW_RUN_ID, "attributes": {"status": "CANCELLED"}}),
    )
    .unwrap();
    assert_eq!(cancel.method, Method::PATCH);
    assert_eq!(
        cancel.body,
        Some(
            json!({"data": {"type": "flow-runs", "id": FLOW_RUN_ID, "attributes": {"status": "CANCELLED"}}})
        )
    );
    let fields = request_of(
        op("getFlowSignal"),
        &json!({"id": FLOW_SIGNAL_ID, "fields": {"flow-signals": ["name", "status"]}}),
    )
    .unwrap();
    assert_eq!(
        fields.query,
        [("fields[flow-signals]".to_owned(), "name,status".to_owned())]
    );
}

async fn call_as_admin(fake: &Fake, name: &str, arguments: Value) -> ToolResult {
    let catalog = catalog(&EVERY_GATE).at(crate::fixture::address_of(name));
    let operations = Operations::of(&catalog, &Limits::default());
    call(
        &operations,
        fake,
        name,
        &arguments,
        1_048_576,
        &Metrics::global(),
    )
    .await
    .unwrap()
}

/// C5: a `204` is `{done: {operation, id}}`.
#[tokio::test]
async fn no_content_is_done() {
    let fake = Fake::new(vec![Ok(Value::Null)]);
    let result = call_as_admin(&fake, "delete_own_menu", json!({"id": UUID})).await;
    assert!(!result.is_error, "{:?}", result.structured);
    assert_eq!(
        result.structured,
        json!({"done": {"operation": "deleteOwnMenu", "id": UUID}})
    );
    let sent = fake.requests.lock().unwrap().clone();
    assert_eq!(
        (sent[0].method.clone(), sent[0].segments.clone()),
        (
            Method::DELETE,
            vec!["me".to_owned(), "ui-menus".to_owned(), UUID.to_owned()]
        )
    );
}

fn file(content_type: Option<&str>, body: &'static [u8]) -> kn_module::client::ModuleBytes {
    kn_module::client::ModuleBytes {
        content_type: content_type.map(str::to_owned),
        body: bytes::Bytes::from_static(body),
    }
}

/// C5: a non-JSON success is one embedded `resource`: base64 `blob`, `mimeType` the answer's
/// `Content-Type` exactly, `uri` `kn://operations/<operationId>/<id>`; `structuredContent` is
/// `{mediaType, bytes}`; the bytes are read with the bound `floor(max-result-bytes × 3 / 4)`.
#[tokio::test]
async fn binary_is_a_blob_with_the_answers_content_type() {
    let fake = Fake::with_blobs(vec![Ok(file(
        Some("text/html; charset=utf-8"),
        b"<b>hi</b>",
    ))]);
    let result = call_as_admin(&fake, "get_attachment_content", json!({"id": UUID})).await;
    assert!(!result.is_error, "{:?}", result.structured);
    assert_eq!(
        result.structured,
        json!({"mediaType": "text/html; charset=utf-8", "bytes": 9})
    );
    let shown = result.to_json();
    assert_eq!(
        shown["content"],
        json!([{"type": "resource", "resource": {
            "uri": format!("kn://operations/getAttachmentContent/{UUID}"),
            "mimeType": "text/html; charset=utf-8",
            "blob": "PGI+aGk8L2I+",
        }}])
    );
    let sent = fake.requests.lock().unwrap().clone();
    assert_eq!(
        (
            sent[0].method.clone(),
            sent[0].base,
            sent[0].segments.clone()
        ),
        (
            Method::GET,
            Base::Module,
            vec![
                "kn-files".to_owned(),
                "attachments".to_owned(),
                UUID.to_owned(),
                "content".to_owned()
            ]
        )
    );
    assert_eq!(*fake.bounds.lock().unwrap(), [786_432]);
    assert_eq!(blob_bound(1_048_576), 786_432);
    assert_eq!(blob_bound(65_537), 49_152);
    let untyped = Fake::with_blobs(vec![Ok(file(None, b"x"))]);
    let result = call_as_admin(&untyped, "get_attachment_content", json!({"id": UUID})).await;
    assert_eq!(result.structured["mediaType"], "application/octet-stream");
}

/// C5: the blob's `uri` is a label: `resources/read` of it is `-32002`, with no request.
#[tokio::test]
async fn blob_uri_reads_32002() {
    let fake = Fake::new(Vec::new());
    let metrics = Metrics::global();
    let source = crate::parts::Source::new(
        &fake,
        crate::catalog::tests::bounds(),
        crate::tree::Reach::ROOT,
        &metrics,
    );
    let read = crate::resources::read(
        &format!("kn://operations/getAttachmentContent/{UUID}"),
        &fake,
        &source,
        &metrics,
    )
    .await;
    assert_eq!(read, Err(crate::resources::ReadError::NotFound));
    assert!(fake.requests.lock().unwrap().is_empty());
}

/// C5: `sized` counts the blob's `content`, not only `structuredContent`; a file the client
/// refuses at its bound is `RESULT_TOO_LARGE` too.
#[tokio::test]
async fn sized_counts_the_blob() {
    let operations = Operations::of(&catalog(&EVERY_GATE), &Limits::default());
    let fake = Fake::with_blobs(vec![Ok(file(Some("image/png"), &[0; 400]))]);
    let result = call(
        &operations,
        &fake,
        "get_attachment_content",
        &json!({"id": UUID}),
        500,
        &Metrics::global(),
    )
    .await
    .unwrap();
    assert_eq!(result.structured["errors"][0]["code"], "RESULT_TOO_LARGE");
    assert!(
        result.structured["errors"][0]["detail"]
            .as_str()
            .unwrap()
            .contains("The file is larger")
    );
    let fake = Fake::with_blobs(vec![Err(ApiError::TooLarge)]);
    let result = call(
        &operations,
        &fake,
        "get_attachment_content",
        &json!({"id": UUID}),
        500,
        &Metrics::global(),
    )
    .await
    .unwrap();
    assert_eq!(result.structured["errors"][0]["code"], "RESULT_TOO_LARGE");
    let fake = Fake::with_blobs(vec![Ok(file(Some("image/png"), &[0; 30]))]);
    let result = call(
        &operations,
        &fake,
        "get_attachment_content",
        &json!({"id": UUID}),
        500,
        &Metrics::global(),
    )
    .await
    .unwrap();
    assert!(!result.is_error, "{:?}", result.structured);
}

/// C5: a redirect is never followed: the platform client answers a `3xx` as an error, which is a
/// tool error, and nothing else is sent.
#[tokio::test]
async fn redirect_not_followed() {
    let fake = Fake::new(vec![Err(ApiError::Api {
        status: StatusCode::FOUND,
        errors: Vec::new(),
    })]);
    let result = call_as_admin(&fake, "get_me", json!({})).await;
    assert!(result.is_error);
    assert_eq!(result.structured["status"], 302);
    assert_eq!(fake.requests.lock().unwrap().len(), 1);
}

/// C5: arguments are checked against the caller's schema before anything is sent; a result over
/// `max-result-bytes` is RESULT_TOO_LARGE.
#[tokio::test]
async fn arguments_are_checked_and_results_bounded() {
    let fake = Fake::new(vec![Ok(
        json!({"data": {"type": "x", "id": "1", "attributes": {"big": "y".repeat(5000)}}}),
    )]);
    let refused = call_as_admin(
        &fake,
        "revert_record",
        json!({"collection": "elsewhere", "id": UUID, "attributes": {"version": 1}}),
    )
    .await;
    assert_eq!(refused.structured["errors"][0]["code"], INVALID_ARGUMENT);
    assert!(fake.requests.lock().unwrap().is_empty());
    let operations = Operations::of(&catalog(&EVERY_GATE), &Limits::default());
    let big = call(
        &operations,
        &fake,
        "get_me",
        &json!({}),
        1024,
        &Metrics::global(),
    )
    .await
    .unwrap();
    assert_eq!(
        big.structured["errors"][0]["code"],
        crate::tools::RESULT_TOO_LARGE
    );
    assert!(
        call(
            &operations,
            &fake,
            "no_such_operation",
            &json!({}),
            1024,
            &Metrics::global()
        )
        .await
        .is_none()
    );
}

// --- C6, C7 ---------------------------------------------------------------------------------------

/// C6: every operation of tier `read` or `write` in a toolset is either claimed or generated, never
/// both and never neither; every claim names a tagged operation.
#[test]
fn every_tagged_operation_has_one_tool() {
    for op in all() {
        if op.toolset.is_none() || op.tier == Tier::Plan || !op.served() {
            continue;
        }
        let is_generated = generated(&op.name).is_some();
        assert!(
            claimed(&op.operation_id) != is_generated,
            "{}: claimed {} generated {is_generated}",
            op.operation_id,
            claimed(&op.operation_id)
        );
    }
    for (tool, operations) in CLAIMS {
        for id in *operations {
            assert!(
                all().iter().any(|op| op.operation_id == *id),
                "{tool} claims {id}, which is not tagged"
            );
        }
    }
}

/// C6: the module-action tools claim the three module-action operations, so no generic action call
/// bypasses `max-action-tools`.
#[test]
fn module_action_operations_are_claimed() {
    for id in [
        "listModuleActions",
        "getModuleAction",
        "createModuleActionCall",
    ] {
        assert!(claimed(id), "{id}");
        assert_eq!(op(id).exclusion(), Some(Exclusion::Claimed));
    }
    assert!(generated("create_module_action_call").is_none());
}

/// C7: only an operation with a toolset is generated.
#[test]
fn only_toolset_operations_are_generated() {
    assert!(!GENERATED.is_empty());
    for op in GENERATED.iter() {
        assert!(
            op.toolset
                .as_ref()
                .is_some_and(|t| TOOLSET_NAMES.contains(t)),
            "{}",
            op.name
        );
    }
    assert_eq!(
        op("deleteAttachment").exclusion(),
        Some(Exclusion::Server),
        "kn-files is a module route"
    );
    let tag = json!({"expose": "tool", "tier": "read", "gate": "none"});
    let none = Operation::of(
        &entry(tag, "/api/widgets", "GET", json!([]), None),
        &Map::new(),
    )
    .unwrap();
    assert_eq!(none.exclusion(), Some(Exclusion::NoToolset));
}

/// C7 (with p8/06 §1, R7): p8/06's reads are generated in toolset `admin`, kn-observability's
/// module routes among them, and an operation p8/06 leaves untagged stays out.
#[test]
fn p8_06_reads_are_admin_tools() {
    let p8_06 = [
        "listSandboxes",
        "getSandbox",
        "planSandboxRefresh",
        "listSearchIndexes",
        "getSearchReindex",
        "listSettingValues",
        "getSettingValue",
        "listAdminSettings",
        "getAdminSetting",
        "listCredentialTests",
        "getCredentialTest",
        "listCredentialTypes",
        "getCredentialType",
        "listCredentials",
        "getCredential",
        "listModuleVersions",
        "getModuleVersion",
        "listTenantModuleApplies",
        "getTenantModuleApply",
        "listTenantModuleDeadLetters",
        "getTenantModuleDeadLetter",
        "createTenantModuleHealthCheck",
        "planTenantModule",
        "listTenantModules",
        "getTenantModule",
        "listEmailMessages",
        "getEmailMessage",
        "getPushMessage",
        "listConnectedAppGrants",
        "getConnectedAppGrant",
        "getUserDeliveryWork",
        "listLogs",
        "listRequests",
        "getRequest",
    ];
    for id in p8_06 {
        let found = op(id);
        match found.toolset.as_deref() {
            Some("admin") => assert!(generated(&found.name).is_some(), "{id}"),
            None => assert!(generated(&found.name).is_none(), "{id}"),
            Some(other) => panic!("{id} is in {other}"),
        }
    }
    for id in ["listLogs", "listRequests", "getRequest"] {
        assert!(
            generated(&op(id).name).is_some(),
            "{id}: a consented module route (R7)"
        );
    }
    for id in [
        "listSandboxes",
        "listCredentials",
        "listEmailMessages",
        "listConnectedAppGrants",
        "getUserDeliveryWork",
        "listOperationPlans",
        "getOperationPlan",
        "withdrawOperationPlan",
    ] {
        let found = op(id);
        assert_eq!(found.toolset.as_deref(), Some("admin"), "{id}");
        assert!(generated(&found.name).is_some(), "{id}");
    }
}

/// C7: `operation-toolsets` keeps only the listed toolsets' tools.
#[test]
fn toolsets_setting_filters() {
    let limits = Limits {
        toolsets: vec!["me".into()],
        max_operation_tools: 100,
    };
    let names = listed(&catalog(&EVERY_GATE), &limits);
    assert!(!names.is_empty());
    for name in names {
        assert_eq!(
            generated(name).unwrap().toolset.as_deref(),
            Some("me"),
            "{name}"
        );
    }
}

/// C7: past `max-operation-tools` the catalog keeps tools in toolset order, then by name.
#[test]
fn max_operation_tools_cuts_in_order() {
    let wide = Limits {
        max_operation_tools: 200,
        ..Limits::default()
    };
    let full = Operations::of(&catalog(&EVERY_GATE), &wide);
    assert!(!full.truncated());
    let mut order: Vec<(usize, &str)> = full
        .names()
        .iter()
        .map(|name| {
            (
                toolset_rank(
                    generated(name)
                        .or_else(|| draft(name))
                        .unwrap()
                        .toolset
                        .as_deref(),
                ),
                *name,
            )
        })
        .collect();
    let before = order.clone();
    order.sort_unstable();
    assert_eq!(order, before, "toolset order, then by name");
    assert_eq!(
        full.names()[0],
        "aggregate_records",
        "records is the first toolset"
    );
    let cut = Operations::of(
        &catalog(&EVERY_GATE),
        &Limits {
            max_operation_tools: 3,
            ..Limits::default()
        },
    );
    assert!(cut.truncated());
    assert_eq!(cut.names(), full.names()[..3]);
    assert!(
        Limits {
            max_operation_tools: 3,
            ..Limits::default()
        }
        .may_cut(Address::User)
    );
}

/// Kn-dev spec p8/41 R30: `max-operation-tools` counts per address, and its default cuts neither
/// address's list for a caller who holds every gate.
#[test]
fn the_defaults_never_cut_a_list() {
    for address in Address::ALL {
        assert!(!Limits::default().may_cut(address), "{address:?}");
        let operations = Operations::of(&catalog(&EVERY_GATE).at(address), &Limits::default());
        assert!(!operations.truncated(), "{address:?}");
        assert!(!operations.names().is_empty(), "{address:?}");
    }
    let settings = include_str!("../module/package/module-settings.json");
    let settings: Value = serde_json::from_str(settings).unwrap();
    let packaged = settings["settings"]
        .as_array()
        .unwrap()
        .iter()
        .find(|setting| setting["key"] == "max-operation-tools")
        .unwrap();
    assert_eq!(packaged["default"], DEFAULT_MAX_OPERATION_TOOLS);
}

/// C7: `max-operation-tools` 0 or `operation-toolsets` `[]` lists no operation tool.
#[test]
fn zero_lists_none() {
    let zero = Limits {
        max_operation_tools: 0,
        ..Limits::default()
    };
    assert!(listed(&catalog(&EVERY_GATE), &zero).is_empty());
    let none = Limits {
        toolsets: Vec::new(),
        max_operation_tools: 100,
    };
    assert!(listed(&catalog(&EVERY_GATE), &none).is_empty());
}

/// Kn-dev spec p8/41 R11: on each address, a caller holding every gate, with `max-action-tools`
/// filled at its default (50), has at most 140 tools: hand-written, action and operation tools
/// together.
#[test]
fn each_address_fits_the_count() {
    for address in Address::ALL {
        let settings = crate::transport::Settings {
            address,
            ..crate::transport::Settings::default()
        };
        let total = crate::transport::tests::budget_list(&settings, &[], 60).len();
        assert!(
            total <= 140,
            "{address:?}: {total} tools: raise the count in a spec, or group tools (kn-dev spec p8/41 R11)"
        );
        assert!(total > 60, "{address:?}: {total}");
    }
}

/// Kn-dev spec p8/41 R13: what a generated tool says of its operation is at most 500 characters,
/// and none of our own documents' words.
#[test]
fn no_operation_text_is_over_500_characters() {
    for op in GENERATED.iter().chain(DRAFTS.iter()) {
        let length = op.about.chars().count();
        assert!(
            (1..=500).contains(&length),
            "{}: {length} characters: give its x-kn-agent an about",
            op.operation_id
        );
        assert!(!op.about.contains("kn-dev"), "{}", op.operation_id);
        assert!(!op.description.contains("Reads only."), "{}", op.name);
    }
}

/// Kn-dev spec p8/41 R13: every direct write says that it changes data; a read's
/// `readOnlyHint` says that it does not.
#[test]
fn a_write_says_it_changes_data() {
    let mut writes = 0;
    for op in GENERATED.iter() {
        let says = op.description.ends_with(WRITE_LINE);
        assert_eq!(says, op.tier == Tier::Write, "{}", op.name);
        assert_eq!(
            op.annotations()["readOnlyHint"],
            json!(op.tier == Tier::Read),
            "{}",
            op.name
        );
        writes += usize::from(says);
    }
    assert!(writes > 10, "{writes}");
}

/// Kn-dev spec p8/41 R13: a model may see one draft tool alone, so each starts with the sentence.
#[test]
fn every_draft_says_nothing_changes_until_approval() {
    assert_eq!(
        DRAFT_LEAD,
        "Drafts this change for your person to approve: nothing changes until they do."
    );
    for op in DRAFTS.iter() {
        let description = op.draft_description();
        assert!(description.starts_with(DRAFT_LEAD), "{}", op.draft_name);
        assert_eq!(description, format!("{DRAFT_LEAD}\n\n{}", op.about));
    }
}

/// Kn-dev spec p8/41 R18: a file, a draft and `get_operation_plan` are bounded by
/// `max-result-bytes` alone.
#[test]
fn a_file_keeps_max_result_bytes() {
    let bound = |tool: &str| crate::results::bound(tool, 49_152, 1_048_576);
    let mut files = 0;
    for op in GENERATED.iter().filter(|op| op.blob) {
        assert_eq!(bound(&op.name), 1_048_576, "{}", op.name);
        files += 1;
    }
    assert!(files > 0);
    for op in DRAFTS.iter() {
        assert_eq!(bound(&op.draft_name), 1_048_576, "{}", op.draft_name);
    }
    assert_eq!(bound("get_operation_plan"), 1_048_576);
    assert_eq!(bound("list_flow_signals"), 49_152);
}

// --- C8 -------------------------------------------------------------------------------------------

/// C8 as p8/06 R17 amends it: a `plan`-tier operation gets no direct tool, only its draft tool,
/// whose call is `POST /api/operation-plans` and never the operation; it is never called directly
/// even when one is built.
#[test]
fn plan_tier_generates_only_a_draft_tool() {
    let plans: Vec<&Operation> = all()
        .into_iter()
        .filter(|op| op.tier == Tier::Plan)
        .collect();
    assert!(!plans.is_empty());
    let plans_call = ApiCall::new(Method::POST, &["operation-plans"], Vec::new(), None);
    for op in &plans {
        assert_eq!(op.exclusion(), Some(Exclusion::Plan), "{}", op.operation_id);
        assert!(generated(&op.name).is_none(), "{}", op.operation_id);
        assert_eq!(
            op.drafted(),
            op.toolset.is_some() && op.served(),
            "{}",
            op.operation_id
        );
        if !op.drafted() {
            continue;
        }
        assert_eq!(
            draft(&op.draft_name).map(|d| &d.operation_id),
            Some(&op.operation_id)
        );
        let arguments = sample(op.input());
        let Ok(call) = plan_request(op, &arguments) else {
            continue;
        };
        assert_eq!(
            (call.method.clone(), call.base, call.segments.clone()),
            (
                plans_call.method.clone(),
                plans_call.base,
                plans_call.segments.clone()
            ),
            "{}: a draft only stores a plan",
            op.operation_id
        );
        assert!(call.query.is_empty());
        let body = call.body.unwrap();
        assert_eq!(body["data"]["type"], "operation-plans");
        assert_eq!(
            body["data"]["attributes"]["operation"],
            json!(op.operation_id)
        );
        assert!(
            body["data"]["attributes"]["parameters"]
                .get("slug")
                .is_none()
        );
    }
    for name in [
        "draft_start_search_reindex",
        "draft_refresh_sandbox",
        "draft_request_user_invitation",
        "draft_revoke_connected_app_grant",
        "draft_send_email_message",
        "draft_apply_config_tree",
        "draft_delete_credential",
    ] {
        assert!(draft(name).is_some(), "{name}");
    }
    assert!(
        draft("draft_mint_claim_link").is_none(),
        "never secret (R16)"
    );
    for op in DRAFTS.iter() {
        assert!(generated(&op.draft_name).is_none());
        assert!(!CLAIMS.iter().any(|(tool, _)| *tool == op.draft_name));
    }
    let tag = json!({"expose": "tool", "tier": "plan", "gate": "none", "toolset": "me"});
    let plan = Operation::of(
        &entry(tag, "/api/widgets", "POST", json!([]), None),
        &Map::new(),
    )
    .unwrap();
    assert_eq!(plan.exclusion(), Some(Exclusion::Plan));
    let refused = request_of(&plan, &json!({})).unwrap_err();
    assert_eq!(refused.structured["errors"][0]["code"], INVALID_ARGUMENT);
}

/// Arguments for `schema`'s required members: a string is a UUID, an object `{}`, a number `1`.
fn sample(schema: &Value) -> Value {
    let mut out = Map::new();
    for name in schema["required"].as_array().into_iter().flatten() {
        let name = name.as_str().unwrap();
        let property = &schema["properties"][name];
        let value = match property["type"].as_str() {
            Some("object") => json!({}),
            Some("integer" | "number") => json!(1),
            Some("boolean") => json!(true),
            _ => json!(UUID),
        };
        out.insert(name.to_owned(), value);
    }
    Value::Object(out)
}

/// Spec p8/06 R17: a draft tool is never read-only, destructive or idempotent, and its description
/// says it changes nothing until the person approves; its input is the operation's plus `note`.
#[test]
fn draft_tool_annotations() {
    let operations = Operations::of(&catalog(&EVERY_GATE).at(Address::Admin), &Limits::default());
    let drafts: Vec<Value> = operations
        .tools()
        .into_iter()
        .filter(|t| t["name"].as_str().unwrap().starts_with(DRAFT_PREFIX))
        .collect();
    assert!(drafts.len() >= 10, "{}", drafts.len());
    for tool in &drafts {
        assert_eq!(
            tool["annotations"],
            json!({"readOnlyHint": false, "destructiveHint": false, "idempotentHint": false, "openWorldHint": false}),
            "{}",
            tool["name"]
        );
        let description = tool["description"].as_str().unwrap();
        assert!(description.starts_with(DRAFT_LEAD), "{description}");
        assert_eq!(tool["inputSchema"]["properties"]["note"]["maxLength"], 2000);
        assert!(
            !tool["inputSchema"]["required"]
                .as_array()
                .into_iter()
                .flatten()
                .any(|r| r == "note")
        );
        let op = draft(tool["name"].as_str().unwrap()).unwrap();
        assert_eq!(
            op.toolset.as_deref(),
            Some("admin"),
            "the draft tools are in admin"
        );
    }
    // The install drops them with `operation-toolsets`.
    let without_admin = Limits {
        toolsets: TOOLSET_NAMES
            .iter()
            .filter(|t| *t != "admin")
            .cloned()
            .collect(),
        max_operation_tools: 200,
    };
    // The share and the schedule are drafted in `reports` (kn-dev specs p11/02 R44, p11/06 R31).
    let left: Vec<&str> = listed(&catalog(&EVERY_GATE), &without_admin)
        .into_iter()
        .filter(|n| n.starts_with(DRAFT_PREFIX))
        .collect();
    assert_eq!(left, ["draft_create_report_schedule", "draft_share_report"]);
}

/// Spec p8/06 R9, R11, R17: a draft's call stores the operation, its parameters (never `slug`),
/// its body as the operation's request document, the basis of an apply and the note; its result
/// is the plan plus `approval: {command}`.
#[tokio::test]
async fn a_draft_stores_a_plan() {
    let plan = json!({"data": {"type": "operation-plans", "id": "p-1", "attributes": {
        "state": "pending", "approveCommand": "kelta approve p-1"}}});
    let fake = Fake::new(vec![Ok(plan.clone())]);
    let result = call_as_admin(
        &fake,
        "draft_revoke_connected_app_grant",
        json!({"id": UUID, "note": "An old integration."}),
    )
    .await;
    assert!(!result.is_error, "{:?}", result.structured);
    assert_eq!(
        result.structured["approval"],
        json!({"command": "kelta approve p-1"})
    );
    assert_eq!(result.structured["data"], plan["data"]);
    let sent = fake.requests.lock().unwrap().clone();
    assert_eq!(sent.len(), 1);
    assert_eq!(
        (
            sent[0].method.clone(),
            sent[0].base,
            sent[0].segments.clone()
        ),
        (Method::POST, Base::Api, vec!["operation-plans".to_owned()])
    );
    assert_eq!(
        sent[0].body,
        Some(json!({"data": {"type": "operation-plans", "attributes": {
            "operation": "revokeConnectedAppGrant",
            "parameters": {"id": UUID},
            "body": null,
            "note": "An old integration."
        }}}))
    );
    // An apply's basis is its body's digest member; without it nothing is sent.
    let apply = op("applyTenantModulePlan");
    let digest = "a".repeat(64);
    let attributes = json!({"planDigest": digest});
    if let Ok(call) = plan_request(apply, &json!({"attributes": attributes})) {
        let body = call.body.unwrap();
        assert_eq!(
            body["data"]["attributes"]["basis"],
            json!({"kind": "tenant-module", "digest": digest})
        );
    }
    let refused = plan_request(apply, &json!({"attributes": {}})).unwrap_err();
    assert_eq!(refused.structured["errors"][0]["code"], INVALID_ARGUMENT);
}

/// Kn-dev spec p11/06 R31: an agent's schedule is a plan. Its call stores the request for the person to
/// approve and sends no other; testing, sending now, changing and deleting one have no tool.
#[test]
fn schedule_is_a_plan() {
    let create = op("createReportSchedule");
    assert_eq!(create.draft_name, "draft_create_report_schedule");
    let schedule = json!({
        "attributes": {"cron": "0 8 * * 1", "timeZone": "Europe/Berlin"},
        "relationships": {"report": "rpt_02yb4sKqZ7iC5QyHlF1h8X"},
        "note": "Every Monday."
    });
    let call = plan_request(create, &schedule).unwrap();
    assert_eq!(call.segments, ["operation-plans"]);
    let body = call.body.unwrap();
    let sent = &body["data"]["attributes"];
    assert_eq!(sent["operation"], "createReportSchedule");
    assert_eq!(sent["body"]["data"]["type"], "report-schedules");
    assert_eq!(sent["body"]["data"]["attributes"], schedule["attributes"]);
    for never in [
        "runReportSchedule",
        "previewReportSchedule",
        "changeReportSchedule",
        "deleteReportSchedule",
    ] {
        let tool = GENERATED
            .iter()
            .chain(DRAFTS.iter())
            .find(|op| op.operation_id == never);
        assert!(tool.is_none(), "{never} has no tool");
    }
}

/// Spec p8/06 R11: only the person can plan a sandbox refresh, so its draft neither asks for nor
/// takes a `planDigest`, and sends no basis.
#[test]
fn a_refresh_is_drafted_without_a_digest() {
    let refresh = op("refreshSandbox");
    let attributes = &refresh.input()["properties"]["attributes"];
    assert!(attributes["properties"].get("allowDestructive").is_some());
    assert!(attributes["properties"].get("planDigest").is_none());
    let call = plan_request(refresh, &json!({"id": UUID, "attributes": {}})).unwrap();
    let body = call.body.unwrap();
    let sent = &body["data"]["attributes"];
    assert_eq!(
        sent["body"],
        json!({"data": {"type": "sandbox-refreshes", "attributes": {}}})
    );
    assert!(sent.get("basis").is_none());
    let digest = json!({"id": UUID, "attributes": {"planDigest": "a".repeat(64)}});
    let refused = plan_request(refresh, &digest).unwrap_err();
    assert_eq!(refused.structured["errors"][0]["code"], INVALID_ARGUMENT);
}

/// Spec p8/06 R8, R17, kn-dev spec p8/41 R31: a call refused `403 OPERATION_NEEDS_APPROVAL` names
/// the draft tool of `meta.operation` when the caller's list has it; on the user address, which
/// has none, the operation and the admin address, and no tool.
#[test]
fn needs_approval_names_the_draft_tool_only_when_listed() {
    let refusal = |operation: &str| {
        vec![json!({"status": "403", "code": OPERATION_NEEDS_APPROVAL,
            "detail": "An agent drafts this as an operation plan.",
            "meta": {"operation": operation}})]
    };
    let admin = Operations::of(&catalog(&EVERY_GATE).at(Address::Admin), &Limits::default());
    let mut errors = refusal("startSearchReindex");
    assert!(needs_approval(&errors));
    name_draft_tools(&mut errors, &admin, None);
    assert_eq!(errors[0]["meta"]["draftTool"], "draft_start_search_reindex");
    let detail = errors[0]["detail"].as_str().unwrap();
    assert!(detail.contains("draft_start_search_reindex"), "{detail}");
    // A caller without its gate is not told of a tool they have not.
    let ungated = Operations::of(&catalog(&[]).at(Address::Admin), &Limits::default());
    let mut errors = refusal("startSearchReindex");
    name_draft_tools(&mut errors, &ungated, None);
    assert_eq!(errors, refusal("startSearchReindex"));
    // The user address.
    let user = Operations::of(&catalog(&EVERY_GATE), &Limits::default());
    let mut errors = refusal("startSearchReindex");
    let url = "https://kelta.example/acme/modules/kn-mcp/admin";
    name_draft_tools(&mut errors, &user, Some(url));
    assert!(errors[0]["meta"].get("draftTool").is_none());
    let detail = errors[0]["detail"].as_str().unwrap();
    assert!(
        detail.contains("startSearchReindex") && detail.contains(url),
        "{detail}"
    );
    assert!(!detail.contains("draft_"), "{detail}");
    // A refusal naming a records operation, which has no draft tool, is left as it was.
    let mut errors = vec![
        json!({"code": OPERATION_NEEDS_APPROVAL, "meta": {"operation": "patchRecord", "collection": "profiles"}}),
    ];
    let before = errors.clone();
    name_draft_tools(&mut errors, &admin, None);
    assert_eq!(errors, before);
}

/// C8: an operation in a security area is never a direct-call tool unless it is tier `read`,
/// whatever its tag.
#[test]
fn security_area_writes_are_never_generated() {
    for op in all() {
        if op.security_area.is_some() && op.tier != Tier::Read {
            assert!(op.exclusion().is_some(), "{}", op.operation_id);
            assert!(generated(&op.name).is_none());
        }
    }
    let tag = json!({"expose": "tool", "tier": "write", "gate": "none", "toolset": "me"});
    let mut credential = entry(tag, "/api/credentials/{id}", "PATCH", json!([]), None);
    credential["file"] = json!("openapi/core/credentials.yaml");
    let op = Operation::of(&credential, &Map::new()).unwrap();
    assert_eq!(op.security_area.as_deref(), Some("credentials"));
    assert_eq!(op.exclusion(), Some(Exclusion::SecurityArea));
}

/// C12: an operation tool's metric label is its toolset's, `operation:<toolset>`.
#[test]
fn labels_are_toolsets() {
    assert_eq!(label_of("records"), "operation:records");
    assert_eq!(label_of("no-such"), "operation");
    for name in TOOLSET_NAMES.iter() {
        assert_eq!(label_of(name), format!("operation:{name}"));
    }
}

/// Kn-dev spec p8/17 R24: `describe_view_components` claims `listConfigItems` beside the config
/// item reads, and every claim is a hand-written tool's.
#[test]
fn claims_cover_hand_written_tools() {
    let claim = CLAIMS
        .iter()
        .find(|(tool, _)| *tool == crate::components::DESCRIBE_VIEW_COMPONENTS)
        .expect("describe_view_components claims nothing");
    assert_eq!(claim.1, ["listConfigItems"]);
    let hand_written: Vec<&str> = TOOL_NAMES
        .iter()
        .chain(AUTOMATION_TOOL_NAMES.iter())
        .copied()
        .chain([
            crate::components::DESCRIBE_VIEW_COMPONENTS,
            crate::view::SHOW_VIEW,
            crate::view::SHOW_RECORD,
            crate::view::VIEW_REQUEST,
            crate::reports::DESCRIBE_REPORT_FORMAT,
            crate::reports::SHOW_REPORT,
            MODULE_ACTION,
        ])
        .collect();
    for (tool, _) in CLAIMS {
        assert!(
            hand_written.contains(tool),
            "{tool} is not a hand-written tool"
        );
    }
}

/// Kn-dev specs p11/01 R47, R47a, p11/02 R44 and p11/03 R9: the report tools and no other, each for who may use
/// it; listed as `tools/list` sends them, each at most 4 KB and the set at most 20 KB. A saved report
/// is run, drilled, explained and shown by whoever may open it. Nothing gives one away, and no tool
/// names a summary (p11/03 R30).
#[test]
fn report_tools_are_small() {
    let tools_of = |catalog: &Catalog, limits: &Limits| -> Vec<Value> {
        let operations = Operations::of(catalog, limits);
        let mut tools: Vec<Value> = operations
            .definitions()
            .filter(|tool| {
                generated(tool.name())
                    .or_else(|| draft(tool.name()))
                    .is_some_and(|op| op.toolset.as_deref() == Some("reports"))
            })
            .map(|tool| tool.listed(crate::describe::DEFAULT_MAX_LISTED_TOOL_BYTES, |tool| tool))
            .collect();
        if crate::reports::listed(&operations) {
            tools.push(crate::reports::tool());
        }
        if crate::reports::show_listed(catalog, &operations) {
            tools.push(crate::reports::show_tool());
        }
        tools
    };
    let holder =
        catalog_with(json!({"systemPermissions": {"CREATE_REPORTS": true, "SHARE_REPORTS": true}}));
    let tools = tools_of(&holder, &Limits::default());
    let names_of = |tools: &[Value]| -> Vec<String> {
        let name = |tool: &Value| tool["name"].as_str().map(str::to_owned);
        tools.iter().filter_map(name).collect()
    };
    assert_eq!(
        names_of(&tools),
        [
            "draft_create_report_schedule",
            "draft_share_report",
            "drill_report",
            "explain_report_change",
            "list_report_grantees",
            "preview_report",
            "run_report",
            "describe_report_format",
            "show_report"
        ]
    );
    let sizes: Vec<usize> = tools.iter().map(|t| t.to_string().len()).collect();
    assert!(sizes.iter().all(|size| *size <= 4096), "{sizes:?}");
    assert!(sizes.iter().sum::<usize>() <= 20 * 1024, "{sizes:?}");
    for tool in &tools {
        let definition =
            &tool["inputSchema"]["properties"]["attributes"]["properties"]["definition"];
        assert!(
            definition.is_null() || definition["type"] == "object",
            "{tool}"
        );
        assert!(definition.get("properties").is_none(), "{definition}");
        assert!(!tool.to_string().contains("maxAgeSeconds"), "{tool}");
        // A schedule's `summary` says whether the person's message has one: the agent never reads it.
        assert!(
            tool["name"] == "draft_create_report_schedule"
                || !tool["inputSchema"].to_string().contains("summary"),
            "{tool}"
        );
    }

    let other = catalog_with(json!({"systemPermissions": {}}));
    let tools = tools_of(&other, &Limits::default());
    assert_eq!(
        names_of(&tools),
        [
            "draft_create_report_schedule",
            "drill_report",
            "explain_report_change",
            "run_report",
            "show_report"
        ]
    );
    let off = Limits {
        toolsets: vec!["me".into()],
        ..Limits::default()
    };
    assert!(tools_of(&holder, &off).is_empty());
}
