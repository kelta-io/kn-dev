//! Rule 10 (spec p2/40 C8): every list route of the table either refuses `page[...]` or answers it
//! with its pagination links, so a list cannot quietly page without them.

use super::*;

/// The one list that serves the top page only (spec p2/32 C3): `self`, no `first` or `last`.
const TOP_PAGE_ONLY: &[&str] = &["/{slug}/api/_search"];

/// A user collection, so its collection history answers too (spec p2/30 C15).
const COLLECTION: &str = "projects";

/// The lists paged by a cursor (kn-dev spec p6/12 → Documents, p6/17 → form documents, p8/10 R7 → agent views, p8/19
/// R15 → launchable flows, p10/05, p10/06): `self`, and `next` while more follow; a cursor has no `last`.
const CURSOR_PAGES: &[&str] = &[
    "/{slug}/api/documents",
    "/{slug}/api/form-documents",
    "/{slug}/api/agent-views",
    "/{slug}/api/launchable-flows",
    // Kn-dev spec p10/05 and p10/06: snapshots and calculation runs page by `page[after]`.
    "/{slug}/api/data-snapshots",
    "/{slug}/api/calculation-runs",
    // Kn-dev spec p10/19: the audit lists give their newest page and `self`.
    "/{slug}/api/audit-custom-types",
    "/{slug}/api/audit-verifications",
    "/{slug}/api/audit-exports",
    "/{slug}/api/audit-signing-keys",
    "/{slug}/api/admin/audit-verifications",
    "/{slug}/api/admin/audit-exports",
    "/{slug}/api/admin/audit-signing-keys",
];

/// The query a list needs besides the page: search takes its text, a record's documents name
/// the record and so do its forms (kn-dev spec p6/17), node usage names the node whose children it lists (kn-dev spec p9/11 R24),
/// a report's versions name the report (kn-dev spec p11/04 R7), a schedule's runs the schedule and a run's
/// messages the run (kn-dev spec p11/06 R12).
fn required_query(path: &str, record: &str, root: &str, [report, schedule, run]: [&str; 3]) -> String {
    match path {
        "/{slug}/api/report-schedule-runs" => format!("&filter[schedule]={schedule}"),
        "/{slug}/api/report-deliveries" => format!("&filter[run]={run}"),
        "/{slug}/api/report-versions" => format!("&filter[report]={report}"),
        "/{slug}/api/org-node-usage" => format!("&filter[parent][eq]={root}"),
        "/{slug}/api/_search" => "&filter[text]=a".to_owned(),
        "/{slug}/api/documents" | "/{slug}/api/form-documents" => {
            format!("&filter[collection]={COLLECTION}&filter[record]={record}")
        }
        _ => String::new(),
    }
}

/// The lists the walk reaches through its placeholders: a collection, one of its records and a
/// config type.
fn concrete(path: &str, slug: &str, record: &str) -> Option<String> {
    let segments: Option<Vec<String>> = path
        .split('/')
        .map(|segment| match segment {
            "{slug}" => Some(slug.to_owned()),
            "{collection}" => Some(COLLECTION.to_owned()),
            "{id}" if path.starts_with("/{slug}/api/{collection}/") => Some(record.to_owned()),
            "{type}" => Some("profiles".to_owned()),
            s if s.starts_with('{') => None,
            s => Some(s.to_owned()),
        })
        .collect();
    segments.map(|segments| segments.join("/"))
}

fn refuses_page(body: &Value) -> bool {
    body["errors"].as_array().is_some_and(|errors| {
        errors.iter().any(|error| {
            error["source"]["parameter"]
                .as_str()
                .is_some_and(|p| p.starts_with("page["))
        })
    })
}

#[sqlx::test(migrations = false)]
async fn every_list_route_refuses_page_or_links_it(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    // The audit lists read `audit-events`, which a tenant admin holds only with VIEW_AUDIT
    // (kn-dev spec p10/19 R21).
    let profile = h.profile(&h.a, "System Administrator").await;
    h.execute(
        "INSERT INTO profile_system_permission (id, tenant_id, profile_id, permission_name, updated_at) \
         VALUES (gen_random_uuid(), $1, $2, 'VIEW_AUDIT', now())",
        h.a.uuid(),
        profile,
    )
    .await;
    let projects = definition(COLLECTION, json!([{"name": "title", "type": "STRING"}]));
    let define = definitions_path(&h.a, None);
    let (status, body) = h
        .call(Method::POST, &define, &h.a, Some(h.a.admin), Some(projects))
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let (status, body) = h.post(&h.a, h.a.admin, COLLECTION, json!({"title": "one"})).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let record = body["data"]["id"].as_str().unwrap().to_owned();
    let definition = json!({"schemaVersion": 1, "datasets": [
        {"key": "all", "title": "All", "collection": COLLECTION, "values": [{"key": "n", "fn": "count"}]}]});
    let named = json!({"displayName": "All", "definition": definition});
    let (status, body) = h.post(&h.a, h.a.admin, "reports", named).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let report = body["data"]["id"].as_str().unwrap().to_owned();
    let mut sent = Vec::new();
    for (collection, attributes, of, id) in [
        (
            "report-schedules",
            json!({"cron": "0 6 1 1 *", "timeZone": "Europe/Zurich", "channels": ["email"], "summary": false,
                "recipients": [{"kind": "user", "id": h.a.admin}]}),
            ("report", "reports"),
            report.clone(),
        ),
        (
            "report-schedule-runs",
            json!({}),
            ("schedule", "report-schedules"),
            String::new(),
        ),
    ] {
        let id = sent.last().cloned().unwrap_or(id);
        let body = json!({"data": {"type": collection, "attributes": attributes,
            "relationships": {of.0: {"data": {"type": of.1, "id": id}}}}});
        let path = format!("/{}/api/{collection}", h.a.slug);
        let (status, body) = h.call(Method::POST, &path, &h.a, Some(h.a.admin), Some(body)).await;
        assert!(status.is_success(), "{status} {body}");
        sent.push(body["data"]["id"].as_str().unwrap().to_owned());
    }
    // The root's id is the tenant's (kn-dev spec p9/01).
    let root = h.registry.prefixes().wire("org-nodes", &h.a.uuid().to_string());
    let table = include_str!("../snapshots/kn_core__routes__tests__route_table.snap");
    let mut paged = Vec::new();
    let mut problems = Vec::new();
    for line in table.lines() {
        let Some(("GET", path)) = line.split_once(' ') else {
            continue;
        };
        if !path.starts_with("/{slug}/api/") {
            continue;
        }
        let Some(concrete) = concrete(path, h.a.slug, &record) else {
            continue;
        };
        let (status, body) = h
            .get(
                &format!(
                    "{concrete}?page[size]=1{}",
                    required_query(path, &record, &root, [&report, &sent[0], &sent[1]])
                ),
                &h.a,
                h.a.admin,
            )
            .await;
        if status == StatusCode::BAD_REQUEST && refuses_page(&body) {
            continue;
        }
        if status != StatusCode::OK {
            problems.push(format!("{path}: {status} {body}"));
            continue;
        }
        if !body["data"].is_array() {
            continue;
        }
        paged.push(path);
        let names: &[&str] = if TOP_PAGE_ONLY.contains(&path) || CURSOR_PAGES.contains(&path) {
            &["self"]
        } else {
            &["self", "first", "last"]
        };
        for name in names {
            if !body["links"][*name].is_string() {
                problems.push(format!("{path}: no links.{name}: {body}"));
            }
        }
    }
    assert!(problems.is_empty(), "{problems:#?}");
    for path in [
        "/{slug}/api/_search",
        "/{slug}/api/documents",
        "/{slug}/api/form-documents",
        "/{slug}/api/report-versions",
        "/{slug}/api/report-schedules",
        "/{slug}/api/report-schedule-runs",
        "/{slug}/api/report-deliveries",
        "/{slug}/api/report-subscriptions",
        "/{slug}/api/admin/report-schedule-registrations",
        "/{slug}/api/agent-views",
        "/{slug}/api/admin/config/applies",
        "/{slug}/api/admin/config/audit",
        "/{slug}/api/admin/config/types/{type}/items",
        "/{slug}/api/{collection}",
        "/{slug}/api/{collection}/_history",
        "/{slug}/api/{collection}/{id}/_history",
    ] {
        assert!(paged.contains(&path), "{path} pages: {paged:?}");
    }
}
