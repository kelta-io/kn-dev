//! Who a report belongs to, who can be named on a share, and what stays out of sight (kn-dev spec
//! p11/02 §B, §C).

use super::super::org_assignments::audited;
use super::*;

const TRANSFERS: &str = "report-transfers";
const GRANTEES: &str = "report-grantees";

impl World {
    /// `report` given `to` someone, by `user`.
    async fn give(
        &self,
        user: Uuid,
        at: Option<Binding>,
        report: &str,
        to: Value,
        attributes: Value,
    ) -> (StatusCode, Value) {
        let mut body = json!({"data": {"type": TRANSFERS, "attributes": attributes, "relationships": {
            "report": {"data": {"type": REPORTS, "id": report}},
        }}});
        match to {
            Value::String(to) if !["workspace", "self"].contains(&to.as_str()) => {
                body["data"]["attributes"]["to"] = json!("user");
                body["data"]["relationships"]["user"] = json!({"data": {"type": "users", "id": to}});
            }
            to => body["data"]["attributes"]["to"] = to,
        }
        self.call(user, at, Method::POST, TRANSFERS, Some(body)).await
    }

    async fn owner_of(&self, report: &str) -> Option<Uuid> {
        sqlx::query_scalar("SELECT owner_id FROM report WHERE tenant_id = $1 AND id = $2")
            .bind(self.h.b.uuid())
            .bind(crate::testing::parse_any(report).unwrap())
            .fetch_one(&mut self.h.tdb.admin().await)
            .await
            .unwrap()
    }

    async fn shares_of(&self, report: &str) -> i64 {
        sqlx::query_scalar("SELECT count(*) FROM report_share WHERE tenant_id = $1 AND report_id = $2")
            .bind(self.h.b.uuid())
            .bind(crate::testing::parse_any(report).unwrap())
            .fetch_one(&mut self.h.tdb.admin().await)
            .await
            .unwrap()
    }
}

/// R6, R12, R13: a share names one grantee, once, and never everyone.
#[sqlx::test(migrations = false)]
async fn share_grantee_shape(pool: PgPoolOptions, connect: PgConnectOptions) {
    let w = World::new(pool, connect).await;
    let t = &w.h.b;
    let mine = w.create(w.owner, None, "mine").await;
    let user = |id: Uuid| json!({"data": {"type": "users", "id": id}});
    let node = |id: Uuid| json!({"data": {"type": "org-nodes", "id": id}});
    let profile = json!({"data": {"type": "profiles", "id": w.readers}});
    let share = |more: Value, attributes: Value| {
        let mut relationships = json!({"report": {"data": {"type": REPORTS, "id": mine}}});
        for (name, linkage) in more.as_object().unwrap() {
            relationships[name] = linkage.clone();
        }
        Some(json!({"data": {"type": SHARES, "attributes": attributes, "relationships": relationships}}))
    };
    let north = Some(w.north[&w.owner]);
    let root = t.uuid();
    let bad = StatusCode::BAD_REQUEST;
    for (case, at, body, expected, says) in [
        ("nobody", None, share(json!({}), json!({})), bad, "reportShareGrantee"),
        (
            "two at once",
            None,
            share(json!({"user": user(w.reader), "profile": profile}), json!({})),
            bad,
            "reportShareGrantee",
        ),
        (
            "below a person",
            None,
            share(json!({"user": user(w.reader)}), json!({"includeBelow": true})),
            bad,
            "reportShareGrantee",
        ),
        (
            "the root",
            None,
            share(json!({"orgNode": node(root)}), json!({})),
            bad,
            "reportShareEveryone",
        ),
        (
            "the root and below",
            None,
            share(json!({"orgNode": node(root)}), json!({"includeBelow": true})),
            bad,
            "reportShareEveryone",
        ),
        (
            "a profile from a node",
            north,
            share(json!({"profile": profile}), json!({})),
            bad,
            "reportShareGrantee",
        ),
        (
            "a node out of reach",
            north,
            share(json!({"orgNode": node(w.tree.south)}), json!({})),
            bad,
            "reportShareGrantee",
        ),
    ] {
        let (status, body) = w.call(w.owner, at, Method::POST, SHARES, body).await;
        assert_eq!((status, code(&body)), (expected, says), "{case}: {body}");
    }
    let one = share(json!({"user": user(w.reader)}), json!({}));
    let (status, body) = w.call(w.owner, north, Method::POST, SHARES, one.clone()).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let (status, body) = w.call(w.owner, None, Method::POST, SHARES, one).await;
    assert_eq!(status, StatusCode::CONFLICT, "one share for each grantee: {body}");
    assert_eq!(w.shares_of(&mine).await, 1);
}

/// R14, R15, R20: every way a report changes hands, what goes with it, and what is said of it.
#[sqlx::test(migrations = false)]
async fn transfer_matrix(pool: PgPoolOptions, connect: PgConnectOptions) {
    let w = World::new(pool, connect).await;
    let t = &w.h.b;
    let mut body = report("mine");
    body["data"]["attributes"]["description"] = json!("a private thought");
    body["data"]["attributes"]["definition"]["datasets"][0]["filter"] = json!({"all": [{"field": "id", "op": "neq", "value": kn_wire_id::encode(kn_wire_id::Prefix::parse("srj").unwrap(), Uuid::now_v7())}]});
    let (status, answer) = w.call(w.owner, None, Method::POST, REPORTS, Some(body)).await;
    assert_eq!(status, StatusCode::CREATED, "{answer}");
    let mine = id_in(&answer);
    for (field, kind, id) in [("user", "users", w.editor), ("profile", "profiles", w.readers)] {
        let (status, body) = w.share(w.owner, &mine, (field, kind, id), json!({})).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
    }
    let theirs = w.create(w.owner, None, "theirs").await;
    let (workspace, own) = (json!("workspace"), json!("self"));
    let (no, unseen, bad) = (StatusCode::FORBIDDEN, StatusCode::NOT_FOUND, StatusCode::BAD_REQUEST);
    // Who may not, and what they learn. The administrator holds PUBLISH and MANAGE, not the report.
    for (who, user, at, report, to, expected) in [
        (
            "an owner who may not publish",
            w.owner,
            None,
            &mine,
            workspace.clone(),
            no,
        ),
        ("an owner to a colleague", w.owner, None, &mine, json!(w.editor), no),
        ("someone it is shared with", w.editor, None, &mine, own.clone(), no),
        ("a stranger", w.editor, None, &theirs, own.clone(), unseen),
        ("a portal user", w.portal, None, &theirs, workspace.clone(), unseen),
        (
            "a manager who does not own it",
            t.admin,
            None,
            &mine,
            workspace.clone(),
            no,
        ),
        ("to someone who may not own", t.admin, None, &mine, json!(w.reader), bad),
        ("to a portal user", t.admin, None, &mine, json!(w.portal), bad),
        ("to nobody known", t.admin, None, &mine, json!(Uuid::now_v7()), bad),
        ("to its owner", t.admin, None, &mine, json!(w.owner), bad),
    ] {
        let (status, body) = w.give(user, at, report, to, json!({})).await;
        assert_eq!(status, expected, "{who}: {body}");
    }
    assert_eq!(w.owner_of(&mine).await, Some(w.owner));

    // A hand-over: the shares stay, but one of the new owner's is gone; the old owner is out.
    let (status, body) = w.give(t.admin, None, &mine, json!(w.editor), json!({})).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(body["data"]["attributes"]["removedShares"], 1, "{body}");
    assert_eq!(body["data"]["attributes"]["warnings"], json!([]), "{body}");
    assert_eq!(w.owner_of(&mine).await, Some(w.editor));
    assert!(w.opens(w.editor, None, "mine", &mine).await);
    assert!(w.opens(w.reader, None, "mine", &mine).await);
    assert!(!w.opens(w.owner, None, "mine", &mine).await);

    // A name the new owner has already: say one that is free, or bring one.
    w.create(t.admin, None, "mine").await;
    let (status, body) = w.give(t.admin, None, &mine, own.clone(), json!({})).await;
    assert_eq!(
        (status, code(&body)),
        (StatusCode::CONFLICT, "REPORT_NAME_TAKEN"),
        "{body}"
    );
    assert_eq!(body["errors"][0]["meta"]["suggestion"], "mine-2", "{body}");
    let (status, body) = w
        .give(t.admin, None, &mine, own.clone(), json!({"name": "mine-2"}))
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(w.owner_of(&mine).await, Some(t.admin));

    // Publishing: a dry run says what the real one will do and does nothing.
    let (status, dry) = w
        .give(t.admin, None, &mine, workspace.clone(), json!({"dryRun": true}))
        .await;
    assert_eq!(status, StatusCode::CREATED, "{dry}");
    let answer = &dry["data"]["attributes"];
    assert_eq!(
        (&answer["removedShares"], &answer["dryRun"]),
        (&json!(1), &json!(true)),
        "{dry}"
    );
    assert_eq!(answer["warnings"][0]["code"], "REPORT_NAMES_A_RECORD", "{dry}");
    assert_eq!(answer["warnings"][0]["label"], "id", "{dry}");
    assert_eq!((w.owner_of(&mine).await, w.shares_of(&mine).await), (Some(t.admin), 1));
    let (status, body) = w.give(t.admin, None, &mine, workspace.clone(), json!({})).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!((w.owner_of(&mine).await, w.shares_of(&mine).await), (None, 0));
    assert!(w.opens(w.owner, None, "mine-2", &mine).await, "it is everyone's now");
    let (status, body) = w.give(t.admin, None, &mine, workspace, json!({})).await;
    assert_eq!(
        (status, code(&body)),
        (StatusCode::CONFLICT, "REPORT_IS_WORKSPACE"),
        "{body}"
    );
    let (status, body) = w.give(t.admin, None, &mine, json!(w.editor), json!({})).await;
    assert_eq!(
        (status, code(&body)),
        (StatusCode::CONFLICT, "REPORT_IS_WORKSPACE"),
        "{body}"
    );
    let (status, body) = w.give(w.owner, None, &mine, own.clone(), json!({})).await;
    assert_eq!(status, no, "{body}");
    // While it was the workspace's, each change of it was a version (R23).
    let path = format!("{REPORTS}/{mine}");
    let titled =
        |title: &str| Some(json!({"data": {"type": REPORTS, "id": mine, "attributes": {"displayName": title}}}));
    let (status, body) = w.call(t.admin, None, Method::PATCH, &path, titled("Shown")).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let past = ["_history", "_history/1", "_diff?fromVersion=1&toVersion=current"].map(|rest| format!("{path}/{rest}"));
    for path in &past {
        let (status, body) = w.call(t.admin, None, Method::GET, path, None).await;
        assert_eq!(status, StatusCode::OK, "{path}: {body}");
        assert!(!body.to_string().contains("schemaVersion"), "{path}: {body}");
    }
    let (status, body) = w.give(t.admin, None, &mine, own, json!({})).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(w.owner_of(&mine).await, Some(t.admin));
    // It is one person's again, and so is what it was.
    let (status, body) = w
        .call(t.admin, None, Method::PATCH, &path, titled("Kept to myself"))
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    for path in &past {
        let (status, body) = w.call(t.admin, None, Method::GET, path, None).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{path}: {body}");
    }
    let (status, body) = w
        .call(t.admin, None, Method::DELETE, &format!("{REPORTS}/{mine}"), None)
        .await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");

    // Their own went without an event; the workspace's does not.
    let ours = w.workspace("ours").await;
    let path = format!("{REPORTS}/{ours}");
    let (status, body) = w.call(t.admin, None, Method::DELETE, &path, None).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");

    // R20: each of these was written down, and none says what was in the report.
    let types = [
        "report.shared",
        "report.unshared",
        "report.published",
        "report.transferred",
        "report.deleted",
    ];
    let events = audited(&w.h, t, &types, 7).await;
    let names: Vec<&str> = events.iter().map(|(name, ..)| name.as_str()).collect();
    let count = |name: &str| names.iter().filter(|found| **found == name).count();
    assert_eq!(count("report.shared"), 2, "{events:?}");
    assert_eq!(count("report.published"), 1, "{events:?}");
    assert_eq!(count("report.transferred"), 3, "{events:?}");
    assert_eq!(count("report.deleted"), 1, "{events:?}");
    for (name, _, details) in &events {
        let text = details.to_string();
        for content in ["mine", "private thought", "schemaVersion", "definition"] {
            assert!(!text.contains(content), "{name}: {text}");
        }
    }
}

/// R16: a colleague still opens what someone who left had shared; the rest of theirs goes.
#[sqlx::test(migrations = false)]
async fn an_owner_leaves(pool: PgPoolOptions, connect: PgConnectOptions) {
    let w = World::new(pool, connect).await;
    let t = &w.h.b;
    let shared = w.create(w.owner, None, "shared").await;
    let private = w.create(w.owner, None, "private").await;
    let other = w.create(w.editor, None, "other").await;
    for (from, report, to) in [
        (w.owner, &shared, ("user", "users", w.reader)),
        (w.editor, &other, ("user", "users", w.owner)),
        (w.editor, &other, ("user", "users", w.reader)),
    ] {
        let (status, body) = w.share(from, report, to, json!({})).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
    }
    w.h.write_user(t, &PLATFORM, Some(w.owner), json!({"status": "INACTIVE"}))
        .await
        .unwrap();
    assert!(w.opens(w.reader, None, "shared", &shared).await);
    let row = crate::testing::parse_any(&private).unwrap();
    let stands = "SELECT count(*) FROM report WHERE tenant_id = $1";
    assert_eq!(w.h.count(stands, t).await, 3, "nothing goes with a deactivation");

    w.h.write_user(t, &PLATFORM, Some(w.owner), json!({"status": "ANONYMIZED"}))
        .await
        .unwrap();
    assert!(w.opens(w.reader, None, "shared", &shared).await);
    assert_eq!(w.read(w.reader, &shared).await["attributes"]["ownerName"], Value::Null);
    let left: Vec<Uuid> = sqlx::query_scalar("SELECT id FROM report WHERE tenant_id = $1")
        .bind(t.uuid())
        .fetch_all(&mut w.h.tdb.admin().await)
        .await
        .unwrap();
    assert!(left.len() == 2 && !left.contains(&row), "{left:?}");
    assert_eq!(w.shares_of(&other).await, 1, "the share that named them is gone");
    assert_eq!(w.shares_of(&shared).await, 1, "the one they gave stays");
}

/// R18: a search finds whom the caller may name where they work, and no one else.
#[sqlx::test(migrations = false)]
async fn grantees_stay_in_the_directory(pool: PgPoolOptions, connect: PgConnectOptions) {
    let w = World::new(pool, connect).await;
    let t = &w.h.b;
    // The outsider works in the south alone.
    let found = async |user: Uuid, at: Option<Binding>, text: &str| {
        let path = format!("{GRANTEES}?filter[q]={text}");
        let (status, body) = w.call(user, at, Method::GET, &path, None).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let mut found: Vec<(String, Uuid)> = Vec::new();
        for row in body["data"].as_array().unwrap() {
            let id = crate::testing::parse_any(row["id"].as_str().unwrap()).unwrap();
            found.push((row["attributes"]["kind"].as_str().unwrap().to_owned(), id));
        }
        found
    };
    let person = |id: Uuid| ("user".to_owned(), id);
    let all = found(w.owner, None, "tenant-b.example").await;
    for user in [w.editor, w.reader, w.portal, w.tree.outsider, t.admin] {
        assert!(all.contains(&person(user)), "{user}: {all:?}");
    }
    assert!(!all.contains(&person(w.owner)), "not the caller");
    let north = found(w.owner, Some(w.north[&w.owner]), "tenant-b.example").await;
    assert!(north.contains(&person(w.reader)), "{north:?}");
    for user in [w.tree.outsider, t.admin] {
        assert!(!north.contains(&person(user)), "{user}: {north:?}");
    }
    // A profile is found at the root alone, a node where it is in reach; the root node never is.
    let profile = ("profile".to_owned(), w.readers);
    assert!(found(w.owner, None, "report%20readers").await.contains(&profile));
    assert_eq!(found(w.owner, Some(w.north[&w.owner]), "report%20readers").await, []);
    let nodes = found(w.owner, None, "south").await;
    assert!(nodes.contains(&("orgNode".to_owned(), w.tree.south)), "{nodes:?}");
    assert_eq!(found(w.owner, Some(w.north[&w.owner]), "south").await, []);
    assert_eq!(found(w.owner, None, "%25%25").await, [], "what is typed is no pattern");
    for (user, query, expected) in [
        (w.reader, "?filter[q]=north", StatusCode::FORBIDDEN),
        (w.owner, "?filter[q]=n", StatusCode::BAD_REQUEST),
        (w.owner, "", StatusCode::BAD_REQUEST),
    ] {
        let (status, body) = w
            .call(user, None, Method::GET, &format!("{GRANTEES}{query}"), None)
            .await;
        assert_eq!(status, expected, "{query}: {body}");
    }
}

/// R45: from a node a person writes their own rows, and nobody else's or the workspace's.
#[sqlx::test(migrations = false)]
async fn a_node_writes_only_owned_rows(pool: PgPoolOptions, connect: PgConnectOptions) {
    let w = World::new(pool, connect).await;
    let t = &w.h.b;
    let north = Some(w.north[&w.owner]);
    let ours = w.workspace("ours").await;
    let mine = w.create(w.owner, north, "mine").await;
    let grant = json!({"profileId": w.h.profile(t, "Report authors").await, "permissionName": "PUBLISH_REPORTS"});
    let (status, body) = w.h.post(t, t.admin, "profile-system-permissions", grant).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let rename = |id: &str| Some(json!({"data": {"type": REPORTS, "id": id, "attributes": {"displayName": "New"}}}));
    let path = |id: &str| format!("{REPORTS}/{id}");
    // The grant arrives: from the root they may now change the workspace's.
    let mut status = StatusCode::FORBIDDEN;
    for _ in 0..200 {
        (status, _) = w.call(w.owner, None, Method::PATCH, &path(&ours), rename(&ours)).await;
        if status != StatusCode::FORBIDDEN {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(status, StatusCode::OK);
    let (status, body) = w.call(w.owner, north, Method::PATCH, &path(&mine), rename(&mine)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    for method in [Method::PATCH, Method::DELETE] {
        let body = (method == Method::PATCH).then(|| rename(&ours)).flatten();
        let (status, body) = w.call(w.owner, north, method, &path(&ours), body).await;
        assert_eq!(
            (status, code(&body)),
            (StatusCode::FORBIDDEN, "ORG_NODE_READ_ONLY"),
            "{body}"
        );
    }
    let (status, body) = w.give(w.owner, north, &mine, json!("workspace"), json!({})).await;
    assert_eq!(
        (status, code(&body)),
        (StatusCode::FORBIDDEN, "ORG_NODE_READ_ONLY"),
        "{body}"
    );
    let folder = json!({"data": {"type": "report-folders", "attributes": {"displayName": "Sales"}}});
    let (status, body) = w
        .call(w.owner, north, Method::POST, "report-folders", Some(folder))
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    let (status, body) = w.call(w.owner, north, Method::DELETE, &path(&mine), None).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
}

/// R3, R9, R23, K4: the workspace's reports are configuration and one person's are not; no route of
/// core tells an administrator what is in a private one.
#[sqlx::test(migrations = false)]
async fn owned_reports_have_no_side_door(pool: PgPoolOptions, connect: PgConnectOptions) {
    let w = World::new(pool, connect).await;
    let t = &w.h.b;
    w.workspace("ours").await;
    let mut body = report("zebra-crossing");
    body["data"]["attributes"]["description"] = json!("zebra-crossing");
    body["data"]["attributes"]["definition"]["datasets"][0]["title"] = json!("zebra-crossing");
    let (status, answer) = w.call(w.owner, None, Method::POST, REPORTS, Some(body)).await;
    assert_eq!(status, StatusCode::CREATED, "{answer}");
    let id = id_in(&answer);
    let bare = crate::testing::parse_any(&id).unwrap().to_string();
    let (status, items) =
        w.h.get(
            &format!("/{}/api/admin/config/types/{REPORTS}/items", t.slug),
            t,
            t.admin,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{items}");
    assert!(items.to_string().contains("ours"), "{items}");
    let export = json!({"data": {"type": "config-exports", "attributes": {}}});
    let (status, tree) = w
        .call(t.admin, None, Method::POST, "admin/config/exports", Some(export))
        .await;
    assert!(status.is_success(), "{tree}");
    let text = tree.to_string();
    assert!(text.contains("ours") && !text.contains("zebra-crossing"), "{text}");
    assert!(!text.contains("ownerId"), "an export names no person");

    // Every GET of core, with this report wherever a path takes a name.
    let mut asked = 0;
    for route in crate::routes::route_table() {
        let route = route.to_string();
        let Some(path) = route.strip_prefix("GET /{slug}") else {
            continue;
        };
        if path.contains("{*") {
            continue;
        }
        for name in [id.as_str(), bare.as_str(), "zebra-crossing"] {
            let mut path = path.replace("{collection}", REPORTS).replace("{type}", REPORTS);
            while let (Some(from), Some(to)) = (path.find('{'), path.find('}')) {
                path.replace_range(from..=to, name);
            }
            let path = format!("/{}{path}", t.slug);
            let (status, body) = w.h.get(&path, t, t.admin).await;
            asked += 1;
            // An answer may repeat the name it was asked for; it may not know the title.
            let text = body.to_string().replace(&path, "");
            let knows = status == StatusCode::OK && text.contains("zebra-crossing");
            // The administrators' list says that it exists (R17), and its name alone.
            let listed = path.ends_with("/admin/report-registrations");
            assert!(!knows || listed, "{path}: {text}");
            assert!(!listed || !text.contains("schemaVersion"), "{path}: {text}");
        }
    }
    assert!(asked > 300, "{asked}");
    let search = format!("/{}/api/_search?q=zebra", t.slug);
    let (_, body) = w.h.get(&search, t, t.admin).await;
    assert!(!body["data"].to_string().contains("zebra"), "{body}");
}

/// R21: what each seeded profile may do with reports.
#[sqlx::test(migrations = false)]
async fn seeded_profiles(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let held: Vec<(String, String)> = sqlx::query_as(
        "SELECT p.name, s.permission_name FROM profile p JOIN profile_system_permission s \
         ON s.tenant_id = p.tenant_id AND s.profile_id = p.id \
         WHERE p.tenant_id = $1 AND s.permission_name LIKE '%\\_REPORTS' ORDER BY 1, 2",
    )
    .bind(h.b.uuid())
    .fetch_all(&mut h.tdb.admin().await)
    .await
    .unwrap();
    let mut by_profile: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for (profile, permission) in &held {
        by_profile.entry(profile).or_default().push(permission);
    }
    insta::assert_debug_snapshot!(by_profile);
}
