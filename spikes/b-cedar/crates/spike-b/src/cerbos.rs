//! Talks to a real Cerbos PDP: pushes the oracle's generated policies through the Admin API
//! and records the PDP's decision for every decision-table row.

use std::collections::BTreeMap;
use std::path::Path;
use std::time::{Duration, Instant};

use kn_authz_cedar::table::{Effect, Row};
use serde_json::{Value, json};

const ADMIN_AUTH: &str = "Basic Y2VyYm9zOmNlcmJvc0FkbWlu"; // cerbos:cerbosAdmin (IT test credential)

fn agent() -> ureq::Agent {
    ureq::Agent::config_builder()
        .http_status_as_error(false)
        .timeout_global(Some(Duration::from_secs(30)))
        .build()
        .into()
}

#[derive(Debug, serde::Serialize)]
pub struct PushResult {
    pub file: String,
    pub ok: bool,
    pub status: u16,
    pub body: String,
}

/// Pushes one policy per Admin API call (as `CerbosPolicySyncService.pushPolicy` does), base
/// policies first, then each tenant's derived roles before its resource policies.
pub fn push_all(url: &str, policies_dir: &Path, tenants: &[String]) -> Vec<PushResult> {
    let agent = agent();
    let mut files: Vec<std::path::PathBuf> = Vec::new();
    for kind in ["system_feature", "collection", "field", "record"] {
        files.push(policies_dir.join(format!("base_{kind}.json")));
    }
    for t in tenants {
        for name in ["derived_roles", "system_feature", "collection", "field", "record"] {
            files.push(policies_dir.join(t).join(format!("{name}.json")));
        }
    }
    let mut out = Vec::new();
    for f in files {
        let policy: Value =
            serde_json::from_str(&std::fs::read_to_string(&f).expect("policy file")).expect("json");
        let body = json!({ "policies": [policy] });
        // the store can lag the health endpoint on a fresh container, and 0.42's sqlite store
        // answers SQLITE_BUSY (HTTP 500) while it compiles the previous push: retry
        let mut attempt = 0;
        let (status, text) = loop {
            let mut resp = agent
                .put(format!("{url}/admin/policy"))
                .header("Authorization", ADMIN_AUTH)
                .send_json(&body)
                .expect("admin api");
            let status = resp.status().as_u16();
            let text = resp.body_mut().read_to_string().unwrap_or_default();
            attempt += 1;
            if (200..300).contains(&status) || attempt >= 20 {
                break (status, text);
            }
            std::thread::sleep(Duration::from_millis(500));
        };
        out.push(PushResult {
            file: f.strip_prefix(policies_dir).unwrap_or(&f).display().to_string(),
            ok: (200..300).contains(&status),
            status,
            body: text.chars().take(600).collect(),
        });
    }
    out
}

/// Fills `row.cerbos` for every row. Rows are grouped per (scope, kind, principal, resource)
/// into one Cerbos resource entry carrying all its actions; entries are sent 50 per call
/// (the PDP's default batch limit, as `CerbosAuthorizationService` does).
pub fn check_all(url: &str, rows: &mut [Row]) -> CheckStats {
    let agent = agent();
    // group key -> row indexes
    let mut groups: BTreeMap<(String, String, String), Vec<usize>> = BTreeMap::new();
    for (i, r) in rows.iter().enumerate() {
        let pkey = serde_json::to_string(&(r.scope.as_str(), r.kind, &r.principal.id, &r.principal.attr))
            .expect("key");
        let rkey = serde_json::to_string(&(&r.resource.id, &r.resource.attr)).expect("key");
        groups.entry((pkey, rkey, String::new())).or_default().push(i);
    }
    // principal key -> resources
    let mut by_principal: BTreeMap<String, Vec<Vec<usize>>> = BTreeMap::new();
    for ((pkey, _, _), idxs) in groups {
        by_principal.entry(pkey).or_default().push(idxs);
    }
    let mut stats = CheckStats::default();
    for (_, resources) in by_principal {
        for chunk in resources.chunks(50) {
            let first = &rows[chunk[0][0]];
            let principal = json!({
                "id": first.principal.id,
                "roles": ["user"],
                "attr": first.principal.attr,
            });
            let res: Vec<Value> = chunk
                .iter()
                .map(|idxs| {
                    let r = &rows[idxs[0]];
                    let actions: Vec<&str> = idxs.iter().map(|&i| rows[i].action.as_str()).collect();
                    json!({
                        "actions": actions,
                        "resource": {
                            "kind": r.kind.cerbos_name(),
                            "id": r.resource.id,
                            "scope": r.scope,
                            "attr": r.resource.attr,
                        }
                    })
                })
                .collect();
            let body = json!({ "requestId": "spike-b", "principal": principal, "resources": res });
            let started = Instant::now();
            let mut resp =
                agent.post(format!("{url}/api/check/resources")).send_json(&body).expect("check");
            stats.calls += 1;
            stats.total += started.elapsed();
            let status = resp.status().as_u16();
            let v: Value = resp.body_mut().read_json().expect("check json");
            if status != 200 {
                stats.errors += 1;
                for idxs in chunk {
                    for &i in idxs {
                        rows[i].cerbos = Some(Effect::Deny);
                        rows[i].cerbos_error = Some(format!("{status}: {}", v["message"]));
                    }
                }
                continue;
            }
            let results = v["results"].as_array().expect("results");
            assert_eq!(results.len(), chunk.len());
            for (idxs, result) in chunk.iter().zip(results) {
                assert_eq!(result["resource"]["id"], json!(rows[idxs[0]].resource.id));
                if result.get("validationErrors").is_some() {
                    stats.validation_errors += 1;
                }
                for &i in idxs {
                    let eff = result["actions"][rows[i].action.as_str()].as_str().unwrap_or("");
                    rows[i].cerbos =
                        Some(if eff == "EFFECT_ALLOW" { Effect::Allow } else { Effect::Deny });
                }
            }
        }
    }
    stats
}

#[derive(Debug, Default, serde::Serialize)]
pub struct CheckStats {
    pub calls: usize,
    #[serde(skip)]
    pub total: Duration,
    pub validation_errors: usize,
    pub errors: usize,
}

/// One `/api/check/resources` call per row (the worker's `checkRecordAccess` shape); returns
/// the per-call latencies in µs and the total time.
pub fn check_one_by_one(url: &str, rows: &mut [Row]) -> (Vec<f64>, Duration) {
    let agent = agent();
    let mut lat = Vec::with_capacity(rows.len());
    let started = Instant::now();
    for r in rows.iter_mut() {
        let body = json!({
            "requestId": "spike-b-bench",
            "principal": {"id": r.principal.id, "roles": ["user"], "attr": r.principal.attr},
            "resources": [{
                "actions": [r.action],
                "resource": {"kind": r.kind.cerbos_name(), "id": r.resource.id, "scope": r.scope, "attr": r.resource.attr}
            }]
        });
        let s = Instant::now();
        let mut resp = agent.post(format!("{url}/api/check/resources")).send_json(&body).expect("check");
        let v: Value = resp.body_mut().read_json().expect("json");
        lat.push(s.elapsed().as_secs_f64() * 1e6);
        let eff = v["results"][0]["actions"][r.action.as_str()].as_str().unwrap_or("");
        r.cerbos = Some(if eff == "EFFECT_ALLOW" { Effect::Allow } else { Effect::Deny });
    }
    (lat, started.elapsed())
}
