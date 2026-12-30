//! What a report shows its reader (kn-dev spec p11/01 K2, K7, R22, R26-R32, R45, R50), on the core
//! process as `serve` wires it.
//!
//! The matrix is the test this feature stands on: every number a report gives a caller is compared
//! with a count over the records the same caller reads from the list route, one by one. The
//! counting here knows nothing of the engine's SQL or of its evaluator.

use std::collections::{BTreeMap, BTreeSet};

use core_reporting::testing::table;

use super::module_installs::{Fixture, Version};
use super::*;
use kn_service::assertion::Binding;

/// How a collection is scoped: every record, the caller's own, the binding's reach, none.
const SCOPES: [&str; 4] = ["all", "own", "org", "none"];
const TARGETS: [&str; 4] = ["ra_t_all", "ra_t_own", "ra_t_org", "ra_t_none"];
const ROOTS: [&str; 4] = ["ra_r_all", "ra_r_own", "ra_r_org", "ra_r_none"];
/// The root's reference to each target.
const LINKS: [&str; 4] = ["toAll", "toOwn", "toOrg", "toNone"];
const NONE: usize = 3;
const PEOPLE: usize = 3;
const RECORDS: usize = 72;

/// SplitMix64: the same records on every run.
struct Random(u64);

impl Random {
    fn below(&mut self, end: usize) -> usize {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        usize::try_from((z ^ (z >> 31)) % u64::try_from(end).unwrap()).unwrap()
    }
}

/// Who reads.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Caller {
    Member,
    /// A person who may read every collection, through a module that may not read the `none` ones.
    Delegated,
    Portal,
}

struct World {
    f: Fixture,
    /// The module a delegated caller goes through.
    via: Option<Uuid>,
    users: [Uuid; PEOPLE],
    at_north: [Binding; PEOPLE],
}

async fn posted(h: &Harness, collection: &str, body: Value) -> String {
    let (status, answer) = h.post(&h.b, h.b.admin, collection, body).await;
    assert_eq!(status, StatusCode::CREATED, "{collection}: {answer}");
    resource_id(&answer)
}

impl World {
    /// The records and the three callers.
    async fn new(pool: PgPoolOptions, connect: PgConnectOptions) -> Self {
        Self::of(pool, connect, true).await
    }

    /// The records and the member alone, bound to the root.
    async fn of_a_member(pool: PgPoolOptions, connect: PgConnectOptions) -> Self {
        Self::of(pool, connect, false).await
    }

    async fn of(pool: PgPoolOptions, connect: PgConnectOptions, everyone: bool) -> Self {
        let f = Fixture::new(pool, connect, &[]).await;
        let (h, t) = (&f.h, &f.h.b);
        let text = |name: &str| json!({"name": name, "type": "STRING"});
        let number = |name: &str| json!({"name": name, "type": "INTEGER"});
        let to = |name: &str, collection: &str| json!({"name": name, "type": "LOOKUP", "reference": {"collection": collection}});
        let shared = [
            text("name"),
            text("secretText"),
            number("secretSize"),
            to("owner", "users"),
        ];
        let mut ids = BTreeMap::new();
        for (names, own) in [
            (TARGETS, vec![text("tag"), number("cost")]),
            (ROOTS, {
                let mut fields = vec![number("size")];
                fields.extend(LINKS.iter().zip(TARGETS).map(|(link, target)| to(link, target)));
                fields
            }),
        ] {
            for (name, scope) in names.into_iter().zip(SCOPES) {
                let mut body = definition(name, json!([&shared[..], &own[..]].concat()));
                let attributes = &mut body["data"]["attributes"];
                attributes["displayField"] = json!("name");
                attributes["treeScope"] = json!(if scope == "org" { "node" } else { "tenant" });
                let (status, answer) = h
                    .call(Method::POST, &definitions_path(t, None), t, Some(t.admin), Some(body))
                    .await;
                assert_eq!(status, StatusCode::CREATED, "{answer}");
                let id = h.collection_id(t, name).await;
                if scope == "own" {
                    let owner = json!({"ownerField": "owner", "ownerScope": "ALL", "ownerScopeReads": true});
                    let (status, answer) = h.patch(t, t.admin, "collections", &id.to_string(), owner).await;
                    assert_eq!(status, StatusCode::OK, "{answer}");
                }
                ids.insert(name, id);
            }
        }

        let mut profiles = BTreeMap::new();
        for (profile, wide) in [("Reporter", false), ("Wide Reporter", true)] {
            if wide && !everyone {
                continue;
            }
            let id = posted(h, "profiles", json!({"name": profile})).await;
            for permission in ["API_ACCESS", "CREATE_REPORTS"] {
                let grant = json!({"profileId": id, "permissionName": permission});
                posted(h, "profile-system-permissions", grant).await;
            }
            for (name, collection) in &ids {
                if name.ends_with("none") && !wide {
                    continue;
                }
                let grant = json!({"profileId": id, "collectionId": collection, "canRead": true});
                posted(h, "profile-object-permissions", grant).await;
                let mut admin = h.tdb.admin().await;
                let secrets: Vec<Uuid> = sqlx::query_scalar(
                    "SELECT id FROM field WHERE collection_id = $1 AND name IN ('secretText', 'secretSize')",
                )
                .bind(collection)
                .fetch_all(&mut admin)
                .await
                .unwrap();
                assert_eq!(secrets.len(), 2);
                for field in secrets {
                    let grant = json!({"profileId": id, "fieldId": field, "visibility": "HIDDEN"});
                    posted(h, "profile-field-permissions", grant).await;
                }
            }
            profiles.insert(profile, id);
        }

        if !everyone {
            let member = h.user(t, "ra-member@tenant-b.example.com", "Reporter").await;
            let users = [member, t.admin, Uuid::nil()];
            records(h, &users, &[t.uuid(); 4]).await;
            let nowhere = Binding {
                node: t.uuid(),
                assignment: Uuid::nil(),
            };
            let world = Self {
                f,
                via: None,
                users,
                at_north: [nowhere; PEOPLE],
            };
            world.converged(&[Caller::Member]).await;
            return world;
        }
        let tree = super::node_admin::Tree::new(h).await;
        let mut users = [Uuid::nil(); PEOPLE];
        let mut at_north = Vec::new();
        for (place, (email, profile)) in [
            ("ra-member@tenant-b.example.com", "Reporter"),
            ("ra-wide@tenant-b.example.com", "Wide Reporter"),
            ("ra-portal@tenant-b.example.com", "Reporter"),
        ]
        .into_iter()
        .enumerate()
        {
            let user = h.user(t, email, profile).await;
            let profile = crate::testing::parse_any(&profiles[profile]).unwrap();
            let (status, answer) = h.assign(t, t.admin, user, tree.north, profile).await;
            assert_eq!(status, StatusCode::CREATED, "{answer}");
            at_north.push(Binding {
                node: tree.north,
                assignment: crate::testing::parse_any(answer["data"]["id"].as_str().unwrap()).unwrap(),
            });
            users[place] = user;
        }
        h.execute(
            "UPDATE platform_user SET user_type = 'PORTAL' WHERE tenant_id = $1 AND id = $2",
            t.uuid(),
            users[2],
        )
        .await;
        let nodes = [t.uuid(), tree.north, tree.north_1, tree.south];
        records(h, &users, &nodes).await;

        let objects: Vec<Value> = TARGETS[..NONE]
            .iter()
            .chain(&ROOTS[..NONE])
            .map(|name| json!({"collection": name, "actions": ["read"]}))
            .collect();
        let (_, via) = f
            .acting_install(&Version {
                id: "ra-acting",
                version: "1.0.0",
                files: vec![],
                permissions: json!({"system": [], "objects": [], "delegated": {
                    "system": ["CREATE_REPORTS"], "objects": objects,
                }}),
            })
            .await;
        let world = Self {
            f,
            via: Some(via),
            users,
            at_north: at_north.try_into().unwrap(),
        };
        world
            .converged(&[Caller::Member, Caller::Delegated, Caller::Portal])
            .await;
        world
    }

    /// Waits until each caller's permissions are the ones granted.
    async fn converged(&self, callers: &[Caller]) {
        let path = format!("/{}/api/me/permissions", self.f.h.b.slug);
        for &caller in callers {
            let mut last = Value::Null;
            let mut ready = false;
            for _ in 0..200 {
                let (status, body) = self.call(caller, false, Method::GET, &path, None).await;
                let held = &body["data"]["attributes"];
                ready = status == StatusCode::OK
                    && held["systemPermissions"]["CREATE_REPORTS"] == true
                    && TARGETS[..NONE].iter().chain(&ROOTS[..NONE]).all(|name| {
                        held["objectPermissions"][name]["canRead"] == true
                            && held["fieldPermissions"][name]["secretText"] == "HIDDEN"
                            && held["fieldPermissions"][name]["secretSize"] == "HIDDEN"
                    })
                    && [TARGETS[NONE], ROOTS[NONE]]
                        .iter()
                        .all(|name| held["objectPermissions"][name]["canRead"] != true);
                last = body;
                if ready {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            assert!(ready, "{caller:?} never converged: {last}");
        }
    }

    /// A request of `caller`, bound to the root or to North.
    async fn call(
        &self,
        caller: Caller,
        north: bool,
        method: Method,
        path: &str,
        body: Option<Value>,
    ) -> (StatusCode, Value) {
        let h = &self.f.h;
        let place = caller as usize;
        let user = self.users[place];
        if caller != Caller::Delegated {
            return match north {
                true => h.call_bound(self.at_north[place], method, path, &h.b, user, body).await,
                false => h.call(method, path, &h.b, Some(user), body).await,
            };
        }
        let path = &crate::testing::wire_path(h.registry.prefixes(), path);
        let body = body.map(|body| crate::testing::wire_body(h.registry.prefixes(), &body));
        let now = jiff::Timestamp::now().as_second();
        let mut claims = json!({
            "iss": kn_service::assertion::ISSUER, "aud": crate::AUDIENCE, "iat": now, "exp": now + 30,
            "tid": h.b.uuid(), "sub": user, "amr": "delegated", "act": self.via.unwrap(),
            "htm": method.as_str(), "htu": path,
        });
        if north {
            claims["nid"] = json!(self.at_north[place].node);
            claims["aid"] = json!(self.at_north[place].assignment);
        }
        let mut request = h
            .http
            .request(method, h.running.url(path))
            .header(kn_service::assertion::HEADER, h.running.sign_bound(&claims));
        if let Some(body) = body {
            request = request
                .header("content-type", "application/vnd.api+json")
                .body(body.to_string());
        }
        read(request.send().await.unwrap()).await
    }

    /// The records of `collection` as the caller's list serves them; `None` when it is refused.
    async fn list(&self, caller: Caller, north: bool, collection: &str, filter: &str) -> Option<Vec<Value>> {
        let path = api_path(&self.f.h.b, &format!("{collection}?page[size]=200{filter}"));
        let (status, body) = self.call(caller, north, Method::GET, &path, None).await;
        if status == StatusCode::FORBIDDEN {
            return None;
        }
        assert_eq!(status, StatusCode::OK, "{collection}: {body}");
        let rows = body["data"].as_array().unwrap().clone();
        assert!(
            !body.to_string().contains("secret"),
            "a hidden field is not served: {body}"
        );
        assert!(rows.len() <= RECORDS, "one page holds them all");
        Some(rows)
    }

    /// The datasets of a preview of `datasets`.
    async fn preview(&self, caller: Caller, north: bool, datasets: &[Value]) -> Vec<Value> {
        let definition = json!({"schemaVersion": 1, "datasets": datasets});
        let body = json!({"data": {"type": "report-previews", "attributes": {"definition": definition}}});
        let path = api_path(&self.f.h.b, "report-previews");
        let (status, body) = self.call(caller, north, Method::POST, &path, Some(body)).await;
        assert_eq!(status, StatusCode::CREATED, "{caller:?}: {body}");
        body["data"]["attributes"]["datasets"].as_array().unwrap().clone()
    }
}

/// Writes the records of the eight collections: each at a random node, with a random owner.
async fn records(h: &Harness, users: &[Uuid; PEOPLE], nodes: &[Uuid; 4]) {
    let mut random = Random(11);
    let schema = h.scope(&h.b).await.data_schema().as_str().to_owned();
    let id = |collection: usize, n: usize| format!("00000000-0000-4000-8{collection:03}-{n:012}");
    let mut sql = String::from("SET session_replication_role = replica;");
    for (place, name) in TARGETS.into_iter().chain(ROOTS).enumerate() {
        let mut admin = h.tdb.admin().await;
        let columns: Vec<String> = sqlx::query_scalar(
            "SELECT column_name::text FROM information_schema.columns WHERE table_schema = $1 AND table_name = $2",
        )
        .bind(&schema)
        .bind(name)
        .fetch_all(&mut admin)
        .await
        .unwrap();
        let count = if place < TARGETS.len() { RECORDS / 4 } else { RECORDS };
        let mut names = BTreeSet::new();
        let rows: Vec<Value> = (0..count)
            .map(|n| {
                let owner = random.below(PEOPLE + 2);
                // Only a node-scoped collection keeps records below the root.
                let node = nodes[random.below(4)];
                let node = if name.ends_with("org") { node } else { nodes[0] };
                let mut row = json!({
                    "id": id(place, n), "tenant_id": h.b.uuid(), "org_node_id": node,
                    "created_at": "2026-06-01T00:00:00Z", "updated_at": "2026-06-01T00:00:00Z",
                    "name": format!("{name}-{n}"), "owner": users.get(owner),
                    "secret_text": format!("s{}", random.below(3)), "secret_size": random.below(50),
                });
                if place < TARGETS.len() {
                    row["tag"] = json!(["a", "b", "c"].get(random.below(4)));
                    row["cost"] = json!((random.below(5) > 0).then(|| random.below(100)));
                } else {
                    row["size"] = json!((random.below(5) > 0).then(|| random.below(100)));
                    for (target, link) in ["to_all", "to_own", "to_org", "to_none"].into_iter().enumerate() {
                        let linked = random.below(6) > 0;
                        row[link] = json!(linked.then(|| id(target, random.below(RECORDS / 4))));
                    }
                }
                let row = row.as_object().unwrap().clone();
                let row: serde_json::Map<String, Value> =
                    row.into_iter().filter(|(name, _)| columns.contains(name)).collect();
                names.extend(row.keys().cloned());
                Value::Object(row)
            })
            .collect();
        assert!(names.contains("secret_size") && names.contains("owner"), "{columns:?}");
        let names: Vec<String> = names.into_iter().collect();
        let names = names.join(", ");
        let rows = Value::Array(rows);
        sql.push_str(&format!(
            "INSERT INTO \"{schema}\".{name} ({names}) SELECT {names} \
             FROM jsonb_populate_recordset(NULL::\"{schema}\".{name}, '{rows}');"
        ));
    }
    h.tdb.try_as_superuser(&sql).await.unwrap();
}

/// Where a dataset uses a field its reader may not read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Hidden {
    None,
    Key,
    Value,
    ValueFilter,
    Filter,
    Sort,
}

/// One dataset of the matrix.
#[derive(Clone, Copy, Debug)]
struct Shape {
    hidden: Hidden,
    /// The hidden field is the related record's, else the root's own.
    related: bool,
    /// With a filter on a field of the related record.
    filtered: bool,
}

/// Every shape; the last two datasets of a report are the group by the reference and the list.
fn shapes() -> Vec<Shape> {
    let mut out = Vec::new();
    for filtered in [false, true] {
        out.push(Shape {
            hidden: Hidden::None,
            related: false,
            filtered,
        });
    }
    for hidden in [
        Hidden::Key,
        Hidden::Value,
        Hidden::ValueFilter,
        Hidden::Filter,
        Hidden::Sort,
    ] {
        for related in [false, true] {
            out.push(Shape {
                hidden,
                related,
                filtered: false,
            });
        }
    }
    out
}

impl Shape {
    fn dataset(&self, key: &str, root: usize, target: usize) -> Value {
        let link = LINKS[target];
        let related = |name: &str| format!("{link}.{name}");
        let secret = |name: &str| if self.related { related(name) } else { name.to_owned() };
        let condition = |field: String, op: &str, value: &str| json!({"field": field, "op": op, "value": value});
        let mut rows = vec![json!({"key": "tag", "field": related("tag")})];
        let mut values = vec![
            json!({"key": "n", "fn": "count"}),
            json!({"key": "size", "fn": "sum", "field": "size"}),
            json!({"key": "cost", "fn": "sum", "field": related("cost")}),
            json!({"key": "picked", "fn": "count", "filter": {"all": [condition(related("tag"), "eq", "a")]}}),
            json!({"key": "different", "fn": "countDistinct", "field": link}),
        ];
        let mut out = json!({"key": key, "collection": ROOTS[root], "totals": ["rows"]});
        let hidden_sum = json!({"key": "secret", "fn": "sum", "field": secret("secretSize")});
        match self.hidden {
            Hidden::None => {}
            Hidden::Key => rows.push(json!({"key": "secret", "field": secret("secretText")})),
            Hidden::Value => values.push(hidden_sum),
            Hidden::ValueFilter => values.push(json!({"key": "secret", "fn": "count",
                "filter": {"all": [condition(secret("secretText"), "neq", "zzz")]}})),
            Hidden::Filter => out["filter"] = json!({"all": [condition(secret("secretText"), "neq", "zzz")]}),
            Hidden::Sort => {
                values.push(hidden_sum);
                out["sort"] = json!([{"by": "secret", "dir": "desc"}]);
            }
        }
        if self.filtered {
            out["filter"] = json!({"all": [condition(related("tag"), "neq", "b")]});
        }
        out["rows"] = json!(rows);
        out["values"] = json!(values);
        out
    }
}

/// What the caller's lists hold.
struct Lists {
    roots: Vec<Option<Vec<Value>>>,
    targets: Vec<Option<Vec<Value>>>,
    /// The targets the list route answers for the filter of [`Shape::filtered`].
    matching: Vec<Option<Vec<Value>>>,
}

/// A related record, as the lists tell it.
enum Related<'a> {
    Nothing,
    NoAccess,
    Read(&'a Value),
}

impl Lists {
    fn related(&self, record: &Value, target: usize) -> Related<'_> {
        let id = &record["relationships"][LINKS[target]]["data"]["id"];
        if id.is_null() {
            return Related::Nothing;
        }
        let rows = self.targets[target].iter().flatten();
        rows.into_iter()
            .find(|row| row["id"] == *id)
            .map_or(Related::NoAccess, Related::Read)
    }

    /// The lines of a dataset's table, counted one record at a time; `Err` with its status.
    fn expected(&self, shape: &Shape, root: usize, target: usize) -> Result<Vec<String>, &'static str> {
        let records = self.roots[root].as_ref().ok_or("noAccess")?;
        let closed = self.targets[target].is_none();
        if matches!(shape.hidden, Hidden::Filter | Hidden::Sort) || (shape.filtered && closed) {
            return Err("refused");
        }
        let mut groups: BTreeMap<String, Vec<&Value>> = BTreeMap::from([("total".to_owned(), Vec::new())]);
        for record in records {
            let related = self.related(record, target);
            let tag = match &related {
                Related::Nothing => "-".to_owned(),
                Related::NoAccess => "noAccess".to_owned(),
                Related::Read(row) => row["attributes"]["tag"].as_str().unwrap_or("-").to_owned(),
            };
            // R29: a condition holds only on a related record the reader's own list finds with it.
            let found = |row: &Value| self.matching[target].iter().flatten().any(|m| m["id"] == row["id"]);
            if shape.filtered && !matches!(related, Related::Read(row) if found(row)) {
                continue;
            }
            if !closed {
                groups.entry(tag).or_default().push(record);
            }
            groups.entry("total".to_owned()).or_default().push(record);
        }
        Ok(groups
            .into_iter()
            .map(|(name, records)| {
                let sum = |values: Vec<i64>| match values.is_empty() {
                    true => "-".to_owned(),
                    false => values.iter().sum::<i64>().to_string(),
                };
                let of = |row: &Value, name: &str| row["attributes"][name].as_i64();
                let read: Vec<&Value> = records
                    .iter()
                    .filter_map(|record| match self.related(record, target) {
                        Related::Read(row) => Some(row),
                        _ => None,
                    })
                    .collect();
                let mut cells = vec![
                    records.len().to_string(),
                    sum(records.iter().filter_map(|record| of(record, "size")).collect()),
                ];
                if !closed {
                    cells.push(sum(read.iter().filter_map(|row| of(row, "cost")).collect()));
                    let picked = read.iter().filter(|row| row["attributes"]["tag"] == "a").count();
                    cells.push(picked.to_string());
                }
                let different: BTreeSet<&str> = read.iter().filter_map(|row| row["id"].as_str()).collect();
                cells.push(different.len().to_string());
                format!("{name}: {}", cells.join(" "))
            })
            .collect())
    }

    /// The lines of the group by the reference itself.
    fn by_reference(&self, root: usize, target: usize) -> Result<Vec<String>, &'static str> {
        let mut groups: BTreeMap<String, usize> = BTreeMap::new();
        for record in self.roots[root].as_ref().ok_or("noAccess")? {
            let name = match self.related(record, target) {
                Related::Nothing => "-".to_owned(),
                Related::NoAccess => "noAccess".to_owned(),
                Related::Read(row) => row["id"].as_str().unwrap().to_owned(),
            };
            *groups.entry(name).or_default() += 1;
        }
        Ok(groups.into_iter().map(|(name, n)| format!("{name}: {n}")).collect())
    }

    /// The rows of the detail list.
    fn detail(&self, root: usize, target: usize) -> Result<Vec<String>, &'static str> {
        let records = self.roots[root].as_ref().ok_or("noAccess")?;
        Ok(records
            .iter()
            .map(|record| {
                let name = record["attributes"]["name"].as_str().unwrap();
                let (id, tag) = match self.related(record, target) {
                    Related::Nothing => ("-", "-"),
                    Related::NoAccess => ("noAccess", "noAccess"),
                    Related::Read(row) => (
                        row["id"].as_str().unwrap(),
                        row["attributes"]["tag"].as_str().unwrap_or("-"),
                    ),
                };
                match self.targets[target].is_some() {
                    true => format!("{name} {id} {tag}"),
                    false => format!("{name} {id}"),
                }
            })
            .collect())
    }
}

/// The lines of a served dataset, in one order; `Err` with its status.
fn served(dataset: &Value) -> Result<Vec<String>, String> {
    let status = dataset["status"].as_str().unwrap();
    if status != "ok" {
        assert!(dataset.get("cells").is_none(), "{dataset}");
        return Err(status.to_owned());
    }
    let mut lines = table(dataset);
    if dataset["kind"] == "groups" {
        lines.remove(0);
    }
    lines.sort();
    Ok(lines)
}

/// K2, K7, R26-R32, R50: every root scope × target scope × hidden field × binding × caller, each
/// group against a count of the records the same caller reads one by one.
#[sqlx::test(migrations = false)]
async fn matrix_matches_the_list(pool: PgPoolOptions, connect: PgConnectOptions) {
    let world = World::new(pool, connect).await;
    let shapes = shapes();
    let (mut compared, mut no_access, mut wrong) = (0, 0, Vec::new());
    // The records each axis leaves the caller, to prove the axes bite.
    let mut seen: BTreeMap<String, Vec<usize>> = BTreeMap::new();
    for caller in [Caller::Member, Caller::Delegated, Caller::Portal] {
        for north in [false, true] {
            let mut lists = Lists {
                roots: Vec::new(),
                targets: Vec::new(),
                matching: Vec::new(),
            };
            for name in ROOTS {
                lists.roots.push(world.list(caller, north, name, "").await);
            }
            for name in TARGETS {
                lists.targets.push(world.list(caller, north, name, "").await);
                lists
                    .matching
                    .push(world.list(caller, north, name, "&filter[tag][neq]=b").await);
            }
            assert!(lists.roots[NONE].is_none() && lists.targets[NONE].is_none());
            seen.insert(
                format!("{caller:?} {}", if north { "North" } else { "root" }),
                lists.roots.iter().flatten().map(Vec::len).collect(),
            );
            for (root, target) in (0..16).map(|n| (n / 4, n % 4)) {
                let mut datasets = Vec::new();
                let mut expected = Vec::new();
                for (place, shape) in shapes.iter().enumerate() {
                    datasets.push(shape.dataset(&format!("s{place}"), root, target));
                    expected.push((format!("{shape:?}"), lists.expected(shape, root, target)));
                }
                datasets.push(json!({"key": "reference", "collection": ROOTS[root],
                    "rows": [{"key": "to", "field": LINKS[target]}], "values": [{"key": "n", "fn": "count"}]}));
                expected.push(("by reference".to_owned(), lists.by_reference(root, target)));
                datasets.push(json!({"key": "list", "collection": ROOTS[root], "kind": "records",
                    "fields": [{"key": "name", "field": "name"}, {"key": "to", "field": LINKS[target]},
                        {"key": "tag", "field": format!("{}.tag", LINKS[target])}],
                    "limit": {"rows": 200}}));
                expected.push(("records".to_owned(), lists.detail(root, target)));

                let mut answers = Vec::new();
                for part in datasets.chunks(7) {
                    answers.extend(world.preview(caller, north, part).await);
                }
                assert_eq!(answers.len(), expected.len());
                for (answer, (shape, expected)) in answers.iter().zip(expected) {
                    compared += 1;
                    let expected = expected.map_err(str::to_owned).map(|mut lines| {
                        lines.sort();
                        lines
                    });
                    let found = served(answer);
                    no_access += found.iter().flatten().filter(|line| line.contains("noAccess")).count();
                    if found != expected {
                        wrong.push(format!(
                            "{caller:?} north={north} root={} target={} {shape}\n  report {found:?}\n  lists  {expected:?}",
                            SCOPES[root], SCOPES[target]
                        ));
                    }
                }
            }
        }
    }
    let count = wrong.len();
    wrong.truncate(5);
    assert!(count == 0, "{count} of {compared} differ:\n{}", wrong.join("\n"));
    assert_eq!(compared, 3 * 2 * 16 * 14);
    assert!(no_access > 500, "only {no_access} lines hold a record out of reach");
    // `all`, `own`, `org`: an owner scope always narrows, a reach only below the root.
    for (who, rows) in &seen {
        assert_eq!(rows.len(), 3, "{seen:?}");
        assert!(rows[0] == RECORDS && rows[1] > 5 && rows[1] < RECORDS / 2, "{seen:?}");
        assert_eq!(rows[2] < RECORDS, who.ends_with("North"), "{seen:?}");
        assert!(rows[2] > 5, "{seen:?}");
    }
}

/// R28: records out of the reader's reach are one group, a record that no longer exists among
/// them, also when the key is the reference itself; a row with no reference is the empty group;
/// and the total is every root the reader's list holds.
#[sqlx::test(migrations = false)]
async fn no_access_is_one_group(pool: PgPoolOptions, connect: PgConnectOptions) {
    let world = World::of_a_member(pool, connect).await;
    let h = &world.f.h;
    let schema = h.scope(&h.b).await.data_schema().as_str().to_owned();
    // Three rows on records of three other people's, one on a record that is gone.
    let sql = format!(
        "SET session_replication_role = replica; \
         UPDATE \"{schema}\".ra_r_all SET to_own = '00000000-0000-4000-8000-00000000dead' WHERE name = 'ra_r_all-0'; \
         UPDATE \"{schema}\".ra_r_all SET to_own = NULL WHERE name = 'ra_r_all-1';"
    );
    h.tdb.try_as_superuser(&sql).await.unwrap();
    let lists = Lists {
        roots: vec![world.list(Caller::Member, false, ROOTS[0], "").await],
        targets: vec![
            Some(Vec::new()),
            world.list(Caller::Member, false, TARGETS[1], "").await,
        ],
        matching: Vec::new(),
    };
    let records = lists.roots[0].as_ref().unwrap();
    let closed = records
        .iter()
        .filter(|r| matches!(lists.related(r, 1), Related::NoAccess));
    let closed: BTreeSet<&str> = closed
        .map(|r| r["relationships"]["toOwn"]["data"]["id"].as_str().unwrap())
        .collect();
    assert!(closed.len() > 3, "several records out of reach: {closed:?}");
    let count = json!([{"key": "n", "fn": "count"}]);
    let answers = world
        .preview(
            Caller::Member,
            false,
            &[
                json!({"key": "by", "collection": ROOTS[0], "rows": [{"key": "to", "field": "toOwn"}],
                    "values": count, "totals": ["rows"]}),
                json!({"key": "tag", "collection": ROOTS[0], "rows": [{"key": "tag", "field": "toOwn.tag"}],
                    "values": count, "totals": ["rows"]}),
            ],
        )
        .await;
    for (answer, expected) in answers.iter().zip([
        lists.by_reference(0, 1).unwrap(),
        // The same number of rows out of reach by the reference as by a field behind it.
        Vec::new(),
    ]) {
        let rows = answer["rows"].as_array().unwrap();
        let states: Vec<&Value> = rows.iter().filter(|r| r["keys"][0]["state"] == "noAccess").collect();
        assert_eq!(states.len(), 1, "{answer}");
        assert_eq!(
            states[0]["keys"],
            json!([{"state": "noAccess"}]),
            "no id and no label: {answer}"
        );
        for id in &closed {
            assert!(!answer.to_string().contains(id), "{id}: {answer}");
        }
        let mut lines = served(answer).unwrap();
        assert!(lines.contains(&format!("total: {}", records.len())), "{lines:?}");
        lines.retain(|line| !line.starts_with("total"));
        let n = |lines: &[String], name: &str| lines.iter().find(|l| l.starts_with(name)).cloned();
        assert_eq!(n(&lines, "noAccess"), n(&lists.by_reference(0, 1).unwrap(), "noAccess"));
        if !expected.is_empty() {
            assert_eq!(lines, expected);
        }
    }
}

/// R29: a condition on a related field never holds on a record the reader cannot open, whatever
/// its operator, and the note says that some could not be read, without a count.
#[sqlx::test(migrations = false)]
async fn related_filters_never_match_unreadable(pool: PgPoolOptions, connect: PgConnectOptions) {
    let world = World::of_a_member(pool, connect).await;
    let records = world.list(Caller::Member, false, ROOTS[0], "").await.unwrap();
    let mut lists = Lists {
        roots: Vec::new(),
        targets: vec![
            Some(Vec::new()),
            world.list(Caller::Member, false, TARGETS[1], "").await,
        ],
        matching: Vec::new(),
    };
    let conditions = [
        ("eq", json!("a"), "&filter[tag][eq]=a"),
        ("neq", json!("a"), "&filter[tag][neq]=a"),
        ("isnull", json!(true), "&filter[tag][isnull]=true"),
        ("isnull", json!(false), "&filter[tag][isnull]=false"),
    ];
    for (op, value, filter) in conditions {
        let matching = world.list(Caller::Member, false, TARGETS[1], filter).await.unwrap();
        lists.matching = vec![None, Some(matching)];
        let holds = |record: &&Value| match lists.related(record, 1) {
            Related::Read(row) => lists.matching[1].iter().flatten().any(|m| m["id"] == row["id"]),
            // No record: its tag is empty.
            Related::Nothing => op == "isnull" && value == json!(true),
            Related::NoAccess => false,
        };
        let expected = records.iter().filter(holds).count();
        let condition = json!({"field": "toOwn.tag", "op": op, "value": value});
        let values = json!([{"key": "n", "fn": "count"},
            {"key": "own", "fn": "count", "filter": {"all": [condition]}}]);
        let answers = world
            .preview(
                Caller::Member,
                false,
                &[
                    json!({"key": "all", "collection": ROOTS[0], "filter": {"all": [condition]}, "values": values}),
                    json!({"key": "any", "collection": ROOTS[0], "filter": {"any": [condition]}, "values": values}),
                    json!({"key": "one", "collection": ROOTS[0], "values": values}),
                    json!({"key": "open", "collection": ROOTS[0], "filter": {"all": [
                        {"field": "toAll.tag", "op": op, "value": value}]}, "values": [{"key": "n", "fn": "count"}]}),
                ],
            )
            .await;
        assert_eq!(
            served(&answers[0]).unwrap(),
            [format!("total: {expected} {expected}")],
            "{op}"
        );
        assert_eq!(
            served(&answers[1]).unwrap(),
            [format!("total: {expected} {expected}")],
            "{op}"
        );
        assert_eq!(
            served(&answers[2]).unwrap(),
            [format!("total: {} {expected}", records.len())],
            "{op}"
        );
        for limited in &answers[..3] {
            assert_eq!(
                limited["notes"],
                json!(["RELATED_RECORDS_NOT_ALL_READABLE"]),
                "{limited}"
            );
        }
        assert_eq!(
            answers[3]["notes"],
            json!([]),
            "every target is readable: {}",
            answers[3]
        );
    }
}

/// R22: a check reads metadata only: it answers while another transaction holds every table of
/// records it names.
#[sqlx::test(migrations = false)]
async fn a_check_runs_no_query_on_records(pool: PgPoolOptions, connect: PgConnectOptions) {
    let world = World::of_a_member(pool, connect).await;
    let h = &world.f.h;
    let schema = h.scope(&h.b).await.data_schema().as_str().to_owned();
    let tables: Vec<String> = TARGETS
        .iter()
        .chain(&ROOTS)
        .map(|t| format!("\"{schema}\".{t}"))
        .collect();
    let mut holder = h.tdb.admin().await;
    let lock = format!("BEGIN; LOCK TABLE {} IN ACCESS EXCLUSIVE MODE", tables.join(", "));
    sqlx::raw_sql(sqlx::AssertSqlSafe(lock))
        .execute(&mut holder)
        .await
        .unwrap();
    let datasets: Vec<Value> = shapes()
        .iter()
        .take(8)
        .enumerate()
        .map(|(place, shape)| shape.dataset(&format!("s{place}"), 0, 1))
        .collect();
    let definition = json!({"schemaVersion": 1, "datasets": datasets});
    let path = api_path(&h.b, "report-checks");
    let body = json!({"data": {"type": "report-checks", "attributes": {"definition": definition}}});
    let answer = world.call(Caller::Member, false, Method::POST, &path, Some(body));
    let (status, body) = tokio::time::timeout(Duration::from_secs(10), answer)
        .await
        .expect("a check waits for no table of records");
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(body["data"]["attributes"]["valid"], true, "{body}");
    assert_eq!(
        body["data"]["attributes"]["datasets"].as_array().unwrap().len(),
        8,
        "{body}"
    );
}

/// R45: `CREATE_REPORTS` is seeded on every built-in profile whose people read business records,
/// and on no other; without it both routes are `403`, and no guest has it.
#[sqlx::test(migrations = false)]
async fn seeded_profiles(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let mut admin = h.tdb.admin().await;
    let held: Vec<String> = sqlx::query_scalar(
        "SELECT p.name FROM profile_system_permission g JOIN profile p ON p.tenant_id = g.tenant_id AND p.id = g.profile_id \
         WHERE g.tenant_id = $1 AND g.permission_name = 'CREATE_REPORTS' ORDER BY p.name",
    )
    .bind(h.b.uuid())
    .fetch_all(&mut admin)
    .await
    .unwrap();
    assert_eq!(
        held,
        [
            "Contract Manager",
            "Marketing User",
            "Read Only",
            "Solution Manager",
            "Standard User",
            "System Administrator"
        ]
    );
    let definition = json!({"schemaVersion": 1, "datasets": [
        {"key": "d", "collection": "profiles", "values": [{"key": "n", "fn": "count"}]}]});
    let with = h.user(&h.b, "reports@tenant-b.example.com", "Standard User").await;
    let without = h.user(&h.b, "none@tenant-b.example.com", "Minimum Access").await;
    for route in ["report-checks", "report-previews"] {
        let body = json!({"data": {"type": route, "attributes": {"definition": definition}}});
        // Past the permission, the definition is judged: a report starts from no system collection.
        let judged = match route {
            "report-checks" => StatusCode::CREATED,
            _ => StatusCode::UNPROCESSABLE_ENTITY,
        };
        for (user, expected) in [(with, judged), (without, StatusCode::FORBIDDEN)] {
            let (status, answer) = h
                .call(
                    Method::POST,
                    &api_path(&h.b, route),
                    &h.b,
                    Some(user),
                    Some(body.clone()),
                )
                .await;
            assert_eq!(status, expected, "{route}: {answer}");
        }
        let (status, answer) = h
            .call(Method::POST, &api_path(&h.b, route), &h.b, None, Some(body))
            .await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{route}: {answer}");
    }
}
