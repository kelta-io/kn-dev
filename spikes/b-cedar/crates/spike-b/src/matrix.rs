//! The request matrix: every (principal variant x resource variant x action) for each
//! fixture tenant, plus the exact checks `CerbosGeneratedPolicyIT` asserts.

use kn_authz_cedar::model::Fixture;
use kn_authz_cedar::table::{Effect, Kind, PrincipalIn, ResourceIn, Row};
use serde_json::{Map, Value, json};

pub const ALICE: &str = "11111111-1111-1111-1111-111111111111";
pub const BOB: &str = "22222222-2222-2222-2222-222222222222";
pub const IT_EMAIL: &str = "user@example.test";
pub const U1: &str = "aaaaaaaa-0000-0000-0000-000000000001";
pub const U2: &str = "aaaaaaaa-0000-0000-0000-000000000002";
pub const E1: &str = "u1@example.test";
pub const E2: &str = "u2@example.test";
pub const E3: &str = "anon@example.test";

const ACTIONS: [&str; 5] = ["create", "read", "edit", "delete", "approve"];
const FIELD_ACTIONS: [&str; 4] = ["read", "write", "unmask", "edit"];

#[derive(Clone)]
struct PVar {
    email: &'static str,
    attr: Map<String, Value>,
    tags: Vec<String>,
}

fn pvar(
    email: &'static str,
    profile: &str,
    tenant: &str,
    user: &str,
    geo: Option<&str>,
    groups: Option<&[&str]>,
) -> PVar {
    let mut attr = Map::new();
    attr.insert("profileId".into(), json!(profile));
    attr.insert("tenantId".into(), json!(tenant));
    attr.insert("userId".into(), json!(user));
    if let Some(geo) = geo {
        attr.insert("geoCountry".into(), json!(geo));
    }
    let mut tags = Vec::new();
    if let Some(groups) = groups {
        attr.insert("groups".into(), json!(groups));
        tags.push("principal-groups".into());
    }
    PVar { email, attr, tags }
}

fn obj(v: Value) -> Map<String, Value> {
    match v {
        Value::Object(m) => m,
        _ => Map::new(),
    }
}

struct Builder {
    rows: Vec<Row>,
}

impl Builder {
    #[allow(clippy::too_many_arguments)]
    fn push(
        &mut self,
        scope: &str,
        kind: Kind,
        action: &str,
        p: &PVar,
        rid: &str,
        rattr: Map<String, Value>,
        extra_tags: &[String],
        it: Option<Effect>,
    ) {
        let mut tags = p.tags.clone();
        tags.extend(extra_tags.iter().cloned());
        self.rows.push(Row {
            n: self.rows.len(),
            scope: scope.into(),
            kind,
            action: action.into(),
            principal: PrincipalIn { id: p.email.into(), attr: p.attr.clone() },
            resource: ResourceIn { id: rid.into(), attr: rattr },
            tags,
            cerbos: None,
            it_expected: it,
            cerbos_error: None,
        });
    }
}

fn record_attrs(collection: &str, tenant: &str, extra: &Map<String, Value>) -> Map<String, Value> {
    let mut m = Map::new();
    m.insert("collectionId".into(), json!(collection));
    m.insert("tenantId".into(), json!(tenant));
    for (k, v) in extra {
        m.insert(k.clone(), v.clone());
    }
    m
}

/// Exactly the checks of `CerbosGeneratedPolicyIT`, with the IT's expected 4-char strings.
fn it_rows(b: &mut Builder) {
    let t = "tenant-golden";
    let cases: Vec<(Kind, &str, &str, &str, Value, &str, &str)> = vec![
        (Kind::Collection, "admin-profile", t, "col-a", json!({}), ALICE, "AAAA"),
        (Kind::Collection, "admin-profile", t, "col-c", json!({}), ALICE, "AAAA"),
        (Kind::Collection, "editor-profile", t, "col-a", json!({}), ALICE, ".AA."),
        (Kind::Collection, "editor-profile", t, "col-b", json!({}), ALICE, ".A.."),
        (Kind::Collection, "editor-profile", t, "col-c", json!({}), ALICE, "...."),
        (Kind::Collection, "viewer-profile", t, "col-c", json!({}), ALICE, ".A.."),
        (Kind::Collection, "nobody-profile", t, "col-a", json!({}), ALICE, "...."),
        (Kind::Collection, "unknown-profile", t, "col-a", json!({}), ALICE, "...."),
        (Kind::Collection, "", t, "col-a", json!({}), ALICE, "...."),
        (Kind::Collection, "editor-profile", "other-tenant", "col-a", json!({}), ALICE, "...."),
        (Kind::Collection, "module-profile", t, "col-b", json!({}), ALICE, ".A.."),
        (Kind::Collection, "module-profile", t, "col-a", json!({}), ALICE, "...."),
        (Kind::Collection, "module-profile", t, "col-c", json!({}), ALICE, "...."),
        (Kind::Record, "module-profile", t, "bookings", json!({}), ALICE, ".A.."),
        (Kind::Record, "module-profile", t, "contacts", json!({}), ALICE, "...."),
        (Kind::Collection, "module-profile", "other-tenant", "col-b", json!({}), ALICE, "...."),
        (Kind::Record, "editor-profile", t, "accounts", json!({}), ALICE, ".AA."),
        (Kind::Record, "editor-profile", t, "col-a", json!({}), ALICE, "...."),
        (Kind::Record, "editor-profile", t, "accounts", json!({"status": "open"}), ALICE, ".AA."),
        (Kind::Record, "editor-profile", t, "accounts", json!({"status": "locked"}), ALICE, ".A.."),
        (Kind::Record, "admin-profile", t, "accounts", json!({"status": "locked"}), ALICE, "AAAA"),
        (Kind::Record, "editor-profile", t, "bookings", json!({"createdBy": ALICE}), ALICE, ".AA."),
        (Kind::Record, "editor-profile", t, "bookings", json!({"createdBy": ALICE}), BOB, ".A.."),
        (Kind::Record, "editor-profile", t, "bookings", json!({"createdBy": IT_EMAIL}), "", ".A.."),
    ];
    for (kind, profile, tenant, coll, extra, user, expected) in cases {
        let mut attr = Map::new();
        attr.insert("profileId".into(), json!(profile));
        attr.insert("tenantId".into(), json!(tenant));
        attr.insert("userId".into(), json!(user));
        let p = PVar { email: IT_EMAIL, attr, tags: vec!["golden-it".into()] };
        let mut rattr = Map::new();
        rattr.insert("collectionId".into(), json!(coll));
        for (k, v) in obj(extra) {
            rattr.insert(k, v);
        }
        for (i, action) in ["create", "read", "edit", "delete"].iter().enumerate() {
            let exp = if expected.as_bytes()[i] == b'A' { Effect::Allow } else { Effect::Deny };
            b.push(t, kind, action, &p, "resource-1", rattr.clone(), &[], Some(exp));
        }
    }
}

fn system_rows(b: &mut Builder, scope: &str, principals: &[PVar]) {
    let features =
        ["API_ACCESS", "VIEW_SETUP", "MANAGE_USERS", "VIEW_ALL_DATA", "MODIFY_ALL_DATA", "NOPE"];
    for p in principals {
        for f in features {
            let attr = obj(json!({"featureName": f}));
            b.push(scope, Kind::SystemFeature, f, p, f, attr, &[], None);
        }
        // action that does not match the feature resource
        let attr = obj(json!({"featureName": "API_ACCESS"}));
        b.push(scope, Kind::SystemFeature, "MANAGE_USERS", p, "API_ACCESS", attr, &[], None);
    }
}

fn collection_rows(b: &mut Builder, scope: &str, principals: &[PVar], ids: &[&str]) {
    for p in principals {
        for id in ids {
            for a in ACTIONS {
                let attr = obj(json!({"collectionId": id}));
                b.push(scope, Kind::Collection, a, p, id, attr, &[], None);
            }
        }
    }
}

fn field_rows(b: &mut Builder, scope: &str, principals: &[PVar], fields: &[(&str, &str)]) {
    for p in principals {
        for (c, f) in fields {
            for a in FIELD_ACTIONS {
                let attr = obj(json!({"collectionId": c, "fieldId": f}));
                b.push(scope, Kind::Field, a, p, f, attr, &[], None);
            }
        }
    }
}

fn record_rows(
    b: &mut Builder,
    scope: &str,
    principals: &[PVar],
    collections: &[&str],
    variants: &[(String, Value, Vec<String>)],
) {
    for p in principals {
        for c in collections {
            for (rid, extra, vtags) in variants {
                for a in ACTIONS {
                    let attr = record_attrs(c, scope, &obj(extra.clone()));
                    b.push(scope, Kind::Record, a, p, rid, attr, vtags, None);
                }
            }
        }
    }
}

fn golden(b: &mut Builder) {
    let t = "tenant-golden";
    let mut ps = Vec::new();
    for profile in [
        "admin-profile",
        "editor-profile",
        "viewer-profile",
        "nobody-profile",
        "module-profile",
        "unknown-profile",
        "",
    ] {
        for tenant in [t, "other-tenant"] {
            for user in [ALICE, BOB, ""] {
                ps.push(pvar(IT_EMAIL, profile, tenant, user, Some(""), None));
            }
        }
    }
    system_rows(b, t, &ps);
    collection_rows(b, t, &ps, &["col-a", "col-b", "col-c", "accounts", "col-z"]);
    field_rows(b, t, &ps, &[("accounts", "status"), ("col-a", "status")]);
    let variants: Vec<(String, Value, Vec<String>)> = vec![
        ("g0".into(), json!({}), vec![]),
        ("g1".into(), json!({"status": "open"}), vec![]),
        ("g2".into(), json!({"status": "locked"}), vec![]),
        ("g3".into(), json!({"createdBy": ALICE}), vec![]),
        ("g4".into(), json!({"createdBy": BOB}), vec![]),
        ("g5".into(), json!({"createdBy": IT_EMAIL}), vec![]),
        ("g6".into(), json!({"status": "locked", "createdBy": ALICE}), vec![]),
    ];
    record_rows(b, t, &ps, &["accounts", "bookings", "contacts", "col-a", "col-b"], &variants);
}

fn extended(b: &mut Builder) {
    let t = "tenant-ext";
    let mut ps = Vec::new();
    for profile in
        ["p-sales", "p-support", "p-auditor", "p-ops", "p-portal", "p-empty", "unknown", ""]
    {
        for tenant in [t, "other-tenant"] {
            for (user, email) in [(U1, E1), ("", E3)] {
                ps.push(pvar(email, profile, tenant, user, Some(""), None));
            }
        }
    }
    system_rows(b, t, &ps);
    collection_rows(b, t, &ps, &["c-acc", "c-case", "c-note", "c-gone", "accounts", "c-zzz"]);
    field_rows(
        b,
        t,
        &ps,
        &[
            ("accounts", "ssn"),
            ("accounts", "amount"),
            ("accounts", "ownerEmail"),
            ("accounts", "notes"),
            ("accounts", "name"),
            ("cases", "status"),
            ("cases", "subject"),
            ("notes", "body"),
            ("c-acc", "ssn"),
            ("unknown", "x"),
        ],
    );
    let variants: Vec<(String, Value, Vec<String>)> = vec![
        ("x0".into(), json!({}), vec![]),
        ("x1".into(), json!({"status": "locked"}), vec![]),
        ("x2".into(), json!({"status": "open", "createdBy": U1}), vec![]),
        ("x3".into(), json!({"region": "APAC", "createdBy": U2}), vec![]),
        ("x4".into(), json!({"status": "locked", "region": "APAC", "createdBy": U1}), vec![]),
        ("x5".into(), json!({"body": "public"}), vec![]),
        ("x6".into(), json!({"body": "secret", "region": "EU"}), vec![]),
    ];
    record_rows(
        b,
        t,
        &ps,
        &["accounts", "cases", "notes", "archived-things", "c-gone", "c-acc", "nope"],
        &variants,
    );
}

pub fn rule_record_variants() -> Vec<(String, Value, Vec<String>)> {
    let mismatch = vec!["type-mismatch".to_string()];
    vec![
        ("rec-0".into(), json!({}), vec![]),
        (
            "rec-1".into(),
            json!({"status": "open", "region": "US", "amount": 1500.0, "qty": 4, "active": true,
                   "name": "ACM-123", "createdBy": U1, "ownerEmail": E1,
                   "dueAt": "2020-01-01T00:00:00Z", "createdAt": "2020-01-01T00:00:00Z",
                   "tags": "[vip, gold]", "ssn": "123-45"}),
            vec![],
        ),
        (
            "rec-2".into(),
            json!({"status": "closed", "region": "APAC", "amount": 50.0, "qty": 1, "active": false,
                   "name": "Acme Ltd", "createdBy": U2, "ownerEmail": E2,
                   "dueAt": "2999-01-01T00:00:00Z", "createdAt": "2999-01-01T00:00:00Z",
                   "tags": "[gold]", "ssn": ""}),
            vec![],
        ),
        (
            "rec-3".into(),
            json!({"status": "locked", "region": "EU", "amount": 20000.0, "qty": 3, "active": true,
                   "name": "acme", "dueAt": "2025-12-31T23:59:59Z"}),
            vec![],
        ),
        (
            "rec-4".into(),
            json!({"status": "pending", "amount": 10000.0, "qty": 6, "name": "A", "region": "NL"}),
            vec![],
        ),
        (
            "rec-5".into(),
            json!({"status": "new", "amount": "15000", "qty": "3", "active": "true", "name": "5.5"}),
            mismatch.clone(),
        ),
        (
            "rec-6".into(),
            json!({"dueAt": "2026-01-01", "name": "", "status": "OPEN", "createdAt": "not-a-date"}),
            vec![],
        ),
        (
            "rec-7".into(),
            json!({"amount": 1e20, "qty": 2.5, "name": "Zed-9", "region": "US"}),
            vec!["number-out-of-decimal-range".to_string(), "type-mismatch".to_string()],
        ),
        (
            "rec-8".into(),
            json!({"amount": 10000.00001, "status": "open", "qty": 5}),
            vec!["number-beyond-4dp".to_string()],
        ),
        (
            "rec-9".into(),
            json!({"amount": -0.5, "region": "eu", "active": true, "tags": "[vipx]"}),
            vec![],
        ),
        ("rec-10".into(), json!({"status": "open", "amount": 100.0, "region": "BE"}), vec![]),
        ("rec-11".into(), json!({"status": "closed", "active": true, "region": "NL"}), vec![]),
    ]
}

fn rule_tenant(b: &mut Builder, fixture: &Fixture) {
    let t = fixture.tenant_id.as_str();
    let ps = vec![
        pvar(E1, "p-rules", t, U1, Some(""), None),
        pvar(E2, "p-rules", t, U2, Some("NL"), Some(&["sales"])),
        pvar(E3, "p-rules", t, "", Some("US"), Some(&["sales-emea", "a"])),
        pvar(E1, "p-rules", t, U1, Some("BE"), Some(&["x"])),
        pvar(E2, "p-rules", t, U1, Some(""), Some(&[])),
        pvar(E1, "p-other", t, U1, Some(""), None),
        pvar(E1, "p-viewall", t, U1, Some(""), None),
        pvar(E1, "unknown", t, U1, Some(""), None),
        pvar(E1, "p-rules", "other-tenant", U1, Some(""), None),
    ];
    record_rows(b, t, &ps, &["things"], &rule_record_variants());
    // the id instead of the name: the record policy is name-keyed
    // ... which also probes whether a rule leaks to another collection's records
    record_rows(b, t, &ps[..1], &["c-things"], &rule_record_variants());
}

pub fn build(fixtures: &[Fixture]) -> Vec<Row> {
    let mut b = Builder { rows: Vec::new() };
    it_rows(&mut b);
    for f in fixtures {
        match f.tenant_id.as_str() {
            "tenant-golden" => golden(&mut b),
            "tenant-ext" => extended(&mut b),
            t if t.starts_with("tenant-r") => rule_tenant(&mut b, f),
            _ => {}
        }
    }
    b.rows
}
