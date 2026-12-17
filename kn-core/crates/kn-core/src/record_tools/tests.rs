//! Kn-dev spec p3/06: the record tools' parts that need no database.

use super::*;

/// C6: every record answer has a flow name, a statement timeout is `States.Timeout`, and a
/// defect is `States.TaskFailed`.
#[test]
fn every_record_error_has_a_flow_name() {
    let table = [
        (404, "NOT_FOUND", NOT_FOUND),
        (403, "FORBIDDEN", FORBIDDEN),
        (403, "FLOW_ACCESS_DENIED", FORBIDDEN),
        (401, "UNAUTHORIZED", ACTOR_UNAVAILABLE),
        (400, "required", INVALID),
        (400, "systemMaintained", INVALID),
        (400, "ROLLUP_OVERFLOW", INVALID),
        (422, "VALIDATION_RULE_FAILED", RULE_FAILED),
        (422, "VALIDATION_RULE_ERROR", RULE_FAILED),
        (409, "STALE_WRITE", CONFLICT),
        (409, "UNIQUE_VIOLATION", CONFLICT),
        (409, "REFERENCED_RECORD", CONFLICT),
        (409, "CASCADE_TOO_LARGE", CONFLICT),
        (409, "CONFIRMATION_REQUIRED", CONFLICT),
        (409, "IN_USE", CONFLICT),
        (409, "RECORD_LOCKED", CONFLICT),
        (409, "QUOTA_EXCEEDED", QUOTA_EXCEEDED),
        (400, "INVALID_QUERY", QUERY_INVALID),
        (400, "AGGREGATE_TOO_LARGE", QUERY_INVALID),
        (503, "DATABASE_BUSY", BUSY),
        (503, "AUDIT_LIMIT_EXCEEDED", BUSY),
        (503, "QUERY_TIMEOUT", errors::TIMEOUT),
        (500, "INTERNAL_ERROR", errors::TASK_FAILED),
    ];
    for (status, code, name) in table {
        assert_eq!(name_of(status, code), name, "{status} {code}");
    }
}

/// C6: the cause lists codes, pointers and rule names; a value never reaches it.
#[test]
fn cause_never_holds_a_value() {
    let error = core_api::ApiError::of(
        kn_jsonapi::ErrorObject::new(
            axum::http::StatusCode::UNPROCESSABLE_ENTITY,
            "VALIDATION_RULE_FAILED",
            "secret-value-1234 is too big",
        )
        .with_source(kn_jsonapi::Source::Pointer("/data/attributes/amount".to_owned()))
        .with_meta("rule", json!("big")),
    );
    let refused = refusal(&error);
    assert_eq!(refused.name, RULE_FAILED);
    let cause = refused.cause.clone().unwrap();
    assert_eq!(cause, "VALIDATION_RULE_FAILED at /data/attributes/amount (rule big)");
    assert!(!refused.to_json().to_string().contains("secret-value-1234"));
    assert_eq!(
        refused.to_json()["details"],
        json!([{"code": "VALIDATION_RULE_FAILED", "pointer": "/data/attributes/amount", "rule": "big"}])
    );
}

/// C9: the API's grammar as JSON; a name that would leave its parameter is refused.
#[test]
fn query_parameters_are_the_apis() {
    let parameters = json!({"collection": "orders", "filter": {"status": {"in": ["open", "held"]}, "amount": {"gte": 10}},
        "sort": ["-amount", "name"], "fields": ["name", "amount"], "pageSize": 5, "page": 2});
    let (collection, list) = operation(Kind::Query, &parameters).unwrap();
    assert_eq!(collection, "orders");
    let ToolOperation::List(params) = list else {
        panic!("a list")
    };
    let params: Vec<(&str, &str)> = params.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
    assert_eq!(
        params,
        [
            ("filter[amount][gte]", "10"),
            ("filter[status][in]", "open,held"),
            ("sort", "-amount,name"),
            ("fields[orders]", "name,amount"),
            ("page[size]", "5"),
            ("page[number]", "2"),
        ]
    );
    for bad in [
        json!({"collection": "orders", "filter": {"a][eq": {"eq": 1}}}),
        json!({"collection": "orders", "filter": {"a": {"eq]": 1}}}),
        json!({"collection": "orders", "filter": {"a": {"in": ["x,y"]}}}),
        json!({"collection": "orders", "filter": {"a": {"eq": {"nested": 1}}}}),
        json!({"collection": "orders", "filter": {"a": 1}}),
        json!({"collection": "orders", "sort": ["a,b"]}),
    ] {
        let refused = operation(Kind::Query, &bad).err().unwrap();
        assert_eq!(refused.name, QUERY_INVALID, "{bad}");
    }
}

/// C10: the aggregate parameters by name.
#[test]
fn aggregate_parameters_are_the_apis() {
    let parameters = json!({"collection": "orders", "groupBy": ["status"], "sumOf": ["amount"], "maxOf": ["amount"]});
    let (_, aggregate) = operation(Kind::Aggregate, &parameters).unwrap();
    let ToolOperation::Aggregate(params) = aggregate else {
        panic!("an aggregate")
    };
    assert_eq!(
        params,
        [
            ("groupBy".to_owned(), "status".to_owned()),
            ("sumOf".to_owned(), "amount".to_owned()),
            ("maxOf".to_owned(), "amount".to_owned()),
        ]
    );
}

/// C1: an update names attributes or references; a reference reaches the route as its linkage.
#[test]
fn an_update_changes_something() {
    let refused = operation(Kind::Update, &json!({"collection": "orders", "id": "x"}))
        .err()
        .unwrap();
    assert_eq!(refused.name, INVALID);
    let (_, update) = operation(
        Kind::Update,
        &json!({"collection": "orders", "id": "x", "attributes": {"a": 1}}),
    )
    .unwrap();
    let ToolOperation::Update(id, body) = update else {
        panic!("an update")
    };
    assert_eq!(id, "x");
    let body: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(
        body,
        json!({"data": {"type": "orders", "id": "x", "attributes": {"a": 1}}})
    );
    let owner = json!({"type": "users", "id": "u"});
    let (_, update) = operation(
        Kind::Update,
        &json!({"collection": "orders", "id": "x", "references": {"owner": owner, "approver": null}}),
    )
    .unwrap();
    let ToolOperation::Update(_, body) = update else {
        panic!("an update")
    };
    let body: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(
        body,
        json!({"data": {"type": "orders", "id": "x",
            "relationships": {"owner": {"data": owner}, "approver": {"data": null}}}})
    );
}

/// C5: only the names the task writes literally, on the collection it names literally.
#[test]
fn literal_names_are_the_written_keys() {
    let written = json!({"collection": "orders", "attributes": {"stamp": "x", "amount.$": "$.input.amount"}});
    assert_eq!(
        literal_names(Some(&written), "orders"),
        BTreeSet::from(["stamp".to_owned()])
    );
    let dynamic = json!({"collection": "orders", "attributes.$": "$.input"});
    assert!(literal_names(Some(&dynamic), "orders").is_empty());
    assert!(literal_names(None, "orders").is_empty());
    let chosen = json!({"collection.$": "$.input.collection", "attributes": {"stamp": "x"}});
    assert!(
        literal_names(Some(&chosen), "invoices").is_empty(),
        "a launcher's collection takes no lift"
    );
}

/// C8: links leave a tool's resource, and to-one linkage becomes `references`: run state is
/// served as attribute values, which hold no `relationships` or `links` member.
#[test]
fn a_resource_has_no_links() {
    let owner = json!({"type": "users", "id": "u"});
    let api = json!({"type": "orders", "id": "1", "attributes": {"a": 1}, "links": {"self": "/x"},
        "relationships": {"owner": {"data": owner, "links": {"related": "/y"}},
            "approver": {"data": null}, "lines": {"links": {"related": "/z"}}}});
    assert_eq!(
        resource(&api),
        json!({"type": "orders", "id": "1", "attributes": {"a": 1},
            "references": {"owner": owner, "approver": null}})
    );
    let bare = json!({"type": "orders", "id": "1", "attributes": {}, "relationships": {"lines": {"links": {}}}});
    assert_eq!(resource(&bare), json!({"type": "orders", "id": "1", "attributes": {}}));
}

/// C1: kn-core's six catalog entries carry kn-protocol's schemas, errors, timeouts and retry.
#[test]
fn the_catalog_entries_are_the_protocols() {
    let package: Value =
        serde_json::from_str(include_str!("../../../../metadata/system/records/flow-tools.json")).unwrap();
    let vendored = [
        (
            CREATE,
            include_str!("../../../../schemas/flows/tools/record.create.v1.schema.json"),
        ),
        (
            UPDATE,
            include_str!("../../../../schemas/flows/tools/record.update.v1.schema.json"),
        ),
        (
            DELETE,
            include_str!("../../../../schemas/flows/tools/record.delete.v1.schema.json"),
        ),
        (
            QUERY,
            include_str!("../../../../schemas/flows/tools/record.query.v1.schema.json"),
        ),
        (
            AGGREGATE,
            include_str!("../../../../schemas/flows/tools/record.aggregate.v1.schema.json"),
        ),
        (
            TRANSACTION,
            include_str!("../../../../schemas/flows/tools/record.transaction.v1.schema.json"),
        ),
        (
            posting::POST,
            include_str!("../../../../schemas/flows/tools/ledger.post.v1.schema.json"),
        ),
        (
            posting::REVERSE,
            include_str!("../../../../schemas/flows/tools/ledger.reverse.v1.schema.json"),
        ),
        (
            audit_record::KEY,
            include_str!("../../../../schemas/flows/tools/audit.record.v1.schema.json"),
        ),
    ];
    for (key, schema) in vendored {
        let schema: Value = serde_json::from_str(schema).unwrap();
        let entry = package["records"]
            .as_array()
            .unwrap()
            .iter()
            .find(|entry| entry["key"] == key)
            .unwrap_or_else(|| panic!("{key} has no entry"));
        assert_eq!(entry["kind"], "core", "{key}");
        assert_eq!(entry["category"], "records", "{key}");
        assert_eq!(entry["inputSchema"], schema["$defs"]["input"], "{key}");
        assert_eq!(entry["outputSchema"], schema["$defs"]["output"], "{key}");
        assert_eq!(entry["timeoutSeconds"], 30, "{key}");
        assert_eq!(entry["maxTimeoutSeconds"], 60, "{key}");
        assert_eq!(
            entry["retry"],
            if key.starts_with("ledger.") {
                json!([{"errorEquals": [posting::LEDGER_BUSY], "maxRetries": 2}])
            } else {
                json!([{"errorEquals": [BUSY], "maxRetries": 2}])
            },
            "{key}"
        );
        assert_eq!(entry["idempotent"], true, "{key}");
        assert!(entry.get("triggerTypes").is_none(), "{key}: every trigger type");
        for name in entry["errors"].as_array().unwrap() {
            let name = name.as_str().unwrap();
            assert!(NAMES.contains(&name) || posting::NAMES.contains(&name), "{key}: {name}");
        }
    }
}

/// Kn-dev spec p10/02 R25: a failed group is the first failure's flow error, and its `details`
/// hold every failed operation, pointed into the tool's own `operations`.
#[test]
fn details_hold_every_error() {
    use core_api::atomic::{self, Failed, Style};
    let operations = atomic::parse_tool(
        &json!({"operations": [
            {"op": "add", "collection": "orders", "attributes": {"name": "a"}},
            {"op": "add", "collection": "orders", "attributes": {"name": ""}},
            {"op": "update", "collection": "orders", "id": "7", "attributes": {"qty": "x"}},
        ]}),
        100,
    )
    .unwrap();
    let invalid = |pointer: &str| {
        ApiError::from_objects(
            axum::http::StatusCode::BAD_REQUEST,
            vec![
                kn_jsonapi::ErrorObject::new(axum::http::StatusCode::BAD_REQUEST, "required", "x")
                    .with_source(kn_jsonapi::Source::Pointer(pointer.to_owned())),
            ],
        )
    };
    let failed = vec![
        Failed {
            index: 1,
            error: invalid("/data/attributes/name"),
        },
        Failed {
            index: 2,
            error: invalid("/data/attributes/qty"),
        },
    ];
    let error = atomic::failure(&operations, failed, Style::Tool).unwrap();
    let flow = refusal(&error);
    assert_eq!(flow.name, INVALID);
    let pointers: Vec<_> = flow
        .details
        .iter()
        .map(|detail| detail.pointer.clone().unwrap())
        .collect();
    assert_eq!(
        pointers,
        ["/operations/1/attributes/name", "/operations/2/attributes/qty"]
    );
}

/// Kn-dev spec p10/03 R22: `money.convert`'s entry is its protocol schema, and its errors are its own.
#[test]
fn the_money_convert_entry_is_the_protocols() {
    let package: Value =
        serde_json::from_str(include_str!("../../../../metadata/system/records/flow-tools.json")).unwrap();
    let entry = package["records"]
        .as_array()
        .unwrap()
        .iter()
        .find(|entry| entry["key"] == crate::money_tools::KEY)
        .unwrap();
    let schema: Value = serde_json::from_str(include_str!(
        "../../../../schemas/flows/tools/money.convert.v1.schema.json"
    ))
    .unwrap();
    assert_eq!(entry["inputSchema"], schema["$defs"]["input"]);
    assert_eq!(entry["outputSchema"], schema["$defs"]["output"]);
    for name in entry["errors"].as_array().unwrap() {
        assert!(crate::money_tools::NAMES.contains(&name.as_str().unwrap()), "{name}");
    }
}
