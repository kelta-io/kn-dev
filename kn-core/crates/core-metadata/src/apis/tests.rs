use serde_json::json;

use super::*;

fn record(value: Value) -> Record {
    match value {
        Value::Object(map) => map,
        _ => unreachable!("a test record is an object"),
    }
}

fn get(key: &str) -> Value {
    json!({"key": key, "displayName": key, "method": "GET", "path": "/items/{id}",
           "parameters": {"path": {"type": "object", "required": ["id"], "properties": {"id": {"type": "string"}}}}})
}

fn with_headers(names: &[&str]) -> Value {
    let mut op = get("headers");
    let properties: Map<String, Value> = names
        .iter()
        .map(|n| ((*n).to_owned(), json!({"type": "string"})))
        .collect();
    op["parameters"]["headers"] = json!({"type": "object", "properties": properties});
    op
}

fn codes(errors: &[FieldError]) -> Vec<(String, String)> {
    errors
        .iter()
        .map(|e| (e.field.clone().unwrap_or_default(), e.code().to_owned()))
        .collect()
}

/// C5: every name of the deny list and its prefixes, in any case.
#[test]
fn denied_headers_are_refused_case_insensitively() {
    for name in [
        "Authorization",
        "AUTHORIZATION",
        "cookie",
        "Host",
        "Content-Type",
        "Accept-Encoding",
        "TE",
        "Idempotency-Key",
        "Forwarded",
        "Proxy-Anything",
        "sec-fetch-mode",
        "X-Forwarded-For",
    ] {
        assert!(header_denied(name), "{name}");
        let errors = operation_problems("operations/0", &with_headers(&[name]), Limits::default(), None);
        assert_eq!(
            codes(&errors),
            [(
                format!("operations/0/parameters/headers/properties/{name}"),
                HEADER_NOT_ALLOWED.to_owned()
            )],
            "{name}"
        );
    }
    for name in ["Accept", "Accept-Language", "X-Request-Id", "If-None-Match"] {
        assert!(!header_denied(name), "{name}");
        assert!(operation_problems("operations/0", &with_headers(&[name]), Limits::default(), None).is_empty());
    }
}

/// C5: the API key credential's own header name is denied too, in any case.
#[test]
fn the_api_keys_own_header_is_denied() {
    let op = with_headers(&["x-api-key", "Accept-Language"]);
    let errors = operation_problems("operations/0", &op, Limits::default(), Some("X-Api-Key"));
    assert_eq!(
        codes(&errors),
        [(
            "operations/0/parameters/headers/properties/x-api-key".to_owned(),
            HEADER_NOT_ALLOWED.to_owned()
        )]
    );
    assert!(operation_problems("operations/0", &op, Limits::default(), None).is_empty());
}

/// C1: the stored form is WHATWG's, without a default port or trailing slashes.
#[test]
fn base_url_is_normalized() {
    for (written, stored) in [
        ("https://api.example.com", "https://api.example.com"),
        ("https://api.example.com/", "https://api.example.com"),
        ("https://API.Example.com:443/v1/", "https://api.example.com/v1"),
        ("https://api.example.com/v1//", "https://api.example.com/v1"),
        ("https://api.example.com:8443/v1", "https://api.example.com:8443/v1"),
        ("https://api.example.com/a b", "https://api.example.com/a%20b"),
    ] {
        assert_eq!(normalize_base_url(written).as_deref(), Some(stored), "{written}");
    }
    assert_eq!(
        host_port("https://api.example.com/v1"),
        Some(("api.example.com".to_owned(), 443))
    );
    assert_eq!(
        host_port("https://api.example.com:8443"),
        Some(("api.example.com".to_owned(), 8443))
    );
}

/// C1: no userinfo, query or fragment, `https` only, the host as written.
#[test]
fn userinfo_query_and_fragment_are_refused() {
    for bad in [
        "https://user:pw@api.example.com",
        "https://user@api.example.com",
        "https://api.example.com/v1?x=1",
        "https://api.example.com/v1?",
        "https://api.example.com/v1#frag",
        "https://api.example.com/v1#",
        "http://api.example.com",
        "https:///api.example.com",
        "https:api.example.com",
        "https://api.example.com\\v1",
        "ftp://api.example.com",
        "api.example.com",
        "",
    ] {
        assert_eq!(normalize_base_url(bad), None, "{bad}");
        let errors = problems(&record(json!({"baseUrl": bad})), Limits::default(), None);
        assert_eq!(codes(&errors), [("baseUrl".to_owned(), "format".to_owned())], "{bad}");
    }
}

/// C3: the rows follow the item: one per operation, a renamed operation is a new key, a removed
/// one has no row.
#[test]
fn derived_tools_follow_the_item() {
    let created = derived_tools("catalog", &json!([get("get-item"), get("list-items")]));
    assert_eq!(
        created.keys().collect::<Vec<_>>(),
        ["api.catalog.get-item", "api.catalog.list-items"]
    );
    let renamed = derived_tools("catalog", &json!([get("fetch-item"), get("list-items")]));
    assert_eq!(
        renamed.keys().collect::<Vec<_>>(),
        ["api.catalog.fetch-item", "api.catalog.list-items"]
    );
    let removed = derived_tools("catalog", &json!([get("list-items")]));
    assert_eq!(removed.keys().collect::<Vec<_>>(), ["api.catalog.list-items"]);
    let row = &removed["api.catalog.list-items"];
    assert_eq!(row.get("kind"), Some(&json!(TOOL_KIND)));
    assert_eq!(row.get("api"), Some(&json!("catalog")));
    assert_eq!(row.get("operation"), Some(&json!("list-items")));
    assert!(row.get("timeoutSeconds").is_none() && row.get("maxTimeoutSeconds").is_none());
}

/// C3, Annex B: the generator against kn-protocol's vectors.
#[test]
fn derived_rows_match_the_protocol_vectors() {
    let vectors: Value = serde_json::from_str(include_str!("../../../../schemas/flows/api-tool-io-vectors.json"))
        .expect("the vectors parse");
    let list = vectors["vectors"].as_array().expect("a vector list");
    assert!(!list.is_empty());
    for vector in list {
        let api = vector["api"].as_str().expect("an api name");
        let row = derived_tool(api, &vector["operation"]);
        assert_eq!(Value::Object(row), vector["row"], "{}", vector["name"]);
    }
}

/// C3: a derived row is the platform's, so it is in no tree; another tool is not.
#[test]
fn derived_rows_are_not_in_the_tree() {
    struct NoRows;
    impl Rows for NoRows {
        fn get(&self, _collection: &str, _id: &str) -> Option<&Record> {
            None
        }
    }
    let derived = Value::Object(derived_tool("catalog", &get("get-item")));
    assert!(DerivedTools.platform_owned(&record(derived), &NoRows));
    let subflow = record(json!({"key": "tenant.child", "kind": "flow", "flow": "child"}));
    assert!(!DerivedTools.platform_owned(&subflow, &NoRows));
}

/// C3: no package or tenant row takes an `api.` key; the derived row does.
#[test]
fn package_keys_starting_api_are_refused() {
    let refused = crate::flows::derived_key_problem(Some("core"), true, "api.catalog.get-item");
    assert_eq!(
        refused.map(|e| e.code().to_owned()).as_deref(),
        Some(crate::flows::TOOL_KEY_RESERVED)
    );
    assert!(crate::flows::derived_key_problem(Some("flow"), true, "api.x.y").is_some());
    assert!(crate::flows::derived_key_problem(Some(TOOL_KIND), true, "api.catalog.get-item").is_none());
    assert!(crate::flows::derived_key_problem(Some("core"), true, "record.create").is_none());
    // An existing row keeps its key (immutable): only a create is checked.
    assert!(crate::flows::derived_key_problem(Some("core"), false, "api.catalog.get-item").is_none());
}

/// C3: a 40-character name and a 50-character key give a 95-character tool key, within
/// `flow-tools`' 100.
#[test]
fn longest_tool_key_fits() {
    let key = tool_key(&"a".repeat(40), &"b".repeat(50));
    assert_eq!(key.len(), 95);
    assert!(key.len() <= 100);
}

/// C5, Annex A: the template's literal segments refuse dots, empties and encoded separators.
#[test]
fn template_segments_are_checked_on_save() {
    for bad in [
        "/a/../{id}",
        "/a/%2e%2E/{id}",
        "/a/./{id}",
        "/a/.%2e/{id}",
        "/a//{id}",
        "/a/%2f/{id}",
        "/a/%5C/{id}",
        "/a/{id}/",
        "a/{id}",
        "/a/{id}/{id}",
        "/a/{1d}",
        "/a/{id",
        "/a/id}",
    ] {
        let mut op = get("dots");
        op["path"] = json!(bad);
        let errors = operation_problems("operations/0", &op, Limits::default(), None);
        assert!(
            errors.iter().any(|e| e.code() == PATH_NOT_ALLOWED),
            "{bad}: {:?}",
            codes(&errors)
        );
    }
    for good in ["/items/{id}", "/items/{id}.json", "/v1/items/{id}/..x"] {
        assert_eq!(placeholders(good).as_deref(), Ok(&["id".to_owned()][..]), "{good}");
    }
    assert_eq!(placeholders("/"), Ok(Vec::new()));
}

/// Annex A: `parameters.path` declares the placeholders, each required, and nothing else; a body
/// only with POST, PUT and PATCH; a timeout at most the setting.
#[test]
fn operation_shape_rules() {
    let mut op = get("mismatch");
    op["parameters"]["path"]["properties"]["extra"] = json!({"type": "string"});
    let errors = operation_problems("operations/0", &op, Limits::default(), None);
    assert_eq!(
        codes(&errors),
        [(
            "operations/0/parameters/path".to_owned(),
            PATH_PARAMETER_MISMATCH.to_owned()
        )]
    );
    let mut op = get("body");
    op["body"] = json!({"type": "object"});
    let errors = operation_problems("operations/0", &op, Limits::default(), None);
    assert_eq!(
        codes(&errors),
        [("operations/0/body".to_owned(), BODY_NOT_ALLOWED.to_owned())]
    );
    op["method"] = json!("POST");
    assert!(operation_problems("operations/0", &op, Limits::default(), None).is_empty());
    let mut op = get("slow");
    op["timeoutSeconds"] = json!(121);
    let errors = operation_problems("operations/0", &op, Limits::default(), None);
    assert_eq!(
        codes(&errors),
        [("operations/0/timeoutSeconds".to_owned(), "maximum".to_owned())]
    );
    let limits = Limits {
        max_timeout_seconds: 300,
        ..Limits::default()
    };
    assert!(operation_problems("operations/0", &op, limits, None).is_empty());
    let mut op = get("cookie");
    op["response"] = json!({"headers": ["etag", "set-cookie", "ETag"]});
    let errors = operation_problems("operations/0", &op, Limits::default(), None);
    assert_eq!(
        codes(&errors),
        [
            (
                "operations/0/response/headers/1".to_owned(),
                HEADER_NOT_ALLOWED.to_owned()
            ),
            (
                "operations/0/response/headers/2".to_owned(),
                HEADER_NOT_ALLOWED.to_owned()
            ),
        ]
    );
}

/// C1: unique keys and at most `apis.max-operations`.
#[test]
fn operations_are_unique_and_bounded() {
    let item = record(json!({"baseUrl": "https://api.example.com", "operations": [get("a"), get("a")]}));
    let errors = problems(&item, Limits::default(), None);
    assert_eq!(codes(&errors), [("operations/1/key".to_owned(), "unique".to_owned())]);
    let item = record(json!({"baseUrl": "https://api.example.com", "operations": [get("a"), get("b")]}));
    let limits = Limits {
        max_operations: 1,
        ..Limits::default()
    };
    assert_eq!(
        codes(&problems(&item, limits, None)),
        [("operations".to_owned(), "maxItems".to_owned())]
    );
    let item = record(json!({"baseUrl": "https://api.example.com", "operations": [get("a")]}));
    assert!(problems(&item, Limits::default(), None).is_empty());
}
