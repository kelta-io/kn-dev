//! `spike-b bench [<cerbos-url>]`: Cedar decision throughput and latency on one realistic
//! tenant (22 collections, 17 profiles, 20 system permissions, ~60 field permissions, 10
//! custom rules — the shape `CerbosPolicyGenerator`'s Javadoc quotes for the ~27 ms case),
//! single-threaded. With a URL, the same record checks against a real Cerbos PDP over HTTP.

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use cedar_policy::{Authorizer, PolicySet, PrincipalConstraint};
use kn_authz_cedar::compile::{self, Compiled, Options};
use kn_authz_cedar::model::{Collection, CustomRule, Field, Fixture, ObjectPermission, OwnerScope, Profile};
use kn_authz_cedar::request::{Check, Clock};
use kn_authz_cedar::residual_sql::SqlTable;
use kn_authz_cedar::table::{Kind, PrincipalIn, ResourceIn, Row};
use serde_json::{Map, Value, json};

use crate::{cerbos, root, write_json};

pub const TENANT: &str = "tenant-perf";

const COLLECTIONS: [&str; 22] = [
    "accounts", "contacts", "leads", "opportunities", "cases", "tasks", "events", "products", "orders", "invoices", "payments",
    "quotes", "contracts", "assets", "projects", "milestones", "timesheets", "expenses", "vendors", "shipments", "returns", "notes",
];
const PERMS: [&str; 20] = [
    "API_ACCESS", "VIEW_SETUP", "CUSTOMIZE_APPLICATION", "MANAGE_USERS", "MANAGE_GROUPS", "MANAGE_SHARING", "VIEW_ALL_DATA",
    "MODIFY_ALL_DATA", "MANAGE_REPORTS", "MANAGE_DASHBOARDS", "MANAGE_FLOWS", "MANAGE_APPROVALS", "MANAGE_EMAIL",
    "MANAGE_INTEGRATIONS", "VIEW_AUDIT", "EXPORT_DATA", "IMPORT_DATA", "MANAGE_PICKLISTS", "MANAGE_LAYOUTS", "MANAGE_MODULES",
];
const FIELDS: [(&str, &str); 12] = [
    ("name", "STRING"), ("status", "PICKLIST"), ("region", "PICKLIST"), ("amount", "CURRENCY"), ("priority", "INTEGER"),
    ("archived", "BOOLEAN"), ("ownerEmail", "EMAIL"), ("owner", "LOOKUP"), ("dueAt", "DATETIME"), ("notes", "TEXT"),
    ("code", "STRING"), ("score", "PERCENT"),
];

/// The synthetic realistic tenant (also written to `out/fixtures` by `prepare`, so the Java
/// oracle generates its Cerbos policies).
pub fn fixture() -> Fixture {
    let collections: Vec<Collection> = COLLECTIONS
        .iter()
        .enumerate()
        .map(|(i, n)| Collection {
            id: format!("c-{i:02}"),
            name: n.to_string(),
            active: true,
            fields: FIELDS.iter().map(|(f, t)| Field { name: f.to_string(), ty: t.to_string() }).collect(),
            owner_field: None,
            owner_scope: OwnerScope::None,
            owner_scope_reads: true,
        })
        .collect();
    let mut profiles = Vec::new();
    let mut field_count = 0;
    for p in 0..17usize {
        let mut sys = BTreeMap::new();
        for (j, perm) in PERMS.iter().enumerate() {
            let grant = if p == 0 {
                true
            } else if *perm == "VIEW_ALL_DATA" {
                p == 1
            } else if *perm == "MODIFY_ALL_DATA" {
                false
            } else {
                (p + j) % 3 == 0 || j == 0
            };
            if grant {
                sys.insert(perm.to_string(), true);
            }
        }
        let mut obj = BTreeMap::new();
        for (c, _) in COLLECTIONS.iter().enumerate() {
            if p == 0 || (p * 7 + c * 3) % 5 != 0 {
                obj.insert(
                    format!("c-{c:02}"),
                    ObjectPermission {
                        can_create: p == 0 || (p + c) % 3 == 0,
                        can_read: true,
                        can_edit: p == 0 || (p + c) % 2 == 0,
                        can_delete: p == 0 || (p + c) % 7 == 0,
                    },
                );
            }
        }
        let mut fp: BTreeMap<String, BTreeMap<String, String>> = BTreeMap::new();
        if p > 0 && p <= 15 {
            for k in 0..4usize {
                let coll = COLLECTIONS[(p * 3 + k) % 22];
                let field = FIELDS[(p + k * 2) % 12].0;
                let vis = ["HIDDEN", "READ_ONLY", "MASKED", "READ_ONLY"][k];
                fp.entry(coll.to_string()).or_default().insert(field.to_string(), vis.to_string());
                field_count += 1;
            }
        }
        profiles.push(Profile {
            id: format!("p-{p:02}"),
            name: format!("Profile {p}"),
            system_permissions: sys,
            object_permissions: obj,
            field_permissions: fp,
        });
    }
    let _ = field_count;
    let rule = |id: &str, p: usize, c: usize, action: &str, effect: &str, cond: Value| CustomRule {
        id: id.into(),
        profile_id: format!("p-{p:02}"),
        collection_id: format!("c-{c:02}"),
        action: action.into(),
        effect: effect.into(),
        condition: Some(cond),
        enabled: Some(true),
    };
    let custom_rules = vec![
        rule("perf-closed", 3, 0, "edit", "EFFECT_DENY", json!({"field": "status", "operator": "equals", "value": "closed"})),
        rule("perf-own", 4, 1, "edit", "EFFECT_ALLOW", json!({"field": "createdBy", "operator": "equals", "value": "$CURRENT_USER"})),
        rule("perf-region", 5, 2, "read", "EFFECT_DENY", json!({"expression": "R.attr.region in [\"EU\", \"US\"]"})),
        rule("perf-amount", 6, 3, "edit", "EFFECT_DENY", json!({"field": "amount", "operator": "greater_than", "value": 10000})),
        rule("perf-name", 7, 4, "read", "EFFECT_ALLOW", json!({"field": "name", "operator": "contains", "value": "test"})),
        rule("perf-email", 8, 5, "edit", "EFFECT_ALLOW", json!({"expression": "R.attr.ownerEmail == P.id"})),
        rule("perf-archived", 9, 6, "edit", "EFFECT_DENY", json!({"expression": "has(R.attr.archived) && R.attr.archived == true"})),
        rule("perf-prio", 10, 7, "delete", "EFFECT_ALLOW", json!({"expression": "R.attr.priority >= 3 && R.attr.status != \"new\""})),
        rule("perf-regex", 11, 8, "read", "EFFECT_ALLOW", json!({"expression": "R.attr.name.matches(\"^[A-Z]\")"})),
        rule("perf-size", 12, 9, "edit", "EFFECT_DENY", json!({"expression": "size(R.attr.name) > 10"})),
    ];
    Fixture { tenant_id: TENANT.into(), collections, profiles, custom_rules }
}

struct Lcg(u64);
impl Lcg {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        self.0 >> 33
    }
    fn pick<'a, T>(&mut self, items: &'a [T]) -> &'a T {
        &items[(self.next() as usize) % items.len()]
    }
}

fn principal(p: usize, u: usize) -> PrincipalIn {
    let mut a = Map::new();
    a.insert("profileId".into(), json!(format!("p-{p:02}")));
    a.insert("tenantId".into(), json!(TENANT));
    a.insert("userId".into(), json!(format!("aaaaaaaa-0000-0000-0000-{u:012}")));
    a.insert("geoCountry".into(), json!(""));
    PrincipalIn { id: format!("user{u}@example.test"), attr: a }
}

fn record_attrs(rng: &mut Lcg, coll: &str) -> Map<String, Value> {
    let mut a = Map::new();
    a.insert("collectionId".into(), json!(coll));
    a.insert("tenantId".into(), json!(TENANT));
    a.insert("name".into(), json!(*rng.pick(&["Acme test", "Globex", "initech", "Umbrella Corporation Ltd", "test-co"])));
    a.insert("status".into(), json!(*rng.pick(&["new", "open", "closed"])));
    a.insert("region".into(), json!(*rng.pick(&["EU", "US", "APAC"])));
    a.insert("amount".into(), json!((rng.next() % 2_000_000) as f64 / 100.0));
    a.insert("priority".into(), json!(rng.next() % 5));
    a.insert("archived".into(), json!(rng.next() % 4 == 0));
    a.insert("ownerEmail".into(), json!(format!("user{}@example.test", rng.next() % 50)));
    a.insert("owner".into(), json!(format!("aaaaaaaa-0000-0000-0000-{:012}", rng.next() % 50)));
    a.insert("createdBy".into(), json!(format!("aaaaaaaa-0000-0000-0000-{:012}", rng.next() % 50)));
    a.insert("dueAt".into(), json!("2026-03-01T12:00:00Z"));
    a.insert("notes".into(), json!("lorem ipsum"));
    a.insert("code".into(), json!(format!("X-{}", rng.next() % 1000)));
    a.insert("score".into(), json!((rng.next() % 10_000) as f64 / 100.0));
    a
}

struct Req {
    kind: Kind,
    action: &'static str,
    principal: PrincipalIn,
    resource: ResourceIn,
}

fn workload(n: usize) -> Vec<Req> {
    let mut rng = Lcg(42);
    let mut out = Vec::with_capacity(n);
    for i in 0..n {
        let p = (rng.next() % 17) as usize;
        let u = (rng.next() % 50) as usize;
        let ci = (rng.next() % 22) as usize;
        let coll = COLLECTIONS[ci];
        let roll = rng.next() % 100;
        let (kind, action, resource) = if roll < 60 {
            let action = *rng.pick(&["read", "read", "read", "read", "read", "read", "read", "edit", "edit", "create", "delete"]);
            (Kind::Record, action, ResourceIn { id: format!("r-{i}"), attr: record_attrs(&mut rng, coll) })
        } else if roll < 85 {
            let f = FIELDS[(rng.next() % 12) as usize].0;
            let mut a = Map::new();
            a.insert("collectionId".into(), json!(coll));
            a.insert("fieldId".into(), json!(f));
            (Kind::Field, *rng.pick(&["read", "write", "unmask"]), ResourceIn { id: f.into(), attr: a })
        } else if roll < 95 {
            let mut a = Map::new();
            a.insert("collectionId".into(), json!(format!("c-{ci:02}")));
            (Kind::Collection, *rng.pick(&["create", "read", "edit", "delete"]), ResourceIn { id: format!("c-{ci:02}"), attr: a })
        } else {
            let perm = *rng.pick(&PERMS);
            let mut a = Map::new();
            a.insert("featureName".into(), json!(perm));
            (Kind::SystemFeature, perm, ResourceIn { id: perm.into(), attr: a })
        };
        out.push(Req { kind, action, principal: principal(p, u), resource });
    }
    out
}

fn pct(sorted: &[f64], q: f64) -> f64 {
    if sorted.is_empty() {
        return 0.0;
    }
    let idx = ((sorted.len() as f64 - 1.0) * q).round() as usize;
    sorted[idx.min(sorted.len() - 1)]
}

fn stats(name: &str, mut v: Vec<f64>, total: Duration) -> Value {
    v.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let n = v.len();
    let r = json!({
        "name": name, "n": n,
        "perSec": n as f64 / total.as_secs_f64(),
        "p50us": pct(&v, 0.5), "p99us": pct(&v, 0.99), "p999us": pct(&v, 0.999), "maxUs": v.last().copied().unwrap_or(0.0),
    });
    println!(
        "{name:<48} {:>9.0}/s  p50 {:>7.1} µs  p99 {:>7.1} µs  p99.9 {:>7.1} µs  max {:>8.1} µs",
        r["perSec"].as_f64().unwrap_or(0.0),
        r["p50us"].as_f64().unwrap_or(0.0),
        r["p99us"].as_f64().unwrap_or(0.0),
        r["p999us"].as_f64().unwrap_or(0.0),
        r["maxUs"].as_f64().unwrap_or(0.0)
    );
    r
}

/// Per-profile policy slices: the policies whose principal scope is that profile, or any.
fn slices(c: &Compiled) -> BTreeMap<String, PolicySet> {
    let mut out: BTreeMap<String, PolicySet> = BTreeMap::new();
    let profiles: Vec<String> = (0..17).map(|p| format!("p-{p:02}")).chain(["".to_string()]).collect();
    for prof in &profiles {
        let mut ps = PolicySet::new();
        for p in c.policies.policies() {
            let keep = match p.principal_constraint() {
                PrincipalConstraint::Any => true,
                PrincipalConstraint::In(e) => e.id().unescaped() == prof,
                _ => true,
            };
            if keep {
                let _ = ps.add(p.clone());
            }
        }
        out.insert(prof.clone(), ps);
    }
    out
}

pub fn run(cerbos_url: Option<&str>) {
    let root = root();
    let fixture = fixture();
    let t0 = Instant::now();
    let compiled = compile::compile(&fixture, &Options::default()).expect("compile");
    let compile_ms = t0.elapsed().as_secs_f64() * 1000.0;
    assert!(compiled.validation_errors.is_empty(), "{:?}", compiled.validation_errors);
    let n_policies = compiled.policies.policies().count();
    let field_perms: usize = fixture.profiles.iter().map(|p| p.field_permissions.values().map(|m| m.len()).sum::<usize>()).sum();
    println!(
        "tenant: {} collections, {} profiles, {} system permissions, {} field permissions, {} custom rules -> {} Cedar policies; compile+validate {:.1} ms",
        fixture.collections.len(),
        fixture.profiles.len(),
        PERMS.len(),
        field_perms,
        fixture.custom_rules.len(),
        n_policies,
        compile_ms
    );
    let fallback: Vec<&str> = compiled.rules.iter().filter(|r| r.outcome == "cel-fallback").map(|r| r.id.as_str()).collect();
    println!("custom rules through the cel crate: {fallback:?}");

    let clock = Clock::now();
    let authorizer = Authorizer::new();
    let reqs = workload(20_000);
    let mut results = Vec::new();

    // warm up
    for r in reqs.iter().take(2000) {
        let _ = compiled.decide(&authorizer, &Check { kind: r.kind, action: r.action, principal: &r.principal, resource: &r.resource, shares: None }, &clock);
    }

    // A: full host path (entity build + schema validation + cel fallback + authorize)
    for (name, validate) in [("full path, whole set, schema-validated entities", true), ("full path, whole set, unvalidated entities", false)] {
        let mut lat = Vec::with_capacity(reqs.len() * 3);
        let started = Instant::now();
        for _ in 0..3 {
            for r in &reqs {
                let s = Instant::now();
                let c = Check { kind: r.kind, action: r.action, principal: &r.principal, resource: &r.resource, shares: None };
                let d = match compiled.prepare_with(&c, &clock, validate) {
                    Ok(p) => authorizer.is_authorized(&p.request, &compiled.policies, &p.entities).decision(),
                    Err(_) => cedar_policy::Decision::Deny,
                };
                std::hint::black_box(d);
                lat.push(s.elapsed().as_secs_f64() * 1e6);
            }
        }
        results.push(stats(name, lat, started.elapsed()));
    }

    // B: authorize only, prebuilt requests
    let prepared: Vec<_> = reqs
        .iter()
        .filter_map(|r| compiled.prepare(&Check { kind: r.kind, action: r.action, principal: &r.principal, resource: &r.resource, shares: None }, &clock).ok())
        .collect();
    let mut lat = Vec::new();
    let started = Instant::now();
    for _ in 0..3 {
        for p in &prepared {
            let s = Instant::now();
            std::hint::black_box(authorizer.is_authorized(&p.request, &compiled.policies, &p.entities).decision());
            lat.push(s.elapsed().as_secs_f64() * 1e6);
        }
    }
    results.push(stats("is_authorized only (whole tenant set)", lat, started.elapsed()));

    // B2: what one policy costs: empty set, then the first k policies of the tenant set
    for k in [0usize, 1, 10, 100, 699] {
        let mut ps = PolicySet::new();
        for p in compiled.policies.policies().take(k) {
            let _ = ps.add(p.clone());
        }
        let mut lat = Vec::new();
        let started = Instant::now();
        for p in prepared.iter().take(5000) {
            let s = Instant::now();
            std::hint::black_box(authorizer.is_authorized(&p.request, &ps, &p.entities).decision());
            lat.push(s.elapsed().as_secs_f64() * 1e6);
        }
        results.push(stats(&format!("is_authorized, first {k} policies"), lat, started.elapsed()));
    }

    // C0: authorize only against the request slice (caller profile x action x resource type)
    let mut lat = Vec::new();
    let mut sizes = Vec::new();
    let mut slice_bad = 0;
    for p in &prepared {
        let set = compiled.slice(&p.slice_key.0, &p.slice_key.1, &p.slice_key.2);
        sizes.push(set.policies().count());
        if authorizer.is_authorized(&p.request, &set, &p.entities).decision() != authorizer.is_authorized(&p.request, &compiled.policies, &p.entities).decision() {
            slice_bad += 1;
        }
    }
    let started = Instant::now();
    for _ in 0..3 {
        for p in &prepared {
            let s = Instant::now();
            let set = compiled.slice(&p.slice_key.0, &p.slice_key.1, &p.slice_key.2);
            std::hint::black_box(authorizer.is_authorized(&p.request, &set, &p.entities).decision());
            lat.push(s.elapsed().as_secs_f64() * 1e6);
        }
    }
    let mut r = stats("is_authorized only (request slice, cached)", lat, started.elapsed());
    sizes.sort_unstable();
    r["sliceMismatches"] = json!(slice_bad);
    r["slicePolicies"] = json!({"p50": sizes[sizes.len() / 2], "max": sizes.last()});
    println!("request slices: {} cached, policies per slice p50 {} max {}; {} decisions differ from the whole set", compiled.slices.len(), sizes[sizes.len() / 2], sizes.last().unwrap_or(&0), slice_bad);
    results.push(r);

    // A1: the host's request build alone, per resource kind (no authorization)
    for kind in [Kind::Record, Kind::Field, Kind::Collection, Kind::SystemFeature] {
        let mut lat = Vec::new();
        let started = Instant::now();
        for r in reqs.iter().filter(|r| r.kind == kind) {
            let s = Instant::now();
            let c = Check { kind: r.kind, action: r.action, principal: &r.principal, resource: &r.resource, shares: None };
            std::hint::black_box(compiled.prepare_with(&c, &clock, false).is_ok());
            lat.push(s.elapsed().as_secs_f64() * 1e6);
        }
        results.push(stats(&format!("request build only: {kind:?}"), lat, started.elapsed()));
    }
    {
        // records of profiles without cel-fallback rules on the collection
        let mut lat = Vec::new();
        let started = Instant::now();
        for r in reqs.iter().filter(|r| r.kind == Kind::Record) {
            let prof = r.principal.attr["profileId"].as_str().unwrap_or("");
            if prof == "p-11" || prof == "p-12" {
                continue;
            }
            let s = Instant::now();
            let c = Check { kind: r.kind, action: r.action, principal: &r.principal, resource: &r.resource, shares: None };
            std::hint::black_box(compiled.prepare_with(&c, &clock, false).is_ok());
            lat.push(s.elapsed().as_secs_f64() * 1e6);
        }
        results.push(stats("request build only: Record, no cel-fallback rule", lat, started.elapsed()));
    }

    {
        // where the record build time goes
        let recs: Vec<&Req> = reqs.iter().filter(|r| r.kind == Kind::Record).take(5000).collect();
        let mut t_rec = Vec::new();
        let mut t_pr = Vec::new();
        let mut t_ents = Vec::new();
        let mut t_ctx = Vec::new();
        let mut t_strings = Vec::new();
        for r in &recs {
            let s = Instant::now();
            let (_, pe) = compiled.principal_entity(&r.principal).expect("principal");
            t_pr.push(s.elapsed().as_secs_f64() * 1e6);
            let s = Instant::now();
            let (_, re, _) = compiled.record_entity(&r.resource, None).expect("record");
            t_rec.push(s.elapsed().as_secs_f64() * 1e6);
            let s = Instant::now();
            std::hint::black_box(cedar_policy::Entities::from_entities([pe, re], None).is_ok());
            t_ents.push(s.elapsed().as_secs_f64() * 1e6);
            let s = Instant::now();
            std::hint::black_box(cedar_policy::Context::from_pairs([
                ("now".to_string(), cedar_policy::RestrictedExpression::new_datetime(clock.cedar_now.clone())),
                ("celTrue".to_string(), cedar_policy::RestrictedExpression::new_set([])),
            ]).is_ok());
            t_ctx.push(s.elapsed().as_secs_f64() * 1e6);
            // the same record with only its string attributes
            let mut only = r.resource.clone();
            only.attr.retain(|_, v| v.is_string());
            only.attr.remove("dueAt");
            let s = Instant::now();
            std::hint::black_box(compiled.record_entity(&only, None).is_ok());
            t_strings.push(s.elapsed().as_secs_f64() * 1e6);
        }
        let z = Duration::from_secs(1);
        results.push(stats("  principal entity", t_pr, z));
        results.push(stats("  record entity (15 attrs incl. 2 decimal, 1 datetime)", t_rec, z));
        results.push(stats("  record entity (string attrs only)", t_strings, z));
        results.push(stats("  Entities::from_entities (2 entities)", t_ents, z));
        results.push(stats("  Context (now datetime + celTrue)", t_ctx, z));
    }

    // A2: the full host path with the request slice (what `decide` does)
    let mut lat = Vec::new();
    let started = Instant::now();
    for _ in 0..3 {
        for r in &reqs {
            let s = Instant::now();
            let c = Check { kind: r.kind, action: r.action, principal: &r.principal, resource: &r.resource, shares: None };
            std::hint::black_box(compiled.decide(&authorizer, &c, &clock).effect);
            lat.push(s.elapsed().as_secs_f64() * 1e6);
        }
    }
    results.push(stats("full path + request slice (decide)", lat, started.elapsed()));

    // C: authorize only against the caller's profile slice
    let sl = slices(&compiled);
    let mut lat = Vec::new();
    let started = Instant::now();
    let mut slice_mismatch = 0;
    for _ in 0..3 {
        for (p, r) in prepared.iter().zip(reqs.iter().filter(|r| {
            compiled.prepare(&Check { kind: r.kind, action: r.action, principal: &r.principal, resource: &r.resource, shares: None }, &clock).is_ok()
        })) {
            let prof = r.principal.attr["profileId"].as_str().unwrap_or("");
            let set = sl.get(prof).unwrap_or(&compiled.policies);
            let s = Instant::now();
            let d = authorizer.is_authorized(&p.request, set, &p.entities).decision();
            lat.push(s.elapsed().as_secs_f64() * 1e6);
            if d != authorizer.is_authorized(&p.request, &compiled.policies, &p.entities).decision() {
                slice_mismatch += 1;
            }
        }
    }
    let mut r = stats("is_authorized only (caller's profile slice)", lat, started.elapsed());
    r["sliceMismatches"] = json!(slice_mismatch);
    results.push(r);
    let slice_sizes: Vec<usize> = sl.values().map(|p| p.policies().count()).collect();
    println!("profile slices: {} .. {} policies each; {} decisions differ from the whole set", slice_sizes.iter().min().unwrap_or(&0), slice_sizes.iter().max().unwrap_or(&0), slice_mismatch);

    // D: TPE -> SQL predicate per (profile, collection)
    let mut lat = Vec::new();
    let started = Instant::now();
    let mut pushdown_refused = 0;
    for _ in 0..5 {
        for p in 0..17 {
            for coll in COLLECTIONS {
                let table = SqlTable { table: coll.into(), collection: coll.into(), columns: BTreeMap::new(), share_table: "record_share".into() };
                let s = Instant::now();
                match compiled.list_predicate(&principal(p, 1), "read", &table, &clock) {
                    Ok(lp) => {
                        std::hint::black_box(kn_authz_cedar::residual_sql::select_ids(&table, &lp.predicate));
                    }
                    Err(_) => pushdown_refused += 1,
                }
                lat.push(s.elapsed().as_secs_f64() * 1e6);
            }
        }
    }
    let mut r = stats("TPE + SQL predicate build (list query)", lat, started.elapsed());
    r["pushdownRefused"] = json!(pushdown_refused / 5);
    results.push(r);

    // E: the real PDP over HTTP, single-resource record checks as the worker sends them
    if let Some(url) = cerbos_url {
        let pushes = cerbos::push_all(url, &root.join("out/policies"), &[TENANT.to_string()]);
        assert!(pushes.iter().all(|p| p.ok), "push failed");
        let mut rows: Vec<Row> = reqs
            .iter()
            .filter(|r| r.kind == Kind::Record)
            .take(3000)
            .enumerate()
            .map(|(n, r)| {
                let mut pa = r.principal.attr.clone();
                pa.remove("geoCountry");
                Row {
                    n,
                    scope: TENANT.into(),
                    kind: r.kind,
                    action: r.action.into(),
                    principal: PrincipalIn { id: r.principal.id.clone(), attr: pa },
                    resource: r.resource.clone(),
                    tags: vec![],
                    cerbos: None,
                    it_expected: None,
                    cerbos_error: None,
                }
            })
            .collect();
        // warm up, then one HTTP call per check
        let _ = cerbos::check_one_by_one(url, &mut rows[..300]);
        let (lat, total) = cerbos::check_one_by_one(url, &mut rows);
        results.push(stats("Cerbos 0.40 PDP, HTTP, one check per call", lat, total));
        let mut agree = 0;
        for row in &rows {
            let c = Check { kind: row.kind, action: &row.action, principal: &row.principal, resource: &row.resource, shares: None };
            if Some(compiled.decide(&authorizer, &c, &clock).effect) == row.cerbos {
                agree += 1;
            }
        }
        println!("Cedar agrees with the PDP on {agree}/{} of those record checks", rows.len());
        results.push(json!({"name": "pdp-agreement", "agree": agree, "of": rows.len()}));
    }
    write_json(
        &root.join("out/bench.json"),
        &json!({"policies": n_policies, "compileValidateMs": compile_ms, "fallbackRules": fallback, "results": results}),
    );
}
