use serde_json::{Map, json};

use super::{
    Request, choices_path, external_url, image_url, redirect_target, request_path_allowed,
    route_listed, upload_allowed,
};
use crate::io::{HttpCont, Io};

#[test]
fn open_external_refuses_javascript() {
    for refused in [
        "javascript:alert(1)",
        "JavaScript:alert(1)",
        " javascript:alert(1)",
        "data:text/html,<b>x</b>",
        "file:///etc/passwd",
        "blob:https://a.example/1",
        "vbscript:x",
        "https://user:pass@a.example/",
        "https:///nohost",
        "mailto:",
        "/relative",
        "https://a.example/\\evil",
        "https://a.example/\nx",
        "",
    ] {
        assert_eq!(external_url(refused), None, "{refused}");
    }
    for allowed in [
        "https://a.example/x?y=1",
        "http://a.example",
        "mailto:someone@a.example",
        "tel:+15551234",
    ] {
        assert_eq!(external_url(allowed), Some(allowed), "{allowed}");
    }
    let mut io = Io::default();
    assert!(!io.open_external("javascript:alert(1)", true));
    assert!(io.effects.is_empty());
    assert!(io.open_external("https://a.example/", true));
    assert_eq!(io.effects[0]["kind"], "openExternal");
}

#[test]
fn redirect_rules() {
    let route = json!({"module": "billing", "key": "checkout", "answer": {"kind": "redirect", "hosts": ["checkout.example.com"]}});
    assert_eq!(
        redirect_target("https://checkout.example.com/s/1", &route),
        Some("https://checkout.example.com/s/1")
    );
    assert_eq!(
        redirect_target("https://CHECKOUT.example.com/s/1", &route),
        Some("https://CHECKOUT.example.com/s/1")
    );
    for refused in [
        "http://checkout.example.com/s/1",
        "https://evil.example.com/s/1",
        "https://checkout.example.com.evil.example/",
        "https://user@checkout.example.com/",
        "https://checkout.example.com:8443/",
        "javascript:alert(1)",
        "//checkout.example.com/",
    ] {
        assert_eq!(redirect_target(refused, &route), None, "{refused}");
    }
    let no_answer = json!({"module": "billing", "key": "plans"});
    assert_eq!(
        redirect_target("https://checkout.example.com/", &no_answer),
        None
    );
}

#[test]
fn upload_origin_must_be_listed() {
    let origins = ["https://files.example.com", "https://cdn.example.com:8443"];
    assert!(upload_allowed(
        "https://files.example.com/bucket/key?sig=1",
        &origins
    ));
    assert!(upload_allowed(
        "https://files.example.com:443/bucket/key",
        &origins
    ));
    assert!(upload_allowed("https://cdn.example.com:8443/k", &origins));
    for refused in [
        "http://files.example.com/bucket/key",
        "https://other.example.com/bucket/key",
        "https://files.example.com.evil.example/k",
        "https://u@files.example.com/k",
        "https://cdn.example.com/k",
        "file:///k",
    ] {
        assert!(!upload_allowed(refused, &origins), "{refused}");
    }
    assert!(!upload_allowed("https://files.example.com/k", &[]));
}

#[test]
fn an_upload_effect_takes_only_the_links_headers_and_a_handle() {
    let origins = ["https://files.example.com"];
    let cont = || crate::io::HttpCont::Block {
        controller: 1,
        node: "n".into(),
        step: "put".into(),
    };
    let mut headers = serde_json::Map::new();
    headers.insert("content-type".into(), json!("text/plain"));
    let mut io = Io::default();
    let url = "https://files.example.com/k?sig=1";
    assert!(
        io.upload(1, url, headers.clone(), "f1", &origins, cont())
            .is_some()
    );
    assert_eq!(io.effects[0]["kind"], "upload");
    assert_eq!(io.effects[1]["kind"], "timer");
    for file in ["f0", "f", "x1", "f01", "../f1"] {
        let mut io = Io::default();
        assert!(
            io.upload(1, url, headers.clone(), file, &origins, cont())
                .is_none(),
            "{file}"
        );
        assert!(io.effects.is_empty());
    }
    for (name, value) in [
        ("authorization", json!("Bearer t")),
        ("cookie", json!("a=b")),
        ("content-length", json!("3")),
        ("content-type", json!(3)),
    ] {
        let mut refused = headers.clone();
        refused.insert(name.into(), value);
        let mut io = Io::default();
        assert!(
            io.upload(1, url, refused, "f1", &origins, cont()).is_none(),
            "{name}"
        );
        assert!(io.effects.is_empty());
    }
    let mut io = Io::default();
    assert!(
        io.upload(
            1,
            "https://other.example.com/k",
            headers,
            "f1",
            &origins,
            cont()
        )
        .is_none()
    );
    assert!(io.effects.is_empty());
}

#[test]
fn navigate_only_to_manifest_routes() {
    let manifest = json!({"routes": [{"name": "acme.records"}, "core.app.home"]});
    assert!(route_listed(&manifest, "acme.records"));
    assert!(route_listed(&manifest, "core.app.home"));
    assert!(!route_listed(&manifest, "acme.secret"));
    assert!(!route_listed(&json!({}), "acme.records"));
    let mut io = Io::default();
    assert!(!io.navigate(&manifest, "acme.secret", Map::new(), false));
    assert!(io.effects.is_empty());
    assert!(io.navigate(&manifest, "acme.records", Map::new(), false));
    assert_eq!(io.effects[0]["route"], "acme.records");
}

#[test]
fn http_paths_stay_in_the_workspace() {
    for allowed in [
        "/api/items",
        "/api/items/0190a0c0",
        "/modules/billing/invoices/1",
    ] {
        assert!(request_path_allowed(allowed), "{allowed}");
    }
    for refused in [
        "https://evil.example/api/items",
        "//evil.example/api/items",
        "/api/../internal/x",
        "/api/%2e%2e/internal",
        "/api/a%2Fb",
        "/api/a?x=1",
        "/internal/tenants",
        "/api/a\\b",
        "api/items",
    ] {
        assert!(!request_path_allowed(refused), "{refused}");
    }
    let mut io = Io::default();
    let cont = HttpCont::Render {
        session: 1,
        generation: 1,
    };
    assert_eq!(
        io.http(
            1,
            Request::get("https://evil.example/x", Vec::new(), 10),
            cont.clone()
        ),
        None
    );
    assert!(io.effects.is_empty());
    let mut request = Request::get("/api/items", Vec::new(), 10);
    request
        .headers
        .insert("Authorization".to_owned(), json!("Bearer x"));
    assert_eq!(io.http(1, request, cont), None);
    assert!(io.effects.is_empty());
}

#[test]
fn a_download_names_only_a_module_path() {
    let cont = || crate::io::HttpCont::Block {
        controller: 1,
        node: "table".into(),
        step: "action:j1/2".into(),
    };
    for refused in [
        "/api/records/x",
        "/modules/../api/x",
        "/modules/a/%2e%2e/b",
        "/modules/a%2fb",
        "//evil.example/modules/a",
        "https://evil.example/modules/a",
        "/modules/a?x=1",
        "/modules/a\\b",
        "modules/a",
    ] {
        let mut io = Io::default();
        assert_eq!(io.download(1, refused, "f.log", cont()), None, "{refused}");
        assert!(io.effects.is_empty(), "{refused}");
    }
    let mut io = Io::default();
    assert!(
        io.download(1, "/modules/ops/jobs/j1/log", "f.log", cont())
            .is_some()
    );
    assert_eq!(io.effects[0]["kind"], "files.save");
    assert_eq!(io.effects[0]["path"], "/modules/ops/jobs/j1/log");
    assert_eq!(io.effects[0]["maxBytes"], super::MAX_SAVE_BYTES);
    assert_eq!(io.effects[1]["kind"], "timer");
}

#[test]
fn image_urls_are_https_only() {
    for refused in [
        "http://insecure.example.test/a.png",
        "HTTP://a.example/x.png",
        "data:image/png;base64,AAAA",
        "javascript:alert(1)",
        "https://user@a.example/x.png",
        "https:///x.png",
        "//a.example/x.png",
        "/api/x.png",
        "https://a.example/\\x.png",
        "https://a.example/ x.png",
    ] {
        assert_eq!(image_url(refused), None, "{refused}");
    }
    let long = format!("https://a.example/{}", "x".repeat(2049));
    assert_eq!(image_url(&long), None);
    for allowed in [
        "https://images.example.test/a.png",
        "HTTPS://a.example:8443/t/1/2/3.png?k=v",
    ] {
        assert_eq!(image_url(allowed), Some(allowed), "{allowed}");
    }
}

/// Kn-dev spec p9/13 R14: `choicesFrom` is one named list under the workspace's `/api/`.
#[test]
fn choices_from_stays_in_the_workspace() {
    for allowed in ["/api/assignable-profiles", "/api/org-nodes", "/api/a1"] {
        assert_eq!(choices_path(allowed), Some(allowed), "{allowed}");
    }
    for refused in [
        "/api/",
        "/api/Profiles",
        "/api/1profiles",
        "/api/profiles/1",
        "/api/profiles?filter=x",
        "/api/profiles#x",
        "/api/..",
        "/api/%2e%2e",
        "/api/a%2Fb",
        "/modules/acme/list",
        "https://a.example/api/profiles",
        "//a.example/api/profiles",
        "api/profiles",
        "/api/pro files",
        "/api/profiles\\x",
        "",
    ] {
        assert_eq!(choices_path(refused), None, "{refused}");
    }
}

/// Kn-dev spec p8/26 R26: `files.save` of a workspace file names only a list's `_export` or a job's
/// results, a closed query, and the two media types.
#[test]
fn saved_workspace_files_are_the_export_and_the_results() {
    use super::{SaveRequest, save_path_allowed};
    for allowed in [
        "/api/items/_export",
        "/api/bulk-jobs/0190-a/results",
        "/api/report-files/0190-a/content",
    ] {
        assert!(save_path_allowed(allowed), "{allowed}");
    }
    for refused in [
        "/api/items",
        "/api/items/_export/x",
        "/api/items/records",
        "/api/bulk-jobs/j1",
        "/api/bulk-jobs/j1/results/x",
        "/api/../_export",
        "/api/report-files/0190-a",
        "/api/report-files/a/../content",
        "/api/report-files/0190-a/content/x",
        "/api/a%2Fb/_export",
        "/api/items/_export?x=1",
        "/modules/ops/_export",
        "//evil.example/api/items/_export",
        "/api//_export",
    ] {
        assert!(!save_path_allowed(refused), "{refused}");
    }
    let cont = || HttpCont::Block {
        controller: 1,
        node: "n".into(),
        step: "s".into(),
    };
    let query = vec![
        ("filter[name][eq]".to_owned(), "a".to_owned()),
        ("fileFormat".to_owned(), "csv".to_owned()),
    ];
    fn file<'a>(path: &'a str, accept: &'a str, query: &'a [(String, String)]) -> SaveRequest<'a> {
        SaveRequest {
            path,
            query,
            accept,
            name: "x.csv",
        }
    }
    let mut io = Io::default();
    assert!(
        io.save(1, &file("/api/items/_export", "text/csv", &query), cont())
            .is_some()
    );
    assert_eq!(io.effects[0]["kind"], "files.save");
    assert_eq!(
        io.effects[0]["query"][0],
        serde_json::json!(["filter[name][eq]", "a"])
    );
    assert_eq!(io.effects[0]["accept"], "text/csv");
    let report = "/api/report-files/0190-a/content";
    for accept in ["application/pdf", "text/csv"] {
        let asked = Io::default().save(1, &file(report, accept, &[]), cont());
        assert!(asked.is_some(), "{accept}");
    }
    for (path, accept, bad) in [
        ("/api/items/_export", "text/html", vec![]),
        ("/api/items", "text/csv", vec![]),
        ("/api/items/_export", "application/pdf", vec![]),
        (
            "/api/report-files/0190-a/content",
            "application/json",
            vec![],
        ),
        (
            "/api/items/_export",
            "text/csv",
            vec![("page[size]".to_owned(), "1".to_owned())],
        ),
        (
            "/api/items/_export",
            "text/csv",
            vec![("sort".to_owned(), "a\nb".to_owned())],
        ),
    ] {
        let mut io = Io::default();
        let refused = io.save(1, &file(path, accept, &bad), cont());
        assert_eq!(refused, None, "{path} {accept}");
        assert!(io.effects.is_empty());
    }
}
