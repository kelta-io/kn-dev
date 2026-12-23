use super::*;
use crate::fetch::Kind;
use crate::store::{FileEntry, Partition};

fn query(raw: &str, policy: &Policy) -> QueryParams {
    kn_jsonapi::admit(Some(raw), policy).unwrap()
}

fn version(module_id: &str, version: &str, at: i64) -> Version {
    Version {
        id: Uuid::now_v7(),
        partition: Partition::Tenant,
        module_id: module_id.to_owned(),
        version: version.to_owned(),
        tier: Tier::Tenant,
        origin: Origin::Fetched,
        url: Some(format!(
            "https://modules.example.com/{module_id}/{version}/kn-module.json"
        )),
        base_url: None,
        name: "Example".to_owned(),
        description: None,
        author: None,
        manifest: Some(json!({ "id": module_id })),
        manifest_sha256: "a".repeat(64),
        package_sha256: "b".repeat(64),
        ui_sha256: None,
        bytes: 3,
        files: vec![FileEntry {
            kind: Kind::Manifest,
            path: "kn-module.json".to_owned(),
            sha256: "a".repeat(64),
            bytes: 3,
        }],
        withdrawn: false,
        created_at: jiff::Timestamp::from_second(at).unwrap(),
    }
}

fn pointer(error: &ApiError) -> Option<&str> {
    error.errors()[0].pointer("/source/pointer").and_then(Value::as_str)
}

fn body(raw: Value) -> Vec<u8> {
    serde_json::to_vec(&raw).unwrap()
}

/// C14, C17: the `POST` body.
#[test]
fn asked_reads_the_url_and_the_pin() {
    let url = "https://modules.example.com/acme/1.0.0/kn-module.json";
    let plain = asked(&body(json!({ "data": { "type": TYPE, "attributes": { "url": url } } }))).unwrap();
    assert_eq!(plain.raw, url);
    assert_eq!(plain.sha256, None);
    let pin = "c".repeat(64);
    let pinned = asked_ok(json!({ "url": url, "sha256": pin }));
    assert_eq!(pinned.sha256.as_deref(), Some(pin.as_str()));

    for (attributes, code, at) in [
        (json!({}), "required", "/data/attributes/url"),
        (json!({ "url": null }), "required", "/data/attributes/url"),
        (
            json!({ "url": "http://modules.example.com/kn-module.json" }),
            "format",
            "/data/attributes/url",
        ),
        (json!({ "url": 1 }), "format", "/data/attributes/url"),
        (
            json!({ "url": url, "sha256": "C".repeat(64) }),
            "format",
            "/data/attributes/sha256",
        ),
        (
            json!({ "url": url, "sha256": "c".repeat(63) }),
            "format",
            "/data/attributes/sha256",
        ),
        (json!({ "url": url, "name": "x" }), "unknown", "/data/attributes/name"),
    ] {
        let error = asked(&body(json!({ "data": { "type": TYPE, "attributes": attributes } }))).unwrap_err();
        assert_eq!(error.status(), StatusCode::BAD_REQUEST, "{attributes}");
        let found = error.errors().iter().any(|e| {
            e.pointer("/source/pointer").and_then(Value::as_str) == Some(at)
                && e.pointer("/meta/constraint").or_else(|| e.get("code")).is_some()
        });
        assert!(found, "{attributes}: {:?}", error.errors());
        assert!(
            error
                .errors()
                .iter()
                .any(|e| serde_json::to_string(e).unwrap().contains(code)),
            "{attributes}: {:?}",
            error.errors()
        );
    }

    let error = asked(&body(
        json!({ "data": { "type": "modules", "attributes": { "url": url } } }),
    ))
    .unwrap_err();
    assert_eq!((error.status(), error.code()), (StatusCode::CONFLICT, "TYPE_MISMATCH"));
    assert_eq!(pointer(&error), Some("/data/type"));
    let error = asked(&body(
        json!({ "data": { "type": TYPE, "id": "x", "attributes": { "url": url } } }),
    ))
    .unwrap_err();
    assert_eq!(pointer(&error), Some("/data/id"));
    let error = asked(b"not json").unwrap_err();
    assert_eq!(error.status(), StatusCode::BAD_REQUEST);
}

fn asked_ok(attributes: Value) -> Asked {
    asked(&body(json!({ "data": { "type": TYPE, "attributes": attributes } }))).unwrap()
}

/// C16: `withdrawn` is the one writable attribute, on the registry only.
#[test]
fn withdrawn_is_the_one_writable_attribute() {
    let id = Uuid::now_v7().to_string();
    let patch = |attributes: Value| body(json!({ "data": { "type": TYPE, "id": id, "attributes": attributes } }));
    assert_eq!(
        withdrawn_of(&patch(json!({ "withdrawn": true })), &id).unwrap(),
        Some(true)
    );
    assert_eq!(withdrawn_of(&patch(json!({})), &id).unwrap(), None);
    let error = withdrawn_of(&patch(json!({ "version": "2.0.0" })), &id).unwrap_err();
    assert_eq!(error.status(), StatusCode::BAD_REQUEST);
    assert_eq!(pointer(&error), Some("/data/attributes/version"));
    let error = withdrawn_of(&patch(json!({ "withdrawn": "yes" })), &id).unwrap_err();
    assert_eq!(pointer(&error), Some("/data/attributes/withdrawn"));
    let error = withdrawn_of(&patch(json!({ "withdrawn": true })), "other").unwrap_err();
    assert_eq!((error.status(), error.code()), (StatusCode::CONFLICT, "ID_MISMATCH"));
}

/// C16: a list leaves `manifest` out unless `fields` names it; a single read has it.
#[test]
fn manifest_only_with_sparse_fields() {
    let links = LinkBuilder::new("acme");
    let v = version("acme-example", "1.0.0", 1);
    let list = Fields::of(&query("", &LIST), true).unwrap();
    let attributes = resource(&v, &links, false, &list)["attributes"].clone();
    assert!(attributes.get("manifest").is_none());
    assert_eq!(attributes.as_object().unwrap().len(), ATTRIBUTES.len() - 1);
    let single = Fields::of(&query("", &ITEM), false).unwrap();
    let attributes = resource(&v, &links, false, &single)["attributes"].clone();
    assert_eq!(attributes["manifest"], json!({ "id": "acme-example" }));
    let named = Fields::of(&query("fields[module-versions]=moduleId,manifest", &LIST), true).unwrap();
    let attributes = resource(&v, &links, false, &named)["attributes"].clone();
    assert_eq!(
        attributes.as_object().unwrap().keys().collect::<Vec<_>>(),
        ["moduleId", "manifest"]
    );
    let error = Fields::of(&query("fields[module-versions]=secret", &LIST), true).unwrap_err();
    assert_eq!(error.status(), StatusCode::BAD_REQUEST);
    let error = Fields::of(&query("fields[other]=id", &LIST), true).unwrap_err();
    assert_eq!(error.status(), StatusCode::BAD_REQUEST);
}

/// Annex C: the resource's attributes, in order, and its self link per route.
#[test]
fn resource_is_annex_c() {
    let links = LinkBuilder::new("acme");
    let v = version("acme-example", "1.0.0", 1);
    let all = Fields::All { manifest: true };
    let tenant = resource(&v, &links, false, &all);
    assert_eq!(tenant["type"], TYPE);
    // Kn-dev spec p10/09 R14: the wire id, in the id and in the link.
    let id = wire(v.id);
    assert!(id.starts_with("mvr_"), "{id}");
    assert_eq!(tenant["id"], id);
    let keys: Vec<&str> = tenant["attributes"]
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    let mut want = ATTRIBUTES.to_vec();
    want.sort_unstable();
    let mut got = keys.clone();
    got.sort_unstable();
    assert_eq!(got, want);
    assert_eq!(tenant["attributes"]["source"], "tenant");
    assert_eq!(tenant["attributes"]["origin"], "fetched");
    assert_eq!(tenant["attributes"]["files"][0]["kind"], "manifest");
    assert_eq!(tenant["attributes"]["createdAt"], "1970-01-01T00:00:01Z");
    assert_eq!(tenant["links"]["self"], format!("/acme/api/module-versions/{id}"));
    let admin = resource(&v, &links, true, &all);
    assert_eq!(admin["links"]["self"], format!("/acme/api/admin/module-versions/{id}"));
}

/// C16: the default order is `moduleId`, then semantic version descending; `sort=createdAt`.
#[test]
fn lists_merge_and_sort_by_semver() {
    let mut versions = vec![
        version("acme-b", "1.0.0", 5),
        version("acme-a", "1.10.0", 1),
        version("acme-a", "1.9.0", 4),
        version("acme-a", "2.0.0-rc.1", 2),
        version("acme-a", "2.0.0", 3),
    ];
    sort(&mut versions, Order::Default);
    let order: Vec<(&str, &str)> = versions
        .iter()
        .map(|v| (v.module_id.as_str(), v.version.as_str()))
        .collect();
    assert_eq!(
        order,
        [
            ("acme-a", "2.0.0"),
            ("acme-a", "2.0.0-rc.1"),
            ("acme-a", "1.10.0"),
            ("acme-a", "1.9.0"),
            ("acme-b", "1.0.0"),
        ]
    );
    sort(&mut versions, Order::CreatedAt);
    let at: Vec<i64> = versions.iter().map(|v| v.created_at.as_second()).collect();
    assert_eq!(at, [1, 2, 3, 4, 5]);
    sort(&mut versions, Order::CreatedAtDesc);
    assert_eq!(versions[0].created_at.as_second(), 5);
    assert_eq!(
        Order::of(&query("sort=-createdAt", &LIST)).unwrap(),
        Order::CreatedAtDesc
    );
    assert_eq!(
        Order::of(&query("sort=version", &LIST)).unwrap_err().status(),
        StatusCode::BAD_REQUEST
    );
    assert_eq!(compare_versions("1.0.0", "1.0.0+build"), Ordering::Less);
}

/// C16: the filters; `filter[withdrawn]` is the registry's.
#[test]
fn list_filters() {
    let filter = ListFilter::of(
        &query("filter[moduleId]=acme-a,acme-b&filter[tier]=tenant", &LIST),
        false,
    )
    .unwrap();
    assert_eq!(
        filter.module_ids,
        Some(BTreeSet::from(["acme-a".to_owned(), "acme-b".to_owned()]))
    );
    assert!(filter.keeps(&version("acme-a", "1.0.0", 1)));
    assert!(!filter.keeps(&version("acme-c", "1.0.0", 1)));
    let filter = ListFilter::of(&query("filter[source]=platform", &LIST), false).unwrap();
    assert_eq!(filter.source, Some(Partition::Platform));
    assert_eq!(
        ListFilter::of(&query("filter[withdrawn]=true", &LIST), false)
            .unwrap_err()
            .status(),
        StatusCode::BAD_REQUEST
    );
    let filter = ListFilter::of(&query("filter[withdrawn]=true", &LIST), true).unwrap();
    assert_eq!(filter.withdrawn, Some(true));
    assert!(!filter.keeps(&version("acme-a", "1.0.0", 1)));
    for bad in ["filter[tier]=galaxy", "filter[source]=nowhere", "filter[name]=x"] {
        assert_eq!(
            ListFilter::of(&query(bad, &LIST), false).unwrap_err().status(),
            StatusCode::BAD_REQUEST,
            "{bad}"
        );
    }
    // The registry is the platform store only.
    assert!(ListFilter::of(&query("filter[source]=tenant", &LIST), true).is_err());
}

/// C12, C17: no free slot is `503` with `Retry-After`; the rate is `429` with it.
#[test]
fn no_slot_is_503_with_retry_after() {
    let error = no_slot();
    assert_eq!(error.status(), StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(error.retry_after_secs(), Some(1));
    let error = too_soon(0);
    assert_eq!(
        (error.status(), error.code()),
        (StatusCode::TOO_MANY_REQUESTS, "MODULE_FETCH_TOO_SOON")
    );
    assert_eq!(error.retry_after_secs(), Some(1));
    let error = quota(settings::QUOTA_VERSIONS, 2, 2);
    assert_eq!((error.status(), error.code()), (StatusCode::CONFLICT, "QUOTA_EXCEEDED"));
    assert_eq!(error.errors()[0]["meta"]["quota"], settings::QUOTA_VERSIONS);
    let error = storage_full(10, 9);
    assert_eq!(
        (error.status(), error.code()),
        (StatusCode::CONFLICT, "MODULE_STORAGE_FULL")
    );
}

/// C17: a fetched document's errors point into it with `meta.pointer`, never `source`.
#[test]
fn manifest_errors_point_into_the_manifest() {
    let error = fetch_error(&FetchError::Manifest(vec![
        Problem::Invalid {
            pointer: "/id".into(),
            constraint: "pattern",
            detail: "x".into(),
        },
        Problem::IdReserved,
    ]));
    assert_eq!(error.status(), StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(error.errors().len(), 2);
    assert_eq!(error.errors()[0]["meta"]["pointer"], "/id");
    assert_eq!(error.errors()[0]["meta"]["constraint"], "pattern");
    assert_eq!(error.errors()[1]["code"], "MODULE_ID_RESERVED");
    assert!(error.errors().iter().all(|e| e.get("source").is_none()));

    let error = fetch_error(&FetchError::Failed {
        file: "kn-package.json".into(),
        reason: Reason::Status(404),
    });
    assert_eq!(error.status(), StatusCode::BAD_GATEWAY);
    assert_eq!(error.errors()[0]["meta"]["reason"], "STATUS");
    assert_eq!(error.errors()[0]["meta"]["status"], 404);
    let error = fetch_error(&FetchError::Digest {
        file: "kn-module.json".into(),
        expected: "a".into(),
        actual: "b".into(),
        pinned: true,
    });
    assert_eq!(pointer(&error), Some("/data/attributes/sha256"));
    assert_eq!(fetch_error(&FetchError::Blocked).code(), "DESTINATION_BLOCKED");

    // Spec p4/11 → Install checks: `meta.file`, `meta.problem` and a detail naming the import.
    let refusal = core_wasm::check(
        include_bytes!("../../../core-wasm/wit/vectors/wasi-http.wasm"),
        &core_wasm::Declared::component("kn:extension/write@1.0.0"),
    )
    .unwrap_err();
    let error = fetch_error(&FetchError::Wasm {
        file: "wasm/checks.wasm".into(),
        problem: refusal,
    });
    assert_eq!(
        (error.status(), error.code()),
        (StatusCode::UNPROCESSABLE_ENTITY, "INVALID_WASM_COMPONENT")
    );
    assert_eq!(error.errors()[0]["meta"]["file"], "wasm/checks.wasm");
    assert_eq!(error.errors()[0]["meta"]["problem"], "WASM_IMPORT_NOT_ALLOWED");
    assert_eq!(
        error.errors()[0]["detail"],
        "The module's wasm code is not allowed: imports 'wasi:http/outgoing-handler@0.2.0'"
    );
    assert!(error.errors()[0].get("source").is_none());
}

/// kn-dev spec p4/09 C14: `package` is never a default attribute, a single read carries it only
/// when `fields[module-versions]` names it, and a list that names it is refused.
#[test]
fn package_is_opt_in_and_by_id_only() {
    let v = version("acme", "1.0.0", 1);
    let links = LinkBuilder::new("acme");
    let document = json!({ "formatVersion": 1, "files": [] });

    // A single read without the name: no `package`, whatever the caller read.
    let plain = Fields::of(&query("", &ITEM), false).unwrap();
    assert!(!plain.package());
    let attributes = resource_by_id(&v, &links, false, &plain, Some(document.clone()))["attributes"].clone();
    assert!(attributes.get("package").is_none());
    assert!(attributes.get("manifest").is_some());

    // Named on a single read: the document, beside only the other named attributes.
    let named = Fields::of(&query("fields[module-versions]=moduleId,package", &ITEM), false).unwrap();
    assert!(named.package());
    assert!(!named.manifest());
    let attributes = resource_by_id(&v, &links, true, &named, Some(document.clone()))["attributes"].clone();
    assert_eq!(attributes["package"], document);
    assert_eq!(attributes.as_object().unwrap().len(), 2);
    // Named, and the version has no stored document: left out, never null.
    let attributes = resource_by_id(&v, &links, false, &named, None)["attributes"].clone();
    assert!(attributes.get("package").is_none());

    // A list never serves it, with or without other names.
    for raw in [
        "fields[module-versions]=package",
        "fields[module-versions]=moduleId,package",
    ] {
        let error = Fields::of(&query(raw, &LIST), true).unwrap_err();
        assert_eq!(error.status(), StatusCode::BAD_REQUEST);
        assert_eq!(error.errors()[0]["code"], kn_jsonapi::INVALID_QUERY);
        assert_eq!(
            error.errors()[0].pointer("/source/parameter").and_then(Value::as_str),
            Some("fields[module-versions]")
        );
    }
    // A list's resource never has the member.
    let list = Fields::of(&query("", &LIST), true).unwrap();
    assert!(
        resource(&v, &links, false, &list)["attributes"]
            .get("package")
            .is_none()
    );
}

/// Kn-dev spec p4/13 C8: registering an id the seed holds or ever held is `422 MODULE_ID_RESERVED`
/// naming the id, at the manifest's `/id`.
#[test]
fn a_seed_id_is_reserved() {
    let error = id_reserved("kn-notify");
    assert_eq!(error.status(), StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(error.code(), "MODULE_ID_RESERVED");
    assert_eq!(error.errors()[0]["meta"]["id"], "kn-notify");
    assert_eq!(error.errors()[0]["meta"]["pointer"], "/id");
    assert!(error.errors()[0].get("source").is_none());
}
