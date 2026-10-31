//! `spike-b owner-share <cerbos-url> <pg-url>`: owner scope + record shares.
//!
//! Today, owner scope and shares are not in Cerbos: a list read is the owner predicate in SQL
//! (`TenantScopePolicy.ownerScope`), then a per-row Cerbos check, then share widening
//! (`RecordShareAccessService.widen`); writes add `OwnerScopeGuardHook`. This harness
//! 1. builds that reference composition from a real PDP's record decisions plus Rust ports of
//!    the owner predicate, the share widening and the write guard;
//! 2. compares the compiled Cedar policy set, decided per row, against it (read and edit);
//! 3. runs TPE with the resource unknown, turns the residual into a SQL `WHERE`, executes it on
//!    PostgreSQL and checks the row set equals both of the above.

use std::collections::{BTreeMap, BTreeSet};
use std::time::Instant;

use cedar_policy::Authorizer;
use kn_authz_cedar::compile::{self, Options};
use kn_authz_cedar::model::{Fixture, OwnerScope};
use kn_authz_cedar::request::{Check, Clock, Shares};
use kn_authz_cedar::residual_sql::{SqlTable, select_ids};
use kn_authz_cedar::table::{Effect, Kind, PrincipalIn, ResourceIn, Row};
use serde_json::{Map, Value, json};

use crate::{cerbos, root, write_json};

struct User {
    email: &'static str,
    user_id: &'static str,
    profile: &'static str,
    portal: bool,
    groups: &'static [&'static str],
}

const USERS: [User; 6] = [
    User { email: "staff-a@example.test", user_id: "aaaaaaaa-0000-0000-0000-00000000000a", profile: "p-staff", portal: false, groups: &["g-sales"] },
    User { email: "staff-d@example.test", user_id: "aaaaaaaa-0000-0000-0000-00000000000d", profile: "p-staff", portal: false, groups: &[] },
    User { email: "staff-b@example.test", user_id: "aaaaaaaa-0000-0000-0000-00000000000b", profile: "p-staffall", portal: false, groups: &["g-ops"] },
    User { email: "member-c@example.test", user_id: "aaaaaaaa-0000-0000-0000-00000000000c", profile: "p-member", portal: true, groups: &["g-members"] },
    User { email: "member-f@example.test", user_id: "aaaaaaaa-0000-0000-0000-00000000000f", profile: "p-member", portal: true, groups: &["g-members", "g-vip"] },
    User { email: "member-e@example.test", user_id: "aaaaaaaa-0000-0000-0000-00000000000e", profile: "p-member", portal: true, groups: &[] },
];
const OTHER_OWNER: &str = "aaaaaaaa-0000-0000-0000-0000000000ff";

#[derive(Clone)]
struct Share {
    record: String,
    who: &'static str,
    id: String,
    level: &'static str,
}

struct Rec {
    id: String,
    attrs: Map<String, Value>,
    owner: String,
}

fn records(collection: &str, n: usize) -> (Vec<Rec>, Vec<Share>) {
    let statuses = ["open", "closed", "secret", "public"];
    let owners: Vec<&str> = USERS.iter().map(|u| u.user_id).chain([OTHER_OWNER]).collect();
    let mut recs = Vec::new();
    let mut shares = Vec::new();
    for i in 0..n {
        let id = format!("{}-{i:03}", &collection[..1]);
        let owner = owners[(i * 3 + collection.len()) % owners.len()].to_string();
        let mut a = Map::new();
        a.insert("status".into(), json!(statuses[(i / 2 + collection.len()) % 4]));
        a.insert("amount".into(), json!(((i * 3737) % 150_000) as f64 / 100.0));
        a.insert("owner".into(), json!(owner));
        match collection {
            "tickets" => {
                a.insert("subject".into(), json!(format!("Ticket {i}")));
                a.insert("priority".into(), json!((i % 9) + 1));
            }
            "memos" => {
                a.insert("body".into(), json!(format!("memo {i}")));
            }
            _ => {}
        }
        // a few rows with no status: has-guards must hold in SQL too
        if i % 23 == 5 {
            a.remove("status");
        }
        let mut share = |who: &'static str, sid: &str, level: &'static str| {
            shares.push(Share { record: id.clone(), who, id: sid.to_string(), level });
        };
        if i % 7 == 0 {
            share("USER", USERS[0].user_id, "READ");
        }
        if i % 11 == 0 {
            share("USER", USERS[3].user_id, "EDIT");
        }
        if i % 5 == 0 {
            share("GROUP", "g-sales", "READ");
        }
        if i % 13 == 0 {
            share("GROUP", "g-members", "EDIT");
        }
        if i % 17 == 0 {
            share("GROUP", "g-vip", "READ");
        }
        if i % 19 == 0 {
            share("USER", USERS[1].user_id, "EDIT");
        }
        recs.push(Rec { id, attrs: a, owner });
    }
    (recs, shares)
}

fn shares_for(shares: &[Share], rec: &str) -> Shares {
    let mut s = Shares::default();
    for sh in shares.iter().filter(|s| s.record == rec) {
        let read = sh.level == "READ" || sh.level == "EDIT";
        let edit = sh.level == "EDIT";
        match sh.who {
            "USER" => {
                if read {
                    s.read_users.push(sh.id.clone());
                }
                if edit {
                    s.edit_users.push(sh.id.clone());
                }
            }
            _ => {
                if read {
                    s.read_groups.push(sh.id.clone());
                }
                if edit {
                    s.edit_groups.push(sh.id.clone());
                }
            }
        }
    }
    s
}

/// `RecordShareAccessService.widen` for one record.
fn widen(shares: &[Share], rec: &str, u: &User, action: &str) -> bool {
    shares.iter().any(|s| {
        s.record == rec
            && ((s.who == "USER" && s.id == u.user_id) || (s.who == "GROUP" && u.groups.contains(&s.id.as_str())))
            && match action {
                "read" => s.level == "READ" || s.level == "EDIT",
                "edit" => s.level == "EDIT",
                _ => false,
            }
    })
}

fn any_share(shares: &[Share], rec: &str, u: &User) -> bool {
    shares.iter().any(|s| s.record == rec && ((s.who == "USER" && s.id == u.user_id) || (s.who == "GROUP" && u.groups.contains(&s.id.as_str()))))
}

/// `CallerContext.ownerScoped`
fn owner_scoped(f: &Fixture, scope: OwnerScope, u: &User, write: bool) -> bool {
    let p = f.profiles.iter().find(|p| p.id == u.profile);
    let grant = |perm: &str| !u.portal && p.is_some_and(|p| p.has_system(perm));
    match scope {
        OwnerScope::None => false,
        OwnerScope::Portal => u.portal,
        OwnerScope::All => u.portal || !(if write { grant("MODIFY_ALL_DATA") } else { grant("VIEW_ALL_DATA") }),
    }
}

/// `TenantScopePolicy.ownerScope` as a row predicate.
fn owner_pred(f: &Fixture, scope: OwnerScope, shares: &[Share], r: &Rec, u: &User) -> bool {
    if !owner_scoped(f, scope, u, false) {
        return true;
    }
    if u.user_id.is_empty() {
        return false;
    }
    match scope {
        OwnerScope::All => r.owner == u.user_id || any_share(shares, &r.id, u),
        _ => r.owner == u.user_id,
    }
}

fn cedar_principal(u: &User, tenant: &str) -> PrincipalIn {
    let mut a = Map::new();
    a.insert("profileId".into(), json!(u.profile));
    a.insert("tenantId".into(), json!(tenant));
    a.insert("userId".into(), json!(u.user_id));
    a.insert("userType".into(), json!(if u.portal { "PORTAL" } else { "INTERNAL" }));
    a.insert("memberOf".into(), json!(u.groups));
    PrincipalIn { id: u.email.into(), attr: a }
}

fn cerbos_principal(u: &User, tenant: &str) -> PrincipalIn {
    let mut a = Map::new();
    a.insert("profileId".into(), json!(u.profile));
    a.insert("tenantId".into(), json!(tenant));
    a.insert("userId".into(), json!(u.user_id));
    PrincipalIn { id: u.email.into(), attr: a }
}

fn resource(r: &Rec, collection: &str, tenant: &str) -> ResourceIn {
    let mut a = Map::new();
    a.insert("collectionId".into(), json!(collection));
    a.insert("tenantId".into(), json!(tenant));
    for (k, v) in &r.attrs {
        a.insert(k.clone(), v.clone());
    }
    ResourceIn { id: r.id.clone(), attr: a }
}

fn sql_literal(v: &Value) -> String {
    match v {
        Value::Null => "NULL".into(),
        Value::Number(n) => n.to_string(),
        Value::String(s) => format!("'{}'", s.replace('\'', "''")),
        other => format!("'{}'", other.to_string().replace('\'', "''")),
    }
}

pub fn run(cerbos_url: &str, pg_url: &str) {
    let root = root();
    let fixture: Fixture =
        serde_json::from_str(&std::fs::read_to_string(root.join("out/fixtures/owner-share.json")).expect("run `spike-b prepare` first"))
            .expect("fixture");
    let t = fixture.tenant_id.clone();
    let compiled = compile::compile(&fixture, &Options::default()).expect("compile");
    assert!(compiled.validation_errors.is_empty(), "{:?}", compiled.validation_errors);
    let dir = root.join("out/cedar").join(&t);
    std::fs::create_dir_all(&dir).expect("mkdir");
    std::fs::write(dir.join("schema.cedarschema"), &compiled.schema_src).expect("write");
    std::fs::write(dir.join("policies.cedar"), &compiled.policy_src).expect("write");

    let collections = ["tickets", "orders", "memos"];
    let mut data: BTreeMap<&str, (Vec<Rec>, Vec<Share>)> = BTreeMap::new();
    for c in collections {
        data.insert(c, records(c, 120));
    }

    // 1. the reference composition: real PDP decisions + ported owner scope / widening / guard
    let pushes = cerbos::push_all(cerbos_url, &root.join("out/policies"), std::slice::from_ref(&t));
    let failed: Vec<_> = pushes.iter().filter(|p| !p.ok).map(|p| format!("{} {} {}", p.file, p.status, p.body)).collect();
    assert!(failed.is_empty(), "policy push failed: {failed:?}");
    let mut rows = Vec::new();
    for u in &USERS {
        for c in collections {
            for r in &data[c].0 {
                for action in ["read", "edit"] {
                    rows.push(Row {
                        n: rows.len(),
                        scope: t.clone(),
                        kind: Kind::Record,
                        action: action.into(),
                        principal: cerbos_principal(u, &t),
                        resource: resource(r, c, &t),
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
            let c = r.resource.attr["collectionId"].as_str().unwrap_or("").to_string();
            ((r.principal.id.clone(), c, r.resource.id.clone(), r.action.clone()), r.cerbos == Some(Effect::Allow))
        })
        .collect();

    // 2. per-row Cedar vs the reference
    let clock = Clock::now();
    let authorizer = Authorizer::new();
    let mut per_row = Vec::new();
    let mut per_row_bad = Vec::new();
    let mut expected_read: BTreeMap<(&str, &str), BTreeSet<String>> = BTreeMap::new();
    for u in &USERS {
        let cp = cedar_principal(u, &t);
        for c in collections {
            let coll = fixture.collection_by_name(c).expect("collection");
            let (recs, shares) = &data[c];
            for r in recs {
                let res = resource(r, c, &t);
                let sh = shares_for(shares, &r.id);
                for action in ["read", "edit"] {
                    let cerbos_ok = pdp[&(u.email.to_string(), c.to_string(), r.id.clone(), action.to_string())];
                    let reference = if action == "read" {
                        owner_pred(&fixture, coll.owner_scope, shares, r, u) && (cerbos_ok || widen(shares, &r.id, u, "read"))
                    } else {
                        let advice = cerbos_ok || widen(shares, &r.id, u, "edit");
                        let guard = !owner_scoped(&fixture, coll.owner_scope, u, true) || (!u.user_id.is_empty() && r.owner == u.user_id);
                        advice && guard
                    };
                    let o = compiled.decide(&authorizer, &Check { kind: Kind::Record, action, principal: &cp, resource: &res, shares: Some(&sh) }, &clock);
                    let cedar = o.effect == Effect::Allow;
                    per_row.push(());
                    if cedar != reference {
                        per_row_bad.push(json!({"user": u.email, "collection": c, "record": r.id, "action": action,
                            "reference": reference, "cedar": cedar, "pdp": cerbos_ok, "reasons": o.reasons, "errors": o.errors}));
                    }
                    if action == "read" && reference {
                        expected_read.entry((u.email, c)).or_default().insert(r.id.clone());
                    }
                }
            }
        }
    }
    println!("per-row: {} decisions, {} differ from the reference composition", per_row.len(), per_row_bad.len());
    for b in per_row_bad.iter().take(10) {
        println!("  {b}");
    }

    // 3. TPE residual -> SQL on PostgreSQL
    let mut pg = postgres::Client::connect(pg_url, postgres::NoTls).expect("postgres");
    let mut ddl = String::from(
        "DROP TABLE IF EXISTS tickets, orders, memos, record_share;\n\
         CREATE TABLE tickets (id text PRIMARY KEY, subject text, status text, priority integer, amount numeric(18,2), owner text);\n\
         CREATE TABLE orders (id text PRIMARY KEY, status text, amount numeric(18,2), owner text);\n\
         CREATE TABLE memos (id text PRIMARY KEY, status text, body text, amount numeric(18,2), owner text);\n\
         CREATE TABLE record_share (collection text, record_id text, shared_with_type text, shared_with_id text, access_level text);\n",
    );
    for c in collections {
        let (recs, shares) = &data[c];
        for r in recs {
            let mut cols = vec!["id".to_string()];
            let mut vals = vec![sql_literal(&json!(r.id))];
            for (k, v) in &r.attrs {
                cols.push(k.clone());
                vals.push(sql_literal(v));
            }
            ddl.push_str(&format!("INSERT INTO {c} ({}) VALUES ({});\n", cols.join(", "), vals.join(", ")));
        }
        for s in shares {
            ddl.push_str(&format!(
                "INSERT INTO record_share VALUES ('{c}', '{}', '{}', '{}', '{}');\n",
                s.record, s.who, s.id, s.level
            ));
        }
    }
    pg.batch_execute(&ddl).expect("load data");

    let mut sql_bad = Vec::new();
    let mut examples = Vec::new();
    let mut tpe_us = Vec::new();
    let mut queries = 0usize;
    for u in &USERS {
        let cp = cedar_principal(u, &t);
        for c in collections {
            let table = SqlTable { table: c.into(), collection: c.into(), columns: BTreeMap::new(), share_table: "record_share".into() };
            let started = Instant::now();
            let lp = match compiled.list_predicate(&cp, "read", &table, &clock) {
                Ok(lp) => lp,
                Err(e) => {
                    sql_bad.push(json!({"user": u.email, "collection": c, "error": e}));
                    continue;
                }
            };
            let (bound, values, inlined) = select_ids(&table, &lp.predicate);
            tpe_us.push(started.elapsed().as_secs_f64() * 1e6);
            queries += 1;
            let got: BTreeSet<String> = pg.query(&inlined, &[]).expect("query").iter().map(|row| row.get::<_, String>(0)).collect();
            let want = expected_read.get(&(u.email, c)).cloned().unwrap_or_default();
            if got != want {
                sql_bad.push(json!({"user": u.email, "collection": c, "sql": inlined,
                    "missing": want.difference(&got).collect::<Vec<_>>(), "extra": got.difference(&want).collect::<Vec<_>>()}));
            }
            examples.push(json!({
                "user": u.email, "profile": u.profile, "portal": u.portal, "collection": c,
                "decision": lp.decision.map(|d| format!("{d:?}")),
                "truePermits": lp.permits_true,
                "residuals": lp.residuals,
                "sql": bound,
                "values": format!("{values:?}"),
                "inlined": inlined,
                "rows": got.len(),
            }));
        }
    }
    tpe_us.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let p50 = tpe_us.get(tpe_us.len() / 2).copied().unwrap_or(0.0);
    let max = tpe_us.last().copied().unwrap_or(0.0);
    println!("sql: {queries} list queries (6 users x 3 collections), {} differ from the reference; TPE+SQL build p50 {p50:.0} µs, max {max:.0} µs", sql_bad.len());
    for b in sql_bad.iter().take(10) {
        println!("  {b}");
    }
    for e in &examples {
        if (e["user"] == "member-c@example.test" || e["user"] == "staff-a@example.test") && e["collection"] == "tickets" {
            println!("\n-- {} on tickets\n{}\n-- inlined\n{}", e["user"], e["sql"].as_str().unwrap_or(""), e["inlined"].as_str().unwrap_or(""));
        }
    }
    write_json(
        &root.join("out/owner-share.json"),
        &json!({
            "perRow": {"decisions": per_row.len(), "mismatches": per_row_bad},
            "sql": {"queries": queries, "mismatches": sql_bad, "tpeAndSqlBuildMicros": {"p50": p50, "max": max}},
            "examples": examples,
        }),
    );
}
