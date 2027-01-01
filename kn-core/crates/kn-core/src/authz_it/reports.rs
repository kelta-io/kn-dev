//! Saved reports on the real gate, over the process as `serve` wires it (kn-dev spec p11/02): who
//! opens, edits, shares and deletes one.

use std::collections::{BTreeMap, BTreeSet};

use kn_service::assertion::Binding;

use super::node_admin::Tree;
use super::*;

mod builder;
mod files;
mod moves;
mod reuse;
mod runs;
mod schedules;
mod versions;

const REPORTS: &str = "reports";
const SHARES: &str = "report-shares";
/// The collection the reports of these tests ask.
const JOBS: &str = "sr_jobs";

/// The people of a tenant with a tree: north has a branch (`north_1`), south stands apart.
struct World {
    h: Harness,
    tree: Tree,
    /// `API_ACCESS`, `CREATE_REPORTS` and `SHARE_REPORTS`.
    owner: Uuid,
    /// The same profile as the owner's.
    editor: Uuid,
    /// `API_ACCESS` alone; [`JOBS`]' `cost` is hidden.
    reader: Uuid,
    /// `API_ACCESS` alone, of type `PORTAL`.
    portal: Uuid,
    readers: Uuid,
    /// Each person's assignment at north, by [`Self::person`].
    north: BTreeMap<Uuid, Binding>,
    /// And at the branch below it.
    north_1: BTreeMap<Uuid, Binding>,
}

/// A definition everyone who reads [`JOBS`] can run.
fn count_of_jobs() -> Value {
    json!({"schemaVersion": 1, "datasets": [
        {"key": "jobs", "title": "Jobs", "collection": JOBS, "values": [{"key": "count", "fn": "count"}]}
    ]})
}

fn report(name: &str) -> Value {
    json!({"data": {"type": REPORTS, "attributes": {
        "name": name, "displayName": name, "definition": count_of_jobs(),
    }}})
}

fn id_in(body: &Value) -> String {
    body["data"]["id"]
        .as_str()
        .unwrap_or_else(|| panic!("no id: {body}"))
        .to_owned()
}

impl World {
    async fn new(pool: PgPoolOptions, connect: PgConnectOptions) -> Self {
        Self::over(Harness::new(pool, connect).await).await
    }

    async fn over(h: Harness) -> Self {
        let t = &h.b;
        let tree = Tree::new(&h).await;
        let mut body = definition(
            JOBS,
            json!([{"name": "title", "type": "STRING"}, {"name": "cost", "type": "INTEGER"}]),
        );
        body["data"]["attributes"]["displayField"] = json!("title");
        body["data"]["attributes"]["idPrefix"] = json!("srj");
        let (status, answer) = h
            .call(Method::POST, &definitions_path(t, None), t, Some(t.admin), Some(body))
            .await;
        assert_eq!(status, StatusCode::CREATED, "{answer}");
        let jobs = h.collection_id(t, JOBS).await;
        let mut profiles = Vec::new();
        for (name, permissions) in [
            ("Report authors", &["API_ACCESS", "CREATE_REPORTS", "SHARE_REPORTS"][..]),
            ("Report readers", &["API_ACCESS"][..]),
        ] {
            let (status, answer) = h.post(t, t.admin, "profiles", json!({"name": name})).await;
            assert_eq!(status, StatusCode::CREATED, "{answer}");
            let profile = crate::testing::parse_any(&id_in(&answer)).unwrap();
            for permission in permissions {
                let grant = json!({"profileId": profile, "permissionName": permission});
                let (status, answer) = h.post(t, t.admin, "profile-system-permissions", grant).await;
                assert_eq!(status, StatusCode::CREATED, "{answer}");
            }
            if permissions.len() == 1 {
                let cost: Uuid = sqlx::query_scalar(
                    "SELECT id FROM field WHERE tenant_id = $1 AND collection_id = $2 AND name = 'cost'",
                )
                .bind(t.uuid())
                .bind(jobs)
                .fetch_one(&mut h.tdb.admin().await)
                .await
                .unwrap();
                let grant = json!({"profileId": profile, "fieldId": cost, "visibility": "HIDDEN"});
                let (status, answer) = h.post(t, t.admin, "profile-field-permissions", grant).await;
                assert_eq!(status, StatusCode::CREATED, "{answer}");
            }
            let grant = json!({"profileId": profile, "collectionId": jobs, "canRead": true});
            let (status, answer) = h.post(t, t.admin, "profile-object-permissions", grant).await;
            assert_eq!(status, StatusCode::CREATED, "{answer}");
            profiles.push(profile);
        }
        let mut people = Vec::new();
        let (mut north, mut north_1) = (BTreeMap::new(), BTreeMap::new());
        for (name, place) in [("owner", 0), ("editor", 0), ("reader", 1), ("portal", 1)] {
            let profile = ["Report authors", "Report readers"][place];
            let user = h.user(t, &format!("sr-{name}@tenant-b.example.com"), profile).await;
            for (node, at) in [(tree.north, &mut north), (tree.north_1, &mut north_1)] {
                let (status, answer) = h.assign(t, t.admin, user, node, profiles[place]).await;
                assert_eq!(status, StatusCode::CREATED, "{answer}");
                let assignment = crate::testing::parse_any(&id_in(&answer)).unwrap();
                at.insert(user, Binding { node, assignment });
            }
            people.push(user);
        }
        h.execute(
            "UPDATE platform_user SET user_type = 'PORTAL' WHERE tenant_id = $1 AND id = $2",
            t.uuid(),
            people[3],
        )
        .await;
        let world = Self {
            tree,
            owner: people[0],
            editor: people[1],
            reader: people[2],
            portal: people[3],
            readers: profiles[1],
            north,
            north_1,
            h,
        };
        world.converged().await;
        world
    }

    /// The report `id` as `user` reads it.
    async fn read(&self, user: Uuid, id: &str) -> Value {
        let (status, body) = self
            .call(user, None, Method::GET, &format!("{REPORTS}/{id}"), None)
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        body["data"].clone()
    }

    /// Waits until the bundle holds the last grants.
    async fn converged(&self) {
        let t = &self.h.b;
        let path = format!("/{}/api/me/permissions", t.slug);
        for user in [self.owner, self.portal] {
            let mut last = Value::Null;
            for _ in 0..200 {
                let (status, body) = self.h.get(&path, t, user).await;
                let held = &body["data"]["attributes"];
                if status == StatusCode::OK
                    && held["objectPermissions"][JOBS]["canRead"] == true
                    && (user != self.owner || held["systemPermissions"]["SHARE_REPORTS"] == true)
                {
                    last = Value::Null;
                    break;
                }
                last = body;
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            assert!(last.is_null(), "never converged: {last}");
        }
    }

    /// A request of `user` at the root, or bound to `at`.
    async fn call(
        &self,
        user: Uuid,
        at: Option<Binding>,
        method: Method,
        rest: &str,
        body: Option<Value>,
    ) -> (StatusCode, Value) {
        let t = &self.h.b;
        let path = api_path(t, rest);
        match at {
            Some(at) => self.h.call_bound(at, method, &path, t, user, body).await,
            None => self.h.call(method, &path, t, Some(user), body).await,
        }
    }

    async fn create(&self, user: Uuid, at: Option<Binding>, name: &str) -> String {
        let (status, body) = self.call(user, at, Method::POST, REPORTS, Some(report(name))).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        id_in(&body)
    }

    /// A report that belongs to the workspace, as a configuration apply leaves one.
    async fn workspace(&self, name: &str) -> String {
        let id = self.create(self.h.b.admin, None, name).await;
        let row = crate::testing::parse_any(&id).unwrap();
        self.h
            .execute(
                "UPDATE report SET owner_id = NULL WHERE tenant_id = $1 AND id = $2",
                self.h.b.uuid(),
                row,
            )
            .await;
        id
    }

    async fn share(&self, user: Uuid, report: &str, to: (&str, &str, Uuid), more: Value) -> (StatusCode, Value) {
        let (field, kind, id) = to;
        let body = json!({"data": {"type": SHARES, "attributes": more, "relationships": {
            "report": {"data": {"type": REPORTS, "id": report}},
            field: {"data": {"type": kind, "id": id}},
        }}});
        self.call(user, None, Method::POST, SHARES, Some(body)).await
    }

    async fn unshare(&self, report: &str) {
        let row = crate::testing::parse_any(report).unwrap();
        self.h
            .execute(
                "DELETE FROM report_share WHERE tenant_id = $1 AND report_id = $2",
                self.h.b.uuid(),
                row,
            )
            .await;
    }

    /// The names of the reports the list serves `user`.
    async fn listed(&self, user: Uuid, at: Option<Binding>, query: &str) -> BTreeSet<String> {
        let (status, body) = self
            .call(user, at, Method::GET, &format!("{REPORTS}?page[size]=200{query}"), None)
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        body["data"]
            .as_array()
            .unwrap()
            .iter()
            .map(|row| row["attributes"]["name"].as_str().unwrap().to_owned())
            .collect()
    }

    /// Whether `user` opens `report`: every read path agrees.
    async fn opens(&self, user: Uuid, at: Option<Binding>, name: &str, id: &str) -> bool {
        let (status, body) = self.call(user, at, Method::GET, &format!("{REPORTS}/{id}"), None).await;
        let opens = status == StatusCode::OK;
        assert!(opens || status == StatusCode::NOT_FOUND, "{status}: {body}");
        let filter = format!("&filter[name][eq]={name}");
        let listed = self.listed(user, at, &filter).await;
        assert_eq!(listed.contains(name), opens, "the list and the read by id agree");
        let path = format!("{REPORTS}/_aggregate?filter[name][eq]={name}");
        let (status, body) = self.call(user, at, Method::GET, &path, None).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let counted = &body["data"]["attributes"]["total"];
        assert_eq!(counted.as_u64(), Some(u64::from(opens)), "{body}");
        opens
    }
}

/// R8, R9: every kind of share against every kind of caller at every binding.
#[sqlx::test(migrations = false)]
async fn sharing_matrix(pool: PgPoolOptions, connect: PgConnectOptions) {
    let w = World::new(pool, connect).await;
    let t = &w.h.b;
    let mine = w.create(w.owner, None, "mine").await;
    let ours = w.workspace("ours").await;
    let (north, below) = (w.north.clone(), w.north_1.clone());
    // Who, and where they work.
    let callers = [
        ("owner", w.owner, None),
        ("owner in north", w.owner, Some(north[&w.owner])),
        ("editor", w.editor, None),
        ("reader", w.reader, None),
        ("reader in north", w.reader, Some(north[&w.reader])),
        ("reader below north", w.reader, Some(below[&w.reader])),
        ("portal", w.portal, None),
        ("portal in north", w.portal, Some(north[&w.portal])),
        ("admin", t.admin, None),
    ];
    let owner = ["owner", "owner in north"];
    let readers = ["reader", "reader in north", "reader below north"];
    let portals = ["portal", "portal in north"];
    type To = (&'static str, &'static str, Uuid);
    type Case = (&'static str, Option<To>, Value, Vec<&'static str>);
    let cases: [Case; 7] = [
        ("nobody", None, json!({}), vec![]),
        (
            "a person",
            Some(("user", "users", w.reader)),
            json!({}),
            readers.to_vec(),
        ),
        (
            "a portal user",
            Some(("user", "users", w.portal)),
            json!({}),
            portals.to_vec(),
        ),
        (
            "a profile",
            Some(("profile", "profiles", w.readers)),
            json!({}),
            [&readers[..], &portals].concat(),
        ),
        (
            "a node",
            Some(("orgNode", "org-nodes", w.tree.north)),
            json!({}),
            vec!["reader in north"],
        ),
        (
            "a node and below",
            Some(("orgNode", "org-nodes", w.tree.north)),
            json!({"includeBelow": true}),
            vec!["reader in north", "reader below north"],
        ),
        (
            "another node",
            Some(("orgNode", "org-nodes", w.tree.south)),
            json!({"includeBelow": true}),
            vec![],
        ),
    ];
    for (case, to, more, open) in cases {
        w.unshare(&mine).await;
        if let Some(to) = to {
            let (status, body) = w.share(w.owner, &mine, to, more).await;
            assert_eq!(status, StatusCode::CREATED, "{case}: {body}");
        }
        for (who, user, at) in callers {
            let expected = owner.contains(&who) || open.contains(&who);
            assert_eq!(w.opens(user, at, "mine", &mine).await, expected, "{case}: {who}");
        }
    }
    // A workspace report is every member's, and no portal user's, share or not.
    for (who, user, at) in callers {
        assert_eq!(w.opens(user, at, "ours", &ours).await, !portals.contains(&who), "{who}");
    }
    let (status, _) = w.h.call(Method::GET, &api_path(t, REPORTS), t, None, None).await;
    assert!(
        status == StatusCode::UNAUTHORIZED || status == StatusCode::FORBIDDEN,
        "{status}"
    );
}

/// R10, R12: who creates, changes, shares and deletes, and what each refusal says.
#[sqlx::test(migrations = false)]
async fn write_matrix(pool: PgPoolOptions, connect: PgConnectOptions) {
    let w = World::new(pool, connect).await;
    let t = &w.h.b;
    let (north, ours) = (w.north.clone(), w.workspace("ours").await);
    // A create needs the permission, at any node; the caller owns it, and cannot say otherwise.
    for user in [w.reader, w.portal] {
        let (status, body) = w.call(user, None, Method::POST, REPORTS, Some(report("x"))).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    }
    let mut named = report("x");
    named["data"]["relationships"] = json!({"ownerId": {"data": {"type": "users", "id": w.reader}}});
    let (status, body) = w.call(w.owner, None, Method::POST, REPORTS, Some(named)).await;
    assert_eq!((status, code(&body)), (StatusCode::BAD_REQUEST, "immutable"), "{body}");
    let below = w.create(w.owner, Some(north[&w.owner]), "made-in-north").await;
    assert!(w.opens(w.owner, None, "made-in-north", &below).await);

    let mine = w.create(w.owner, None, "mine").await;
    for (user, access) in [(w.editor, "edit"), (w.reader, "open"), (w.portal, "edit")] {
        let (status, body) = w
            .share(w.owner, &mine, ("user", "users", user), json!({"access": access}))
            .await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
    }
    let patch =
        |id: &str, attributes: Value| Some(json!({"data": {"type": REPORTS, "id": id, "attributes": attributes}}));
    let title = json!({"displayName": "Renamed"});
    let (ok, no, unseen) = (StatusCode::OK, StatusCode::FORBIDDEN, StatusCode::NOT_FOUND);
    let private = w.create(w.editor, None, "private").await;
    for (who, user, at, id, attributes, expected) in [
        ("the owner", w.owner, None, &mine, title.clone(), ok),
        (
            "the owner in north",
            w.owner,
            Some(north[&w.owner]),
            &mine,
            title.clone(),
            ok,
        ),
        (
            "the owner's name",
            w.owner,
            None,
            &mine,
            json!({"name": "still-mine"}),
            ok,
        ),
        ("an editor", w.editor, None, &mine, title.clone(), ok),
        (
            "an editor in north",
            w.editor,
            Some(north[&w.editor]),
            &mine,
            title.clone(),
            ok,
        ),
        ("an editor's name", w.editor, None, &mine, json!({"name": "taken"}), no),
        ("a reader", w.reader, None, &mine, title.clone(), no),
        (
            "an editor without the permission",
            w.portal,
            None,
            &mine,
            title.clone(),
            no,
        ),
        ("a stranger", w.owner, None, &private, title.clone(), unseen),
        ("an administrator", t.admin, None, &private, title.clone(), unseen),
        ("a publisher", t.admin, None, &ours, title.clone(), ok),
        ("a member", w.owner, None, &ours, title.clone(), no),
        (
            "a member in north",
            w.owner,
            Some(north[&w.owner]),
            &ours,
            title.clone(),
            no,
        ),
        ("a portal user", w.portal, None, &ours, title.clone(), unseen),
    ] {
        let (status, body) = w
            .call(
                user,
                at,
                Method::PATCH,
                &format!("{REPORTS}/{id}"),
                patch(id, attributes),
            )
            .await;
        assert_eq!(status, expected, "{who}: {body}");
    }
    // A share is the owner's to give and to take, while they hold the permission to give.
    let to_south = ("orgNode", "org-nodes", w.tree.south);
    for (who, user, id, expected) in [
        ("an editor", w.editor, &mine, no),
        ("a reader", w.reader, &mine, no),
        ("an administrator", t.admin, &mine, unseen),
    ] {
        let (status, body) = w.share(user, id, to_south, json!({})).await;
        assert_eq!(status, expected, "{who}: {body}");
    }
    let (status, body) = w.share(t.admin, &ours, to_south, json!({})).await;
    assert_eq!(
        (status, code(&body)),
        (StatusCode::CONFLICT, "REPORT_IS_WORKSPACE"),
        "{body}"
    );
    let path = format!("{SHARES}?filter[report][eq]={mine}");
    for (user, count) in [(w.owner, 3), (w.editor, 0), (t.admin, 0)] {
        let (status, body) = w.call(user, None, Method::GET, &path, None).await;
        assert_eq!(status, ok, "{body}");
        assert_eq!(body["data"].as_array().unwrap().len(), count, "{body}");
    }
    let (_, body) = w.call(w.owner, None, Method::GET, &path, None).await;
    let share = body["data"][0]["id"].as_str().unwrap().to_owned();
    let path = format!("{SHARES}/{share}");
    for (user, expected) in [(w.editor, unseen), (t.admin, unseen), (w.owner, StatusCode::NO_CONTENT)] {
        let (status, body) = w.call(user, None, Method::DELETE, &path, None).await;
        assert_eq!(status, expected, "{body}");
    }
    // A delete: the owner's, and a publisher's of the workspace's.
    for (who, user, id, expected) in [
        ("a reader", w.reader, &mine, no),
        ("an administrator", t.admin, &mine, unseen),
        ("a member", w.owner, &ours, no),
        ("the owner", w.owner, &mine, StatusCode::NO_CONTENT),
        ("a publisher", t.admin, &ours, StatusCode::NO_CONTENT),
    ] {
        let (status, body) = w
            .call(user, None, Method::DELETE, &format!("{REPORTS}/{id}"), None)
            .await;
        assert_eq!(status, expected, "{who}: {body}");
    }
    let shares =
        w.h.count("SELECT count(*) FROM report_share WHERE tenant_id = $1", t)
            .await;
    assert_eq!(shares, 0, "a report takes its shares with it");
}

/// A definition whose figures need [`JOBS`]' `cost`, which a reader does not see.
fn cost_of_jobs() -> Value {
    json!({"schemaVersion": 1, "datasets": [
        {"key": "jobs", "title": "Jobs", "collection": JOBS, "values": [{"key": "count", "fn": "count"}]},
        {"key": "costs", "title": "Costs", "collection": JOBS, "values": [
            {"key": "cost", "fn": "sum", "field": "cost"}, {"key": "count", "fn": "count"}
        ]},
    ]})
}

/// R11, R25, R35: a page made for its reader, the definition only for whom nothing in it is hidden,
/// and a save no editor makes over what they cannot see.
#[sqlx::test(migrations = false)]
async fn page_is_projected(pool: PgPoolOptions, connect: PgConnectOptions) {
    let w = World::new(pool, connect).await;
    let t = &w.h.b;
    let mut body = report("costs");
    body["data"]["attributes"]["definition"] = cost_of_jobs();
    let (status, answer) = w.call(w.owner, None, Method::POST, REPORTS, Some(body)).await;
    assert_eq!(status, StatusCode::CREATED, "{answer}");
    assert_eq!(answer["data"]["attributes"]["definition"], cost_of_jobs(), "{answer}");
    let id = id_in(&answer);
    for user in [w.reader, w.editor] {
        let (status, body) = w
            .share(w.owner, &id, ("user", "users", user), json!({"access": "edit"}))
            .await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        assert!(body["data"]["attributes"]["granteeEmail"].is_string(), "{body}");
    }
    let actions = |data: &Value| -> Vec<String> {
        serde_json::from_value(data["attributes"]["page"]["actions"].clone()).unwrap()
    };
    let own = w.read(w.owner, &id).await;
    assert_eq!(own["attributes"]["definition"], cost_of_jobs());
    assert_eq!(own["attributes"]["visibility"], "shared");
    assert_eq!(actions(&own), ["edit", "rename", "move", "share", "copy", "delete"]);
    let edits = w.read(w.editor, &id).await;
    assert_eq!(edits["attributes"]["definition"], cost_of_jobs());
    assert_eq!(actions(&edits), ["edit", "copy"]);
    let reads = w.read(w.reader, &id).await;
    assert_eq!(reads["attributes"]["definition"], Value::Null, "{reads}");
    assert_eq!(reads["meta"]["definitionWithheld"], true, "{reads}");
    assert_eq!(actions(&reads), Vec::<String>::new());
    // One who may only open it is not told they could edit it (p11/04 R1).
    assert_eq!(reads["attributes"]["page"].get("editWithheld"), None);
    assert_eq!(edits["attributes"]["page"].get("editWithheld"), None);
    let text = reads["attributes"]["page"].to_string();
    assert!(!text.contains("\"cost\""), "{text}");
    assert_eq!(reads["attributes"]["page"]["datasets"][0]["status"], "ok");

    // An editor who loses sight of the field changes the title, and not the definition.
    let profile: Uuid = sqlx::query_scalar("SELECT profile_id FROM platform_user WHERE tenant_id = $1 AND id = $2")
        .bind(t.uuid())
        .bind(w.reader)
        .fetch_one(&mut w.h.tdb.admin().await)
        .await
        .unwrap();
    let grant = json!({"profileId": profile, "permissionName": "CREATE_REPORTS"});
    let (status, body) = w.h.post(t, t.admin, "profile-system-permissions", grant).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let path = format!("{REPORTS}/{id}");
    let patch = |attributes: Value| Some(json!({"data": {"type": REPORTS, "id": id, "attributes": attributes}}));
    let mut status = StatusCode::FORBIDDEN;
    let mut body = Value::Null;
    for _ in 0..200 {
        (status, body) = w
            .call(
                w.reader,
                None,
                Method::PATCH,
                &path,
                patch(json!({"displayName": "Costs"})),
            )
            .await;
        if status != StatusCode::FORBIDDEN {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, body) = w
        .call(
            w.reader,
            None,
            Method::PATCH,
            &path,
            patch(json!({"definition": count_of_jobs()})),
        )
        .await;
    assert_eq!(
        (status, code(&body)),
        (StatusCode::CONFLICT, "REPORT_USES_HIDDEN_FIELDS"),
        "{body}"
    );
    assert!(!body.to_string().contains("cost"), "{body}");
    assert_eq!(w.read(w.owner, &id).await["attributes"]["definition"], cost_of_jobs());
    assert_eq!(w.read(w.reader, &id).await["attributes"]["page"]["editWithheld"], true);
    // An unsound definition is refused with its problems; one that warns is saved and says so.
    let (status, body) = w
        .call(
            w.owner,
            None,
            Method::PATCH,
            &path,
            patch(json!({"definition": {"schemaVersion": 1, "datasets": [
                {"key": "jobs", "title": "Jobs", "collection": JOBS, "values": [{"key": "count", "fn": "sum"}]}
            ]}})),
        )
        .await;
    assert_eq!(
        (status, code(&body)),
        (StatusCode::UNPROCESSABLE_ENTITY, "REPORT_INVALID"),
        "{body}"
    );
    let mut gone = count_of_jobs();
    gone["datasets"][0]["values"][0] = json!({"key": "gone", "fn": "sum", "field": "gone"});
    let (status, body) = w
        .call(w.owner, None, Method::PATCH, &path, patch(json!({"definition": gone})))
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body["meta"]["warnings"][0]["code"], "REPORT_FIELD_UNAVAILABLE",
        "{body}"
    );
    // One that no longer passes the check is judged for nobody, so only its owner gets it.
    let row = crate::testing::parse_any(&id).unwrap();
    w.h.execute(
        "UPDATE report SET definition = '{\"schemaVersion\": 1, \"datasets\": [{\"key\": \"cost\"}]}' \
         WHERE tenant_id = $1 AND id = $2",
        t.uuid(),
        row,
    )
    .await;
    let reads = w.read(w.reader, &id).await;
    assert_eq!(reads["attributes"]["definition"], Value::Null, "{reads}");
    assert!(w.read(w.owner, &id).await["attributes"]["definition"].is_object());
}

/// R25: nothing of a definition can be learned by asking about it, and no list or include holds one.
#[sqlx::test(migrations = false)]
async fn a_definition_has_no_side_door(pool: PgPoolOptions, connect: PgConnectOptions) {
    let w = World::new(pool, connect).await;
    let id = w.create(w.owner, None, "mine").await;
    let (status, body) = w.share(w.owner, &id, ("user", "users", w.reader), json!({})).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    for user in [w.owner, w.reader] {
        for query in [
            "?filter[definition][like]=cost",
            "?filter[definition][isnull]=true",
            "?sort=definition",
            "/_aggregate?groupBy=definition",
        ] {
            let (status, body) = w
                .call(user, None, Method::GET, &format!("{REPORTS}{query}"), None)
                .await;
            assert!(status.is_client_error(), "{query}: {status} {body}");
        }
        for path in [
            REPORTS.to_owned(),
            format!("{REPORTS}?fields[reports]=name,definition"),
            format!("{SHARES}?include=report"),
        ] {
            let (status, body) = w.call(user, None, Method::GET, &path, None).await;
            assert_eq!(status, StatusCode::OK, "{path}: {body}");
            let text = body.to_string();
            assert!(
                !text.contains("schemaVersion\"") && !text.contains("\"page\":{\"title"),
                "{path}: {text}"
            );
        }
    }
}
