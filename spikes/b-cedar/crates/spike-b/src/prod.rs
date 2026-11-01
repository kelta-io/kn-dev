//! The prod-clone half (RESULT.md "Production half"). Fixtures come from
//! `scripts/prod-extract.py`, which loads every tenant from a production clone exactly as
//! `CerbosPolicySyncService.syncTenant` does. Everything this module writes goes under
//! `KN_SPIKE_OUT` (`prod/out`, gitignored): rows carry real tenant and profile ids.
//!
//! - `matrix` — the decision table over real fixtures, in the request shapes production sends
//!   (`CerbosAuthorizationService` in the worker and the gateway).
//! - `table_diff` — two PDPs' answers on the same table, row by row.
//! - `sizes` — profiles, collections, Cedar policies, slices and compile time per tenant; Cedar
//!   latency on the largest tenant's own rows.
//! - `coercions` — real record rows, mapped the way the worker maps them, against the typed
//!   Cedar record entities.
//! - `owner_share` — owner scope + record shares on real users, records and shares.

use std::collections::{BTreeMap, BTreeSet};
use std::time::Instant;

use cedar_policy::Authorizer;
use kn_authz_cedar::compile::{self, Options};
use kn_authz_cedar::model::{Fixture, OwnerScope};
use kn_authz_cedar::request::{Check, Clock, Shares};
use kn_authz_cedar::residual_sql::{SqlTable, select_ids};
use kn_authz_cedar::table::{Effect, Kind, PrincipalIn, ResourceIn, Row};
use serde::Deserialize;
use serde_json::{Map, Value, json};

use crate::{cerbos, load_fixtures, out_dir, read_table, write_json};

/// Placeholder caller identity: no prod rule reads `P.id` or `P.attr.userId` (there are none),
/// and real emails never enter the table.
const EMAIL: &str = "user@example.test";
const USER_ID: &str = "aaaaaaaa-0000-0000-0000-000000000001";
const UNKNOWN_PROFILE: &str = "00000000-0000-0000-0000-00000000dead";
const MISSING_COLLECTION_ID: &str = "00000000-0000-0000-0000-00000000c0de";
const MISSING_COLLECTION: &str = "no-such-collection";
/// Record actions the worker sends, plus one it never sends (probes `*` / vocabulary).
const ACTIONS: [&str; 5] = ["create", "read", "edit", "delete", "approve"];
/// Field actions the worker sends, plus one outside the vocabulary.
const FIELD_ACTIONS: [&str; 4] = ["read", "write", "unmask", "edit"];

fn principal(profile: &str, tenant: &str) -> PrincipalIn {
    let mut a = Map::new();
    a.insert("profileId".into(), json!(profile));
    a.insert("tenantId".into(), json!(tenant));
    a.insert("userId".into(), json!(USER_ID));
    a.insert("geoCountry".into(), json!(""));
    PrincipalIn { id: EMAIL.into(), attr: a }
}

fn obj(v: Value) -> Map<String, Value> {
    match v {
        Value::Object(m) => m,
        _ => Map::new(),
    }
}

/// System collections to keep when `KN_SPIKE_SYS_SAMPLE=<n>`: every system collection a profile
/// of the tenant has an object permission on, plus the `n` with the smallest FNV-1a hash of the
/// id (deterministic). Unset = all of them.
fn system_sample(f: &Fixture, system_ids: &BTreeSet<String>) -> Option<BTreeSet<String>> {
    let n: usize = std::env::var("KN_SPIKE_SYS_SAMPLE").ok()?.parse().ok()?;
    let fnv = |s: &str| s.bytes().fold(0xcbf29ce484222325u64, |h, b| (h ^ b as u64).wrapping_mul(0x100000001b3));
    let mut keep: BTreeSet<String> = f
        .profiles
        .iter()
        .flat_map(|p| p.object_permissions.keys())
        .filter(|id| system_ids.contains(*id))
        .cloned()
        .collect();
    let mut by_hash: Vec<&String> = system_ids.iter().collect();
    by_hash.sort_by_key(|id| fnv(id));
    keep.extend(by_hash.into_iter().take(n).cloned());
    Some(keep)
}

/// The decision table over real tenants. Per tenant:
/// - principals: every profile; plus an unknown profile, an empty profile, the first profile
///   under another tenant id, and a profile of another tenant under this tenant id;
/// - `system_feature`: every permission name granted anywhere, plus one that does not exist;
/// - `collection` (gateway shape, keyed on the collection UUID): every active collection the
///   tenant sees (its own and the system collections, as RLS returns them), plus a missing id;
/// - `record` (worker shape, keyed on the collection name; `__collection_wide__` and no record
///   attributes, which is what the worker sends when the collection has no custom rules — every
///   prod collection): every active collection, plus a missing name;
/// - `field`: every field with a field permission, the first two fields of each tenant
///   collection, and the first field of two system collections, plus an unknown one.
///
/// Fixture files name the system collections in `systemCollectionIds` (written by the extractor).
pub fn matrix(fixtures: &[Fixture]) -> Vec<Row> {
    let mut rows = Vec::new();
    let system_ids: BTreeSet<String> = std::fs::read_to_string(out_dir().join("system-collections.json"))
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default();
    let mut features: BTreeSet<String> = fixtures
        .iter()
        .flat_map(|f| f.profiles.iter().flat_map(|p| p.system_permissions.iter().filter(|(_, g)| **g).map(|(k, _)| k.clone())))
        .collect();
    features.insert("NO_SUCH_PERMISSION".into());
    let push = |rows: &mut Vec<Row>, scope: &str, kind: Kind, action: &str, p: &PrincipalIn, rid: &str, rattr: Map<String, Value>| {
        rows.push(Row {
            n: rows.len(),
            scope: scope.into(),
            kind,
            action: action.into(),
            principal: p.clone(),
            resource: ResourceIn { id: rid.into(), attr: rattr },
            tags: vec![],
            cerbos: None,
            it_expected: None,
            cerbos_error: None,
        });
    };
    for (i, f) in fixtures.iter().enumerate() {
        let t = f.tenant_id.as_str();
        let mut ps: Vec<PrincipalIn> = f.profiles.iter().map(|p| principal(&p.id, t)).collect();
        ps.push(principal(UNKNOWN_PROFILE, t));
        ps.push(principal("", t));
        if let Some(first) = f.profiles.first() {
            ps.push(principal(&first.id, "other-tenant"));
        }
        if let Some(foreign) = fixtures.iter().enumerate().find(|(j, g)| *j != i && !g.profiles.is_empty()).and_then(|(_, g)| g.profiles.first()) {
            ps.push(principal(&foreign.id, t));
        }
        let sample = system_sample(f, &system_ids);
        let colls: Vec<&kn_authz_cedar::model::Collection> = f
            .active_collections()
            .filter(|c| !system_ids.contains(&c.id) || sample.as_ref().is_none_or(|s| s.contains(&c.id)))
            .collect();
        let mut fields: BTreeSet<(String, String)> = BTreeSet::new();
        for p in &f.profiles {
            for (c, byf) in &p.field_permissions {
                for fname in byf.keys() {
                    fields.insert((c.clone(), fname.clone()));
                }
            }
        }
        let mut sys_with_fields = 0;
        for c in f.active_collections() {
            let mut names: Vec<&str> = c.fields.iter().map(|x| x.name.as_str()).collect();
            names.sort_unstable();
            if system_ids.contains(&c.id) {
                if sys_with_fields < 2 && !names.is_empty() {
                    fields.insert((c.name.clone(), names[0].to_string()));
                    sys_with_fields += 1;
                }
            } else {
                for n in names.iter().take(2) {
                    fields.insert((c.name.clone(), n.to_string()));
                }
            }
        }
        fields.insert(("unknown".into(), "x".into()));
        for p in &ps {
            for feat in &features {
                push(&mut rows, t, Kind::SystemFeature, feat, p, feat, obj(json!({"featureName": feat})));
            }
            for c in colls.iter().map(|c| c.id.as_str()).chain([MISSING_COLLECTION_ID]) {
                for a in ACTIONS {
                    push(&mut rows, t, Kind::Collection, a, p, c, obj(json!({"collectionId": c})));
                }
            }
            for c in colls.iter().map(|c| c.name.as_str()).chain([MISSING_COLLECTION]) {
                for a in ACTIONS {
                    push(&mut rows, t, Kind::Record, a, p, "__collection_wide__", obj(json!({"collectionId": c, "tenantId": t})));
                }
            }
            for (c, fname) in &fields {
                for a in FIELD_ACTIONS {
                    push(&mut rows, t, Kind::Field, a, p, fname, obj(json!({"collectionId": c, "fieldId": fname})));
                }
            }
        }
    }
    rows
}

fn read_rows(path: &str) -> Vec<Row> {
    let p = std::path::PathBuf::from(path);
    let p = if p.is_absolute() { p } else { out_dir().join(p) };
    let text = std::fs::read_to_string(&p).unwrap_or_else(|e| panic!("{}: {e}", p.display()));
    text.lines().map(|l| serde_json::from_str(l).expect("row")).collect()
}

/// Row-by-row comparison of two PDPs' answers on the same table (same fixtures, same order).
pub fn table_diff(a: &str, b: &str) {
    let ra = read_rows(a);
    let rb = read_rows(b);
    assert_eq!(ra.len(), rb.len(), "tables differ in length");
    let mut diff: BTreeMap<String, usize> = BTreeMap::new();
    let mut examples = Vec::new();
    let mut errors = (0usize, 0usize);
    for (x, y) in ra.iter().zip(&rb) {
        assert_eq!((x.n, &x.scope, &x.action), (y.n, &y.scope, &y.action), "tables are not aligned");
        errors.0 += usize::from(x.cerbos_error.is_some());
        errors.1 += usize::from(y.cerbos_error.is_some());
        if x.cerbos != y.cerbos {
            *diff.entry(format!("{} {:?} {:?}->{:?}", x.scope, x.kind, x.cerbos, y.cerbos)).or_default() += 1;
            if examples.len() < 50 {
                examples.push(json!({"a": x, "b": y}));
            }
        }
    }
    let total: usize = diff.values().sum();
    println!("{} rows; {} differ; PDP errors {} / {}", ra.len(), total, errors.0, errors.1);
    for (k, n) in &diff {
        println!("  {n:>7} {k}");
    }
    let name = format!(
        "table-diff-{}-vs-{}.json",
        std::path::Path::new(a).file_stem().and_then(|s| s.to_str()).unwrap_or("a"),
        std::path::Path::new(b).file_stem().and_then(|s| s.to_str()).unwrap_or("b")
    );
    write_json(&out_dir().join(name), &json!({"rows": ra.len(), "differ": total, "errors": [errors.0, errors.1], "byKey": diff, "examples": examples}));
}

/// Drops what protobuf JSON omits (null, "", false, 0, [], {}) and Cerbos' `metadata`, and sorts
/// arrays, so a policy as pushed and as the Admin API returns it compare as trees.
fn normalize(v: &Value) -> Option<Value> {
    match v {
        Value::Null => None,
        Value::Bool(false) => None,
        Value::String(s) if s.is_empty() => None,
        Value::Number(n) if n.as_f64() == Some(0.0) => None,
        Value::Array(a) => {
            // order-insensitive: rule order, action lists and the constants' profile/collection
            // lists are sets to Cerbos, and syncTenant loads profiles without ORDER BY
            let mut items: Vec<Value> = a.iter().map(|x| normalize(x).unwrap_or(Value::Null)).collect();
            items.sort_by_key(|x| x.to_string());
            if items.is_empty() { None } else { Some(Value::Array(items)) }
        }
        Value::Object(m) => {
            let mut out = Map::new();
            for (k, x) in m {
                if k == "metadata" {
                    continue;
                }
                if let Some(y) = normalize(x) {
                    out.insert(k.clone(), y);
                }
            }
            if out.is_empty() { None } else { Some(Value::Object(out)) }
        }
        other => Some(other.clone()),
    }
}

/// Exports the fixture tenants' policies from a PDP's store (the production store, read from
/// the clone) and compares each with the oracle's (`KN_SPIKE_OUT/policies`) as normalized trees.
pub fn store_export(url: &str) {
    let fixtures = load_fixtures();
    let agent: ureq::Agent = ureq::Agent::config_builder().http_status_as_error(false).build().into();
    let out = out_dir().join("store-policies");
    let mut tally: BTreeMap<String, usize> = BTreeMap::new();
    let mut differing = Vec::new();
    let listed: Value = agent
        .get(format!("{url}/admin/policies"))
        .header("Authorization", "Basic Y2VyYm9zOmNlcmJvc0FkbWlu")
        .call()
        .expect("admin api")
        .body_mut()
        .read_json()
        .unwrap_or(Value::Null);
    let ids: Vec<String> = listed["policyIds"].as_array().map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_string)).collect()).unwrap_or_default();
    println!("the store lists {} policies", ids.len());
    write_json(&out_dir().join("store-policy-ids.json"), &ids);
    for f in &fixtures {
        let t = &f.tenant_id;
        std::fs::create_dir_all(out.join(t)).expect("mkdir");
        // the generator names the derived roles `kelta_roles_<tenant id with '-' as '_'>`
        let dr = format!("derived_roles.kelta_roles_{}", t.replace('-', "_"));
        for (name, id) in [
            ("derived_roles", dr),
            ("system_feature", format!("resource.system_feature.vdefault/{t}")),
            ("collection", format!("resource.collection.vdefault/{t}")),
            ("field", format!("resource.field.vdefault/{t}")),
            ("record", format!("resource.record.vdefault/{t}")),
        ] {
            let mut resp = agent
                .get(format!("{url}/admin/policy"))
                .query("id", &id)
                .header("Authorization", "Basic Y2VyYm9zOmNlcmJvc0FkbWlu")
                .call()
                .expect("admin api");
            let body: Value = resp.body_mut().read_json().unwrap_or(Value::Null);
            let stored = body["policies"].get(0).cloned();
            let Some(stored) = stored else {
                *tally.entry(format!("{name}: missing from the store")).or_default() += 1;
                continue;
            };
            write_json(&out.join(t).join(format!("{name}.json")), &stored);
            let generated: Value = serde_json::from_str(&std::fs::read_to_string(out_dir().join("policies").join(t).join(format!("{name}.json"))).expect("oracle policy"))
                .expect("json");
            if normalize(&stored) == normalize(&generated) {
                *tally.entry(format!("{name}: identical")).or_default() += 1;
            } else {
                *tally.entry(format!("{name}: differs")).or_default() += 1;
                differing.push(format!("{t}/{name}"));
            }
        }
    }
    println!("stored vs generated policies:");
    for (k, n) in &tally {
        println!("  {n:>4} {k}");
    }
    write_json(&out_dir().join("store-diff.json"), &json!({"tally": tally, "differing": differing}));
}

fn pct(sorted: &[f64], q: f64) -> f64 {
    if sorted.is_empty() {
        return 0.0;
    }
    sorted[(((sorted.len() as f64) - 1.0) * q).round() as usize]
}

/// Per tenant: sizes, Cedar policy count, compile + strict-validate time, slices the table
/// touches. Then Cedar latency on the largest tenant's own table rows (single thread).
pub fn sizes() {
    let fixtures = load_fixtures();
    let rows = read_table();
    let clock = Clock::now();
    let authorizer = Authorizer::new();
    let mut by_scope: BTreeMap<&str, Vec<&Row>> = BTreeMap::new();
    for r in &rows {
        by_scope.entry(r.scope.as_str()).or_default().push(r);
    }
    let mut tenants = Vec::new();
    let mut largest: Option<(usize, String)> = None;
    for f in &fixtures {
        let t0 = Instant::now();
        let c = compile::compile(f, &Options::default()).expect("compile");
        let ms = t0.elapsed().as_secs_f64() * 1000.0;
        let n_pol = c.policies.policies().count();
        let mine = by_scope.get(f.tenant_id.as_str()).cloned().unwrap_or_default();
        for r in &mine {
            let _ = c.decide(&authorizer, &Check { kind: r.kind, action: &r.action, principal: &r.principal, resource: &r.resource, shares: None }, &clock);
        }
        let field_perms: usize = f.profiles.iter().map(|p| p.field_permissions.values().map(|m| m.len()).sum::<usize>()).sum();
        let obj_perms: usize = f.profiles.iter().map(|p| p.object_permissions.len()).sum();
        let fields: usize = f.active_collections().map(|c| c.fields.len()).sum();
        if largest.as_ref().is_none_or(|(n, _)| n_pol > *n) {
            largest = Some((n_pol, f.tenant_id.clone()));
        }
        tenants.push(json!({
            "tenant": f.tenant_id,
            "profiles": f.profiles.len(),
            "activeCollections": f.active_collections().count(),
            "fields": fields,
            "objectPermissions": obj_perms,
            "fieldPermissions": field_perms,
            "customRules": f.custom_rules.len(),
            "cedarPolicies": n_pol,
            "validationErrors": c.validation_errors.len(),
            "compileValidateMs": ms,
            "tableRows": mine.len(),
            "slicesTouched": c.slices.len(),
        }));
    }
    let mut bench = json!(null);
    if let Some((n_pol, t)) = largest {
        let f = fixtures.iter().find(|f| f.tenant_id == t).expect("largest");
        let mut compile_ms = Vec::new();
        let mut c = None;
        for _ in 0..5 {
            let t0 = Instant::now();
            c = Some(compile::compile(f, &Options::default()).expect("compile"));
            compile_ms.push(t0.elapsed().as_secs_f64() * 1000.0);
        }
        let c = c.expect("compiled");
        compile_ms.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
        let mine = &by_scope[t.as_str()];
        // every k-th row of the tenant's table, at most 20,000 checks
        let stride = mine.len().div_ceil(20_000).max(1);
        let checks: Vec<Check> = mine.iter().step_by(stride).map(|r| Check { kind: r.kind, action: &r.action, principal: &r.principal, resource: &r.resource, shares: None }).collect();
        let run = |sliced: bool| {
            for ch in checks.iter().take(5000) {
                let _ = c.decide_with(&authorizer, ch, &clock, sliced);
            }
            let mut lat = Vec::with_capacity(checks.len() * 3);
            let started = Instant::now();
            for _ in 0..3 {
                for ch in &checks {
                    let s = Instant::now();
                    std::hint::black_box(c.decide_with(&authorizer, ch, &clock, sliced).effect);
                    lat.push(s.elapsed().as_secs_f64() * 1e6);
                }
            }
            let total = started.elapsed().as_secs_f64();
            lat.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
            json!({"n": lat.len(), "perSec": lat.len() as f64 / total, "p50us": pct(&lat, 0.5), "p99us": pct(&lat, 0.99), "p999us": pct(&lat, 0.999), "maxUs": lat.last()})
        };
        let sliced = run(true);
        let whole = run(false);
        let mut sizes: Vec<usize> = Vec::new();
        for ch in &checks {
            if let Ok(p) = c.prepare(ch, &clock) {
                sizes.push(c.slice(&p.slice_key.0, &p.slice_key.1, &p.slice_key.2).policies().count());
            }
        }
        sizes.sort_unstable();
        println!(
            "largest tenant: {n_pol} Cedar policies, compile+validate p50 {:.1} ms; decide (slice) p50 {:.1} µs p99 {:.1} µs; whole set p50 {:.1} µs p99 {:.1} µs; {} slices, {}..{} policies (p50 {})",
            compile_ms[2],
            sliced["p50us"].as_f64().unwrap_or(0.0),
            sliced["p99us"].as_f64().unwrap_or(0.0),
            whole["p50us"].as_f64().unwrap_or(0.0),
            whole["p99us"].as_f64().unwrap_or(0.0),
            c.slices.len(),
            sizes.first().unwrap_or(&0),
            sizes.last().unwrap_or(&0),
            sizes.get(sizes.len() / 2).unwrap_or(&0)
        );
        bench = json!({
            "tenant": t, "policies": n_pol, "compileValidateMs": compile_ms, "rows": checks.len(),
            "decideSliced": sliced, "decideWholeSet": whole,
            "slices": c.slices.len(), "slicePolicies": {"min": sizes.first(), "p50": sizes.get(sizes.len() / 2), "max": sizes.last()},
        });
    }
    for t in &tenants {
        println!("{t}");
    }
    write_json(&out_dir().join("sizes.json"), &json!({"tenants": tenants, "largestTenantBench": bench}));
}

#[derive(Deserialize)]
struct RecordSamples {
    #[serde(rename = "tenantId")]
    tenant_id: String,
    samples: Vec<RecordSample>,
}

#[derive(Deserialize)]
struct RecordSample {
    collection: String,
    attrs: Map<String, Value>,
}

/// Real record rows (mapped as the worker maps a `QueryEngine` row into Cerbos attributes)
/// against the typed Cedar record entity: which values the field type cannot hold.
pub fn coercions(dir: &str) {
    let fixtures = load_fixtures();
    let mut out = Vec::new();
    let mut by_kind: BTreeMap<String, usize> = BTreeMap::new();
    let mut by_field: BTreeMap<String, usize> = BTreeMap::new();
    let mut records = 0usize;
    let mut values = 0usize;
    let mut paths: Vec<_> = std::fs::read_dir(dir).expect("samples dir").map(|e| e.expect("entry").path()).collect();
    paths.sort();
    for p in paths {
        let s: RecordSamples = serde_json::from_str(&std::fs::read_to_string(&p).expect("read")).expect("samples");
        let Some(f) = fixtures.iter().find(|f| f.tenant_id == s.tenant_id) else { continue };
        let c = compile::compile(f, &Options::default()).expect("compile");
        let mut tenant_notes = 0usize;
        for r in &s.samples {
            let mut attr = r.attrs.clone();
            attr.insert("collectionId".into(), json!(r.collection));
            attr.insert("tenantId".into(), json!(s.tenant_id));
            let res = ResourceIn { id: "sample".into(), attr };
            records += 1;
            values += r.attrs.values().filter(|v| !v.is_null()).count();
            match c.record_entity(&res, None) {
                Ok((_, _, notes)) => {
                    for n in notes {
                        tenant_notes += 1;
                        let field = n.split(':').next().unwrap_or("").to_string();
                        let kind = if n.contains("rounded") {
                            "beyond 4 dp (rounded)"
                        } else if n.contains("decimal range") {
                            "outside decimal range"
                        } else if n.contains("not an integer") {
                            "non-integer in INTEGER field"
                        } else {
                            "value type differs from field type"
                        };
                        let ty = c.host.types.get(&r.collection).and_then(|t| t.fields.get(&field)).map(|t| format!("{t:?}")).unwrap_or_default();
                        *by_kind.entry(format!("{kind} ({ty})")).or_default() += 1;
                        *by_field.entry(format!("{}/{}/{field}", s.tenant_id, r.collection)).or_default() += 1;
                    }
                }
                Err(e) => *by_kind.entry(format!("entity error: {e}")).or_default() += 1,
            }
        }
        out.push(json!({"tenant": s.tenant_id, "records": s.samples.len(), "coercions": tenant_notes}));
    }
    println!("{records} sampled records, {values} non-null values");
    for (k, n) in &by_kind {
        println!("  {n:>7} {k}");
    }
    write_json(&out_dir().join("coercions.json"), &json!({"records": records, "values": values, "byKind": by_kind, "byField": by_field, "tenants": out}));
}

#[derive(Deserialize)]
struct OwnerData {
    #[serde(rename = "tenantId")]
    tenant_id: String,
    users: Vec<OwnerUser>,
    /// collection name -> records
    records: BTreeMap<String, Vec<OwnerRec>>,
    shares: Vec<OwnerShare>,
}

#[derive(Deserialize, Clone)]
struct OwnerUser {
    /// placeholder email
    email: String,
    #[serde(rename = "userId")]
    user_id: String,
    profile: String,
    portal: bool,
    groups: Vec<String>,
}

#[derive(Deserialize)]
struct OwnerRec {
    id: String,
    owner: Option<String>,
}

#[derive(Deserialize)]
struct OwnerShare {
    collection: String,
    record: String,
    who: String,
    id: String,
    level: String,
}

fn widen(shares: &[OwnerShare], c: &str, rec: &str, u: &OwnerUser, action: &str) -> bool {
    shares.iter().any(|s| {
        s.collection == c
            && s.record == rec
            && ((s.who == "USER" && s.id == u.user_id) || (s.who == "GROUP" && u.groups.contains(&s.id)))
            && match action {
                "read" => s.level == "READ" || s.level == "EDIT",
                "edit" => s.level == "EDIT",
                _ => false,
            }
    })
}

fn any_share(shares: &[OwnerShare], c: &str, rec: &str, u: &OwnerUser) -> bool {
    shares.iter().any(|s| s.collection == c && s.record == rec && ((s.who == "USER" && s.id == u.user_id) || (s.who == "GROUP" && u.groups.contains(&s.id))))
}

/// `CallerContext.ownerScoped` (same port as `owner_share.rs`).
fn owner_scoped(f: &Fixture, scope: OwnerScope, u: &OwnerUser, write: bool) -> bool {
    let p = f.profiles.iter().find(|p| p.id == u.profile);
    let grant = |perm: &str| !u.portal && p.is_some_and(|p| p.has_system(perm));
    match scope {
        OwnerScope::None => false,
        OwnerScope::Portal => u.portal,
        OwnerScope::All => u.portal || !(if write { grant("MODIFY_ALL_DATA") } else { grant("VIEW_ALL_DATA") }),
    }
}

/// Owner scope + shares on real data: the reference composition (real PDP on the deployed
/// generator's policies + the ported owner predicate, share widening and write guard) vs Cedar
/// per row, then TPE → SQL on a throwaway PostgreSQL loaded with the same ids. Each file in
/// `dir` is one tenant: its fixture (with owner scope) is `fixture`, and `data` holds users,
/// records and shares. Policies come from `KN_SPIKE_OUT/policies` (pushed again here).
pub fn owner_share(cerbos_url: &str, pg_url: &str, dir: &str) {
    let mut paths: Vec<_> = std::fs::read_dir(dir).expect("owner dir").map(|e| e.expect("entry").path()).collect();
    paths.sort();
    let clock = Clock::now();
    let authorizer = Authorizer::new();
    let mut pg = postgres::Client::connect(pg_url, postgres::NoTls).expect("postgres");
    let mut report = Vec::new();
    for p in paths {
        let v: Value = serde_json::from_str(&std::fs::read_to_string(&p).expect("read")).expect("json");
        let fixture: Fixture = serde_json::from_value(v["fixture"].clone()).expect("fixture");
        let data: OwnerData = serde_json::from_value(v["data"].clone()).expect("data");
        let t = data.tenant_id.clone();
        assert_eq!(fixture.tenant_id, t);
        let compiled = compile::compile(&fixture, &Options::default()).expect("compile");
        assert!(compiled.validation_errors.is_empty(), "{:?}", compiled.validation_errors);
        let pushes = cerbos::push_all(cerbos_url, &out_dir().join("policies"), std::slice::from_ref(&t));
        assert!(pushes.iter().all(|p| p.ok), "policy push failed");

        // rows: every user x every record of the selected collections x read/edit
        let mut rows = Vec::new();
        for u in &data.users {
            let mut pa = Map::new();
            pa.insert("profileId".into(), json!(u.profile));
            pa.insert("tenantId".into(), json!(t));
            pa.insert("userId".into(), json!(u.user_id));
            pa.insert("geoCountry".into(), json!(""));
            for (c, recs) in &data.records {
                for r in recs {
                    for action in ["read", "edit"] {
                        // the worker's shape: no custom rules on the collection, so a
                        // collection-wide check without record attributes
                        rows.push(Row {
                            n: rows.len(),
                            scope: t.clone(),
                            kind: Kind::Record,
                            action: action.into(),
                            principal: PrincipalIn { id: u.email.clone(), attr: pa.clone() },
                            resource: ResourceIn { id: r.id.clone(), attr: obj(json!({"collectionId": c, "tenantId": t})) },
                            tags: vec![],
                            cerbos: None,
                            it_expected: None,
                            cerbos_error: None,
                        });
                    }
                }
            }
        }
        let stats = cerbos::check_all(cerbos_url, &mut rows);
        assert_eq!(stats.errors, 0, "PDP errors");
        let pdp: BTreeMap<(String, String, String, String), bool> = rows
            .iter()
            .map(|r| {
                let uid = r.principal.attr["userId"].as_str().unwrap_or("").to_string();
                let c = r.resource.attr["collectionId"].as_str().unwrap_or("").to_string();
                ((uid, c, r.resource.id.clone(), r.action.clone()), r.cerbos == Some(Effect::Allow))
            })
            .collect();

        let mut decisions = 0usize;
        let mut bad = Vec::new();
        let mut allowed_by_ref = 0usize;
        let mut via_share = 0usize;
        let mut expected_read: BTreeMap<(String, String), BTreeSet<String>> = BTreeMap::new();
        for u in &data.users {
            let mut cp = Map::new();
            cp.insert("profileId".into(), json!(u.profile));
            cp.insert("tenantId".into(), json!(t));
            cp.insert("userId".into(), json!(u.user_id));
            cp.insert("userType".into(), json!(if u.portal { "PORTAL" } else { "INTERNAL" }));
            cp.insert("memberOf".into(), json!(u.groups));
            let cp = PrincipalIn { id: u.email.clone(), attr: cp };
            for (c, recs) in &data.records {
                let coll = fixture.collection_by_name(c).expect("collection");
                let owner_field = coll.owner_field.clone().unwrap_or_else(|| "createdBy".into());
                for r in recs {
                    let mut attr = obj(json!({"collectionId": c, "tenantId": t}));
                    if let Some(o) = &r.owner {
                        attr.insert(owner_field.clone(), json!(o));
                    }
                    let res = ResourceIn { id: r.id.clone(), attr };
                    let mut sh = Shares::default();
                    for s in data.shares.iter().filter(|s| s.collection == *c && s.record == r.id) {
                        let (users, groups) = if s.who == "USER" { (true, false) } else { (false, true) };
                        if s.level == "READ" || s.level == "EDIT" {
                            if users { sh.read_users.push(s.id.clone()) }
                            if groups { sh.read_groups.push(s.id.clone()) }
                        }
                        if s.level == "EDIT" {
                            if users { sh.edit_users.push(s.id.clone()) }
                            if groups { sh.edit_groups.push(s.id.clone()) }
                        }
                    }
                    let owns = !u.user_id.is_empty() && r.owner.as_deref() == Some(u.user_id.as_str());
                    for action in ["read", "edit"] {
                        let cerbos_ok = pdp[&(u.user_id.clone(), c.clone(), r.id.clone(), action.to_string())];
                        let reference = if action == "read" {
                            let pred = if !owner_scoped(&fixture, coll.owner_scope, u, false) || !coll.owner_scope_reads {
                                true
                            } else if u.user_id.is_empty() {
                                false
                            } else {
                                match coll.owner_scope {
                                    OwnerScope::All => owns || any_share(&data.shares, c, &r.id, u),
                                    _ => owns,
                                }
                            };
                            pred && (cerbos_ok || widen(&data.shares, c, &r.id, u, "read"))
                        } else {
                            let advice = cerbos_ok || widen(&data.shares, c, &r.id, u, "edit");
                            let guard = !owner_scoped(&fixture, coll.owner_scope, u, true) || owns;
                            advice && guard
                        };
                        if reference {
                            allowed_by_ref += 1;
                            if !cerbos_ok {
                                via_share += 1;
                            }
                        }
                        let o = compiled.decide(&authorizer, &Check { kind: Kind::Record, action, principal: &cp, resource: &res, shares: Some(&sh) }, &clock);
                        decisions += 1;
                        if (o.effect == Effect::Allow) != reference {
                            bad.push(json!({"user": u.email, "collection": c, "record": r.id, "action": action, "reference": reference, "pdp": cerbos_ok, "reasons": o.reasons}));
                        }
                        if action == "read" && reference {
                            expected_read.entry((u.email.clone(), c.clone())).or_default().insert(r.id.clone());
                        }
                    }
                }
            }
        }

        // TPE -> SQL on a throwaway PostgreSQL holding only ids, owners and shares
        let mut ddl = String::from("DROP SCHEMA IF EXISTS spike CASCADE; CREATE SCHEMA spike; SET search_path = spike;\n");
        ddl.push_str("CREATE TABLE record_share (collection text, record_id text, shared_with_type text, shared_with_id text, access_level text);\n");
        let mut tables = BTreeMap::new();
        for (k, (c, recs)) in data.records.iter().enumerate() {
            let coll = fixture.collection_by_name(c).expect("collection");
            let owner_field = coll.owner_field.clone().unwrap_or_else(|| "createdBy".into());
            let table = format!("t{k}");
            ddl.push_str(&format!("CREATE TABLE {table} (id text PRIMARY KEY, owner_col text);\n"));
            for r in recs {
                ddl.push_str(&format!(
                    "INSERT INTO {table} VALUES ('{}', {});\n",
                    r.id.replace('\'', "''"),
                    r.owner.as_ref().map(|o| format!("'{}'", o.replace('\'', "''"))).unwrap_or_else(|| "NULL".into())
                ));
            }
            let mut columns = BTreeMap::new();
            columns.insert(owner_field, "owner_col".to_string());
            tables.insert(c.clone(), SqlTable { table, collection: c.clone(), columns, share_table: "record_share".into() });
        }
        for s in &data.shares {
            ddl.push_str(&format!(
                "INSERT INTO record_share VALUES ('{}', '{}', '{}', '{}', '{}');\n",
                s.collection.replace('\'', "''"),
                s.record.replace('\'', "''"),
                s.who,
                s.id.replace('\'', "''"),
                s.level
            ));
        }
        pg.batch_execute(&ddl).expect("load data");
        let mut queries = 0usize;
        let mut sql_bad = Vec::new();
        let mut decided = 0usize;
        for u in &data.users {
            let mut cp = Map::new();
            cp.insert("profileId".into(), json!(u.profile));
            cp.insert("tenantId".into(), json!(t));
            cp.insert("userId".into(), json!(u.user_id));
            cp.insert("userType".into(), json!(if u.portal { "PORTAL" } else { "INTERNAL" }));
            cp.insert("memberOf".into(), json!(u.groups));
            let cp = PrincipalIn { id: u.email.clone(), attr: cp };
            for (c, table) in &tables {
                let lp = match compiled.list_predicate(&cp, "read", table, &clock) {
                    Ok(lp) => lp,
                    Err(e) => {
                        sql_bad.push(json!({"user": u.email, "collection": c, "error": e}));
                        continue;
                    }
                };
                let want = expected_read.get(&(u.email.clone(), c.clone())).cloned().unwrap_or_default();
                let got: BTreeSet<String> = match lp.decision {
                    Some(cedar_policy::Decision::Deny) => {
                        decided += 1;
                        BTreeSet::new()
                    }
                    _ => {
                        if lp.decision.is_some() {
                            decided += 1;
                        }
                        let (_, _, inlined) = select_ids(table, &lp.predicate);
                        queries += 1;
                        pg.query(&inlined, &[])
                            .map(|rows| rows.iter().map(|row| row.get::<_, String>(0)).collect())
                            .unwrap_or_else(|e| panic!("query: {e}\n{inlined}"))
                    }
                };
                if got != want {
                    sql_bad.push(json!({"user": u.email, "collection": c, "missing": want.difference(&got).count(), "extra": got.difference(&want).count()}));
                }
            }
        }
        let recs: usize = data.records.values().map(Vec::len).sum();
        println!(
            "tenant {}: {} users x {} records in {} collections, {} shares: per-row {} decisions ({} allowed, {} only via a share), {} differ; SQL {} list queries + {} decided without a query, {} differ",
            p.file_stem().and_then(|s| s.to_str()).unwrap_or(""),
            data.users.len(),
            recs,
            data.records.len(),
            data.shares.len(),
            decisions,
            allowed_by_ref,
            via_share,
            bad.len(),
            queries,
            decided,
            sql_bad.len()
        );
        report.push(json!({
            "tenant": t, "users": data.users.len(), "collections": data.records.len(), "records": recs, "shares": data.shares.len(),
            "perRow": {"decisions": decisions, "allowed": allowed_by_ref, "viaShareOnly": via_share, "mismatches": bad},
            "sql": {"queries": queries, "decidedWithoutQuery": decided, "mismatches": sql_bad},
        }));
    }
    write_json(&out_dir().join("owner-share.json"), &json!({"tenants": report}));
}
