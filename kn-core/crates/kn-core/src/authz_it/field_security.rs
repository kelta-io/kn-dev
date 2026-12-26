//! Spec p2/24's native fixtures over the running core: a real profile with real grants, through
//! the bundle and the record routes. Each test names the rule of the contract's §10 it holds.

use std::collections::BTreeMap;

use super::*;

const COLLECTION: &str = "notes";
const CALLER: &str = "caller@b.example.com";
const PROFILE: &str = "Field caller";

struct World {
    h: Harness,
    user: Uuid,
    profile: String,
    fields: BTreeMap<String, Uuid>,
    record: String,
}

impl World {
    /// A `notes` collection, a profile with `crud` on it, and one record the admin wrote.
    async fn new(pool: PgPoolOptions, connect: PgConnectOptions, crud: Value) -> Self {
        Self::with_fields(pool, connect, crud, &[]).await
    }

    /// [`Self::new`] with `extra` fields on the collection.
    async fn with_fields(pool: PgPoolOptions, connect: PgConnectOptions, crud: Value, extra: &[Value]) -> Self {
        let h = Harness::new(pool, connect).await;
        let admin = h.b.admin;
        let mut fields = vec![
            json!({"name": "title", "type": "STRING"}),
            json!({"name": "hidden", "type": "STRING"}),
            json!({"name": "fixed", "type": "STRING"}),
        ];
        fields.extend_from_slice(extra);
        let fields = Value::Array(fields);
        let path = definitions_path(&h.b, None);
        let (status, body) = h
            .call(
                Method::POST,
                &path,
                &h.b,
                Some(admin),
                Some(definition(COLLECTION, fields)),
            )
            .await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        let collection = h.collection_id(&h.b, COLLECTION).await;
        let (status, body) = h.post(&h.b, admin, "profiles", json!({"name": PROFILE})).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        let profile = resource_id(&body);
        let grant = json!({"profileId": profile, "permissionName": "API_ACCESS"});
        let (status, body) = h.post(&h.b, admin, "profile-system-permissions", grant).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        let mut object = crud;
        object["profileId"] = json!(profile);
        object["collectionId"] = json!(collection);
        let (status, body) = h.post(&h.b, admin, "profile-object-permissions", object).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        let user = h.user(&h.b, CALLER, PROFILE).await;
        let mut sql = h.tdb.admin().await;
        let rows: Vec<(Uuid, String)> = sqlx::query_as("SELECT id, name FROM field WHERE collection_id = $1")
            .bind(collection)
            .fetch_all(&mut sql)
            .await
            .unwrap();
        let fields = rows.into_iter().map(|(id, name)| (name, id)).collect();
        let seed = json!({"title": "control", "hidden": "private-control", "fixed": "fixed-control"});
        let (status, body) = h.post(&h.b, admin, COLLECTION, seed).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        let record = resource_id(&body);
        Self {
            h,
            user,
            profile,
            fields,
            record,
        }
    }

    /// Grants `visibility` on `field` and waits until the caller's report shows it.
    async fn grant(&self, field: &str, visibility: &str) {
        let grant = json!({"profileId": self.profile, "fieldId": self.fields[field], "visibility": visibility});
        let (status, body) = self
            .h
            .post(&self.h.b, self.h.b.admin, "profile-field-permissions", grant)
            .await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        let path = format!("/{}/api/me/permissions", self.h.b.slug);
        for _ in 0..100 {
            let (status, body) = self.h.get(&path, &self.h.b, self.user).await;
            let shown = body["data"]["attributes"]["fieldPermissions"][COLLECTION][field].as_str();
            if status == StatusCode::OK && shown == Some(visibility) {
                return;
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
        panic!("{field} never reached {visibility}");
    }

    /// Grants `permission` to the caller's profile.
    async fn system(&self, permission: &str) {
        let grant = json!({"profileId": self.profile, "permissionName": permission});
        let (status, body) = self
            .h
            .post(&self.h.b, self.h.b.admin, "profile-system-permissions", grant)
            .await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
    }

    async fn read(&self, query: &str) -> (StatusCode, Value) {
        let path = api_path(&self.h.b, &format!("{COLLECTION}{query}"));
        self.h.get(&path, &self.h.b, self.user).await
    }

    /// Send the exact public path and JSON body without the harness's legacy UUID rewriting.
    async fn raw(&self, user: Uuid, method: Method, rest: &str, body: Option<Value>) -> (StatusCode, Value) {
        let path = api_path(&self.h.b, rest);
        let assertion = self
            .h
            .running
            .assertion(self.h.b.uuid(), Some(user), method.as_str(), &path);
        let mut request = self
            .h
            .http
            .request(method, self.h.running.url(&path))
            .header(kn_service::assertion::HEADER, assertion);
        if let Some(body) = body {
            request = request
                .header("content-type", "application/vnd.api+json")
                .body(body.to_string());
        }
        let response = request.send().await.unwrap();
        let status = response.status();
        let bytes = response.bytes().await.unwrap();
        (status, serde_json::from_slice(&bytes).unwrap_or(Value::Null))
    }

    /// History rows and outbox rows of the tenant, what a refused write must not move.
    async fn trail(&self) -> (i64, i64) {
        (
            self.h
                .count("SELECT count(*) FROM record_version WHERE tenant_id = $1", &self.h.b)
                .await,
            self.h
                .count("SELECT count(*) FROM outbox WHERE tenant_id = $1", &self.h.b)
                .await,
        )
    }
}

fn all() -> Value {
    json!({"canCreate": true, "canRead": true, "canEdit": true, "canDelete": true})
}

/// R1, R2: a hidden field is projected out of every read, and naming it refuses the query.
#[sqlx::test(migrations = false)]
async fn a_hidden_field_leaves_reads_and_refuses_queries(pool: PgPoolOptions, connect: PgConnectOptions) {
    let w = World::new(pool, connect, all()).await;
    w.grant("hidden", "HIDDEN").await;
    let (status, body) = w.read(&format!("/{}", w.record)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(body["data"]["attributes"].get("hidden").is_none(), "{body}");
    assert_eq!(body["data"]["attributes"]["fixed"], "fixed-control");
    assert!(!body.to_string().contains("private-control"), "{body}");

    let (status, body) = w.read("").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(!body.to_string().contains("private-control"), "{body}");

    // A1: a match and a miss answer the same bytes.
    let (match_status, matched) = w.read("?filter[hidden][eq]=private-control").await;
    let (miss_status, missed) = w.read("?filter[hidden][eq]=nothing").await;
    assert_eq!(
        (match_status, miss_status),
        (StatusCode::FORBIDDEN, StatusCode::FORBIDDEN)
    );
    assert_eq!(matched["errors"][0]["detail"], missed["errors"][0]["detail"]);
    assert_eq!(matched["errors"][0]["source"], missed["errors"][0]["source"]);

    // A2: a bad operator on a hidden field is the refusal, not a type error.
    let (status, _) = w.read("?filter[hidden][nope]=1").await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, _) = w.read("?sort=hidden").await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    // `fields[...]` intersects.
    let (status, body) = w.read(&format!("?fields[{COLLECTION}]=title,hidden")).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(!body.to_string().contains("private-control"), "{body}");
}

/// A16, D3 and P10/09 R21: canonical wire IDs must identify the same rows in the
/// field-definition write guard as in the engine. Hidden definition rows remain 404 on reads,
/// 403 on writes, and visible definitions can be edited without granting access to hidden keys.
#[sqlx::test(migrations = false)]
async fn wire_ids_keep_hidden_definition_writes_forbidden(pool: PgPoolOptions, connect: PgConnectOptions) {
    let w = World::with_fields(
        pool,
        connect,
        all(),
        &[
            json!({"name":"choice", "type":"PICKLIST", "picklist":{"values":[{"value":"x"}]}}),
            json!({"name":"starts", "type":"DATE"}),
            json!({"name":"ends", "type":"DATE"}),
        ],
    )
    .await;
    let admin = w.h.b.admin;
    let prefixes = w.h.registry.prefixes();
    let field_id = |name: &str| prefixes.wire("fields", &w.fields[name].to_string());
    let hidden = field_id("hidden");
    let visible = field_id("title");
    let choice = field_id("choice");
    let collection = w.h.collection_id(&w.h.b, COLLECTION).await;
    let collection_wire = prefixes.wire("collections", &collection.to_string());
    let patch = |kind: &str, id: &str, attributes: Value| json!({"data":{"type":kind,"id":id,"attributes":attributes}});
    w.system("CUSTOMIZE_APPLICATION").await;
    w.system("VIEW_SETUP").await;
    w.grant("hidden", "HIDDEN").await;

    // Access denial precedes path decoding; a profile without object access learns no id shape.
    let (status, denied) = w
        .raw(
            w.user,
            Method::PATCH,
            "fields/invalid",
            Some(patch("fields", "invalid", json!({"description":"x"}))),
        )
        .await;
    assert_eq!(
        (status, code(&denied)),
        (StatusCode::FORBIDDEN, "FORBIDDEN"),
        "{denied}"
    );
    for (name, access) in [
        (
            "fields",
            json!({"canRead":true,"canCreate":true,"canEdit":true,"canDelete":true}),
        ),
        ("collections", json!({"canRead":true,"canEdit":true})),
        ("field-types", json!({"canRead":true})),
    ] {
        let target = w.h.collection_id(&w.h.b, name).await;
        let mut access = access;
        access["profileId"] = json!(w.profile);
        access["collectionId"] = json!(target);
        let (status, body) = w.h.post(&w.h.b, admin, "profile-object-permissions", access).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
    }
    let (status, before) = w.raw(admin, Method::GET, &format!("fields/{hidden}"), None).await;
    assert_eq!(status, StatusCode::OK, "{before}");
    for path in [format!("fields/{hidden}"), format!("fields/{hidden}/_history")] {
        let (status, body) = w.raw(w.user, Method::GET, &path, None).await;
        assert_eq!((status, code(&body)), (StatusCode::NOT_FOUND, "NOT_FOUND"), "{body}");
    }
    let (status, body) = w
        .raw(
            w.user,
            Method::PATCH,
            &format!("fields/{hidden}"),
            Some(patch("fields", &hidden, json!({"uniqueConstraint":true}))),
        )
        .await;
    assert_eq!((status, code(&body)), (StatusCode::FORBIDDEN, "FORBIDDEN"), "{body}");
    let (status, body) = w
        .raw(
            w.user,
            Method::DELETE,
            &format!("fields/{hidden}?confirmDestructive=true"),
            None,
        )
        .await;
    assert_eq!((status, code(&body)), (StatusCode::FORBIDDEN, "FORBIDDEN"), "{body}");

    // The resolved owner identity is needed for both fld_ updates and col_ key declarations.
    for key in ["private-control", "no-such-option"] {
        let attrs =
            json!({"picklist":{"values":[{"value":"x"}],"dependency":{"field":"hidden","mapping":{(key):["x"]}}}});
        let (status, body) = w
            .raw(
                w.user,
                Method::PATCH,
                &format!("fields/{choice}"),
                Some(patch("fields", &choice, attrs)),
            )
            .await;
        assert_eq!((status, code(&body)), (StatusCode::FORBIDDEN, "FORBIDDEN"), "{body}");
    }
    let (status, body) = w
        .raw(
            w.user,
            Method::PATCH,
            &format!("fields/{visible}"),
            Some(patch(
                "fields",
                &visible,
                json!({"applicableWhen":"hidden == 'private-control'"}),
            )),
        )
        .await;
    assert_eq!((status, code(&body)), (StatusCode::FORBIDDEN, "FORBIDDEN"), "{body}");
    for attrs in [
        json!({"uniqueConstraints":[{"fields":["title","hidden"]}]}),
        json!({"rangeKeys":[{"key":["hidden"],"from":"starts","to":"ends"}]}),
    ] {
        let (status, body) = w
            .raw(
                w.user,
                Method::PATCH,
                &format!("collections/{collection_wire}"),
                Some(patch("collections", &collection_wire, attrs)),
            )
            .await;
        assert_eq!((status, code(&body)), (StatusCode::FORBIDDEN, "FORBIDDEN"), "{body}");
    }
    let mut display = patch("collections", &collection_wire, json!({}));
    display["data"]["relationships"] = json!({"displayFieldId":{"data":{"type":"fields","id":hidden}}});
    let (status, body) = w
        .raw(
            w.user,
            Method::PATCH,
            &format!("collections/{collection_wire}"),
            Some(display),
        )
        .await;
    assert_eq!((status, code(&body)), (StatusCode::FORBIDDEN, "FORBIDDEN"), "{body}");

    // Malformed, wrong-prefix, bare and valid unknown field paths keep the engine's ordinary
    // not-found response and exact ID diagnostics. None can probe the hidden row.
    for (raw, reason) in [
        ("invalid".to_owned(), Some("malformed")),
        (
            prefixes.wire("collections", &w.fields["hidden"].to_string()),
            Some("wrongIdPrefix"),
        ),
        (w.fields["hidden"].to_string(), Some("bareUuid")),
        (prefixes.wire("fields", &Uuid::now_v7().to_string()), None),
    ] {
        let (status, body) = w
            .raw(
                w.user,
                Method::PATCH,
                &format!("fields/{raw}"),
                Some(patch("fields", &raw, json!({"description":"x"}))),
            )
            .await;
        assert_eq!((status, code(&body)), (StatusCode::NOT_FOUND, "NOT_FOUND"), "{body}");
        if let Some(reason) = reason {
            assert_eq!(body["errors"][0]["meta"]["reason"], reason);
            assert_eq!(body["errors"][0]["meta"]["expectedPrefix"], "fld");
        } else {
            assert!(body["errors"][0]["meta"].get("reason").is_none(), "{body}");
        }
    }
    let (status, after) = w.raw(admin, Method::GET, &format!("fields/{hidden}"), None).await;
    assert_eq!(status, StatusCode::OK, "{after}");
    assert_eq!(
        after["data"], before["data"],
        "all refused writes leave the hidden definition unchanged"
    );
    let (status, body) = w
        .raw(
            w.user,
            Method::PATCH,
            &format!("fields/{visible}"),
            Some(patch(
                "fields",
                &visible,
                json!({"description":"a customizer may edit this"}),
            )),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["data"]["id"], visible);
    assert_eq!(body["data"]["attributes"]["description"], "a customizer may edit this");
}

/// Q1: a write naming a restricted field is refused whole, with one pointer per restricted name.
/// N6: a refused write leaves no history and no event.
#[sqlx::test(migrations = false)]
async fn a_refused_write_moves_nothing(pool: PgPoolOptions, connect: PgConnectOptions) {
    let w = World::new(pool, connect, all()).await;
    w.grant("hidden", "HIDDEN").await;
    w.grant("fixed", "READ_ONLY").await;
    let before = w.trail().await;
    let sent = json!({"title": "changed", "hidden": "x", "fixed": "y"});
    let (status, body) = w.h.patch(&w.h.b, w.user, COLLECTION, &w.record, sent.clone()).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    let pointers: Vec<&str> = body["errors"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|e| e["source"]["pointer"].as_str())
        .collect();
    assert_eq!(pointers, ["/data/attributes/fixed", "/data/attributes/hidden"]);
    let (status, body) = w.h.post(&w.h.b, w.user, COLLECTION, sent).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(w.trail().await, before, "a refused write moves nothing");

    let (status, body) =
        w.h.patch(&w.h.b, w.user, COLLECTION, &w.record, json!({"title": "changed"}))
            .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(!body.to_string().contains("private-control"), "R11: {body}");
}

/// A write response is a read: a caller without READ gets a receipt, never the row.
#[sqlx::test(migrations = false)]
async fn a_write_only_caller_gets_a_receipt(pool: PgPoolOptions, connect: PgConnectOptions) {
    let w = World::new(pool, connect, json!({"canCreate": true, "canEdit": true})).await;
    let (status, body) = w.h.post(&w.h.b, w.user, COLLECTION, json!({"title": "mine"})).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert!(
        body["data"].get("attributes").is_none_or(|a| a.get("title").is_none()),
        "{body}"
    );
    assert!(body["data"]["id"].is_string());
}

/// R12: no `ETag` for a caller who cannot read `updatedAt`, and `If-Match` is refused at its header.
#[sqlx::test(migrations = false)]
async fn a_hidden_updated_at_takes_the_tag_away(pool: PgPoolOptions, connect: PgConnectOptions) {
    let w = World::new(pool, connect, all()).await;
    let path = api_path(&w.h.b, &format!("{COLLECTION}/{}", w.record));
    let response = w.h.send(Method::GET, &path, &w.h.b, Some(w.user), None).await;
    let tag = response.headers()["etag"].clone();
    w.grant("updatedAt", "HIDDEN").await;
    let response = w.h.send(Method::GET, &path, &w.h.b, Some(w.user), None).await;
    assert!(!response.headers().contains_key("etag"));
    let assertion = w.h.running.assertion(w.h.b.uuid(), Some(w.user), "PATCH", &path);
    let mut body = create_body(COLLECTION, json!({"title": "x"}));
    body["data"]["id"] = json!(w.record);
    let response =
        w.h.http
            .patch(w.h.running.url(&path))
            .header(kn_service::assertion::HEADER, assertion)
            .header("content-type", "application/vnd.api+json")
            .header("if-match", tag)
            .body(body.to_string())
            .send()
            .await
            .unwrap();
    let (status, body) = read(response).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(body["errors"][0]["source"]["header"], "If-Match", "{body}");
}

/// N7: a grant follows the field's UUID; a recreated name is a new field with no grant.
#[sqlx::test(migrations = false)]
async fn a_grant_follows_the_field_identity(pool: PgPoolOptions, connect: PgConnectOptions) {
    let w = World::new(pool, connect, all()).await;
    w.grant("hidden", "HIDDEN").await;
    let id = w.fields["hidden"].to_string();
    let (status, body) =
        w.h.delete(&w.h.b, w.h.b.admin, "fields", &format!("{id}?confirmDestructive=true"))
            .await;
    assert!(status.is_success(), "{body}");
    let grants =
        w.h.count(
            "SELECT count(*) FROM profile_field_permission WHERE tenant_id = $1",
            &w.h.b,
        )
        .await;
    assert_eq!(grants, 0, "the grant left with its field");
}

/// N14: a computed root is hidden with its closure, even through a branch that never runs.
#[sqlx::test(migrations = false)]
async fn a_lazy_branch_still_suppresses_the_root(pool: PgPoolOptions, connect: PgConnectOptions) {
    let amount = json!({"name": "amount", "type": "INTEGER"});
    let formula = json!({"name": "calc", "type": "FORMULA",
        "formula": {"expression": "IF(1 > 2, amount, 3)", "returnType": "NUMBER"}});
    let w = World::with_fields(pool, connect, all(), &[amount, formula]).await;
    let (_, shown) = w.read(&format!("/{}", w.record)).await;
    assert!(shown["data"]["attributes"].get("calc").is_some(), "{shown}");
    w.grant("amount", "HIDDEN").await;
    let (status, body) = w.read(&format!("/{}", w.record)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(body["data"]["attributes"].get("calc").is_none(), "{body}");
}

/// N13: what rides with a field follows it on read and on write. A money value is one member
/// holding its currency (kn-dev spec p10/03 R31), so hiding the field hides the currency too.
#[sqlx::test(migrations = false)]
async fn a_companion_follows_its_parent(pool: PgPoolOptions, connect: PgConnectOptions) {
    let price = json!({"name": "price", "type": "MONEY"});
    let w = World::with_fields(pool, connect, all(), &[price]).await;
    let sent = json!({"price": {"amount": "5.00", "currency": "EUR"}});
    let (status, body) =
        w.h.patch(&w.h.b, w.h.b.admin, COLLECTION, &w.record, sent.clone())
            .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    w.grant("price", "HIDDEN").await;
    let (status, body) = w.read(&format!("/{}", w.record)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(!body.to_string().contains("EUR"), "{body}");
    let (status, _) = w.read("?sort=price").await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, body) = w.h.patch(&w.h.b, w.user, COLLECTION, &w.record, sent).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
}

/// N3, N15: the fence refuses a write whose bundle is no longer the tenant's revision.
#[sqlx::test(migrations = false)]
async fn a_stale_stamp_is_refused_at_the_fence(pool: PgPoolOptions, connect: PgConnectOptions) {
    let w = World::new(pool, connect, all()).await;
    let scope = w.h.scope(&w.h.b).await;
    let mut tx =
        w.h.db
            .begin_tenant(&scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    let head: i64 = sqlx::query_scalar("SELECT revision FROM authz_revision WHERE tenant_id = $1")
        .bind(w.h.b.uuid())
        .fetch_one(tx.conn())
        .await
        .unwrap();
    let stamp = |generation: i64| core_model::AuthorizationVersion {
        follower_epoch: 1,
        generation: u64::try_from(generation).unwrap(),
        input_hash: [0; 32],
    };
    assert!(core_authz::runtime::write_fence(&mut tx, stamp(head)).await.is_ok());
    assert!(
        core_authz::runtime::write_fence(&mut tx, stamp(head - 1))
            .await
            .is_err()
    );
    tx.rollback().await.unwrap();
}

/// N19: a caller without READ cannot tell users apart by the refusal: the hooks read `userType`,
/// so its user updates are closed before any row is read.
#[sqlx::test(migrations = false)]
async fn a_caller_without_read_cannot_tell_user_types_apart(pool: PgPoolOptions, connect: PgConnectOptions) {
    let w = World::new(pool, connect, all()).await;
    w.system("MANAGE_USERS").await;
    let service = w.h.user(&w.h.b, "service@b.example.com", PROFILE).await;
    let other = w.h.user(&w.h.b, "other@b.example.com", PROFILE).await;
    w.h.execute(
        "UPDATE platform_user SET user_type = 'PORTAL' WHERE id = $1 AND id <> $2",
        service,
        other,
    )
    .await;
    let users = w.h.collection_id(&w.h.b, "users").await;
    let status_field: Uuid = {
        let mut sql = w.h.tdb.admin().await;
        sqlx::query_scalar("SELECT id FROM field WHERE collection_id = $1 AND name = 'userType'")
            .bind(users)
            .fetch_one(&mut sql)
            .await
            .unwrap()
    };
    let grant = json!({"profileId": w.profile, "fieldId": status_field, "visibility": "HIDDEN"});
    let (status, body) = w.h.post(&w.h.b, w.h.b.admin, "profile-field-permissions", grant).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let refusal = |id: Uuid| {
        let w = &w;
        async move {
            for _ in 0..100 {
                let sent = json!({"firstName": "x"});
                let (status, body) = w.h.patch(&w.h.b, w.user, "users", &id.to_string(), sent).await;
                if status == StatusCode::FORBIDDEN {
                    return (status, body["errors"][0]["detail"].clone());
                }
                tokio::time::sleep(std::time::Duration::from_millis(50)).await;
            }
            panic!("the closure never reached the caller");
        }
    };
    assert_eq!(refusal(service).await, refusal(other).await);
}

/// N20: `HIDDEN` on a copied field takes the permission at once, read in the transaction, with no
/// wait for the relay.
#[sqlx::test(migrations = false)]
async fn hiding_a_copied_field_strips_the_permission_at_once(pool: PgPoolOptions, connect: PgConnectOptions) {
    let w = World::new(pool, connect, all()).await;
    w.system("VIEW_SETUP").await;
    let mut sql = w.h.tdb.admin().await;
    sqlx::query("UPDATE permission SET copies = $2 WHERE tenant_id = $1 AND name = 'VIEW_SETUP'")
        .bind(w.h.b.uuid())
        .bind(json!([format!("{COLLECTION}.hidden")]))
        .execute(&mut sql)
        .await
        .unwrap();
    let held = || async {
        let scope = w.h.scope(&w.h.b).await;
        let mut tx =
            w.h.db
                .begin_tenant(&scope, kn_db::NodeBinding::root("test"))
                .await
                .unwrap();
        let principal = core_authz::principal::read(&mut tx, w.user, false)
            .await
            .unwrap()
            .unwrap();
        tx.rollback().await.unwrap();
        principal.system_permissions.get("VIEW_SETUP").copied().unwrap_or(false)
    };
    assert!(held().await, "held while the field is readable");
    let grant = json!({"profileId": w.profile, "fieldId": w.fields["hidden"], "visibility": "HIDDEN"});
    let (status, body) = w.h.post(&w.h.b, w.h.b.admin, "profile-field-permissions", grant).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert!(!held().await, "lost with the grant's commit");
}

/// N9: a cascade clears a reference hidden from the caller when the caller may edit the child, and
/// the delete answers as the caller; without the child edit the object check refuses as before.
#[sqlx::test(migrations = false)]
async fn a_cascade_clears_a_hidden_reference(pool: PgPoolOptions, connect: PgConnectOptions) {
    let w = World::new(pool, connect, all()).await;
    let admin = w.h.b.admin;
    let path = definitions_path(&w.h.b, None);
    let items = definition(
        "items",
        json!([
            {"name": "title", "type": "STRING"},
            {"name": "note", "type": "LOOKUP", "reference": {"collection": COLLECTION}},
        ]),
    );
    let (status, body) = w.h.call(Method::POST, &path, &w.h.b, Some(admin), Some(items)).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let items = w.h.collection_id(&w.h.b, "items").await;
    let object = json!({"profileId": w.profile, "collectionId": items, "canRead": true, "canEdit": true});
    let (status, body) = w.h.post(&w.h.b, admin, "profile-object-permissions", object).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let note: Uuid = {
        let mut sql = w.h.tdb.admin().await;
        sqlx::query_scalar("SELECT id FROM field WHERE collection_id = $1 AND name = 'note'")
            .bind(items)
            .fetch_one(&mut sql)
            .await
            .unwrap()
    };
    let grant = json!({"profileId": w.profile, "fieldId": note, "visibility": "HIDDEN"});
    let (status, body) = w.h.post(&w.h.b, admin, "profile-field-permissions", grant).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let mut child = create_body("items", json!({"title": "child"}));
    child["data"]["relationships"] = json!({"note": {"data": {"type": COLLECTION, "id": w.record}}});
    let (status, body) =
        w.h.call(
            Method::POST,
            &api_path(&w.h.b, "items"),
            &w.h.b,
            Some(admin),
            Some(child),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let child = resource_id(&body);
    let path = api_path(&w.h.b, &format!("items/{child}"));
    for _ in 0..100 {
        let (_, body) = w.h.get(&path, &w.h.b, w.user).await;
        if body["data"]["relationships"].get("note").is_none() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    let (status, body) = w.h.delete(&w.h.b, w.user, COLLECTION, &w.record).await;
    assert!(status.is_success(), "{body}");
    let (status, body) = w.h.get(&path, &w.h.b, admin).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(body["data"]["relationships"]["note"]["data"].is_null(), "{body}");
}

/// D3 and p2/20: a caller outside the governance tier, who holds the export's permissions, is
/// refused an export while a definition is removed from its view.
#[sqlx::test(migrations = false)]
async fn an_export_is_refused_while_a_definition_is_withheld(pool: PgPoolOptions, connect: PgConnectOptions) {
    let w = World::new(pool, connect, all()).await;
    for permission in ["VIEW_SETUP", "CUSTOMIZE_APPLICATION"] {
        w.system(permission).await;
    }
    w.grant("hidden", "HIDDEN").await;
    let path = format!("/{}/api/admin/config/exports", w.h.b.slug);
    let request = json!({"data": {"type": "config-exports", "attributes": {}}});
    let (status, body) = w.h.call(Method::POST, &path, &w.h.b, Some(w.user), Some(request)).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert!(!body.to_string().contains("private-control"), "{body}");
}

/// The second core of a two-replica rule, on the same database and NATS server.
async fn replica(h: &Harness) -> Running {
    let nats = kn_nats::Nats::connect(
        &h._server.config(),
        "field-second-core",
        kn_nats::NatsOptions::default(),
    )
    .unwrap();
    nats.wait_connected(Duration::from_secs(10)).await.unwrap();
    let second = Running::start(h.db.clone(), nats).await;
    second.wait_ready().await;
    second
}

impl World {
    /// `field`'s grant, written and bumped but not committed: the writer holds the revision row.
    async fn staged(&self, field: &str, visibility: &str) -> (kn_db::TenantTx<'_>, kn_outbox::PendingReceipt) {
        let scope = self.h.scope(&self.h.b).await;
        let mut writer = self
            .h
            .db
            .begin_tenant(&scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
        writer.security_metadata_exclusive(self.h.b.id).await.unwrap();
        sqlx::query(
            "INSERT INTO profile_field_permission \
             (id, tenant_id, profile_id, field_id, visibility, created_at, updated_at) \
             VALUES (gen_random_uuid(), $1, $2, $3, $4, now(), now())",
        )
        .bind(self.h.b.uuid())
        .bind(crate::testing::parse_any(&self.profile).unwrap())
        .bind(self.fields[field])
        .bind(visibility)
        .execute(writer.conn())
        .await
        .unwrap();
        let pending = self.bump(&mut writer, "profile-field-permissions").await;
        (writer, pending)
    }

    async fn bump(&self, writer: &mut kn_db::TenantTx<'_>, input: &str) -> kn_outbox::PendingReceipt {
        core_events::authz::changed(&self.h.emitter, writer, &kn_nats::EventContext::default(), input)
            .await
            .unwrap()
            .unwrap()
    }

    /// What the admin reads of the record, for a refused write's nothing-moved check.
    async fn stored(&self, field: &str) -> Value {
        let path = api_path(&self.h.b, &format!("{COLLECTION}/{}", self.record));
        let (status, body) = self.h.get(&path, &self.h.b, self.h.b.admin).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        body["data"]["attributes"][field].clone()
    }

    /// The caller's write of `field`, retried while the answer is the retryable `503`.
    async fn write_settled(&self, field: &str) -> (StatusCode, Value) {
        for _ in 0..100 {
            let answer = self.write(field).await;
            if answer.0 != StatusCode::SERVICE_UNAVAILABLE {
                return answer;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!("{field}: the write never settled");
    }

    async fn write(&self, field: &str) -> (StatusCode, Value) {
        self.h
            .patch(&self.h.b, self.user, COLLECTION, &self.record, json!({field: "moved"}))
            .await
    }

    /// The caller's read of the seed record on `running`.
    async fn read_on(&self, running: &Running) -> (StatusCode, Value) {
        let path = api_path(&self.h.b, &format!("{COLLECTION}/{}", self.record));
        let path = crate::testing::wire_path(self.h.registry.prefixes(), &path);
        let assertion = running.assertion(self.h.b.uuid(), Some(self.user), "GET", &path);
        let response = self
            .h
            .http
            .get(running.url(&path))
            .header(kn_service::assertion::HEADER, assertion)
            .send()
            .await
            .unwrap();
        read(response).await
    }

    async fn head(&self) -> i64 {
        self.h
            .count("SELECT revision FROM authz_revision WHERE tenant_id = $1", &self.h.b)
            .await
    }

    async fn outbox(&self) -> i64 {
        self.h
            .count("SELECT count(*) FROM outbox WHERE tenant_id = $1", &self.h.b)
            .await
    }
}

/// How long a racing request gets to reach the lock the test holds.
const REACH: Duration = Duration::from_millis(500);

/// N1: the head and its outbox row move in one transaction, or neither moves.
#[sqlx::test(migrations = false)]
async fn a_grant_moves_the_head_and_the_outbox_together(pool: PgPoolOptions, connect: PgConnectOptions) {
    let w = World::new(pool, connect, all()).await;
    // Hold the relay before counting: it may still be publishing (and deleting) the setup's
    // rows, which would move the count under the test.
    let mut relay = w.h.db.begin_platform("test: hold the relay").await.unwrap();
    sqlx::query("SELECT partition FROM outbox_partition ORDER BY partition FOR UPDATE")
        .execute(relay.conn())
        .await
        .unwrap();
    let (head, outbox) = (w.head().await, w.outbox().await);
    let (writer, _pending) = w.staged("hidden", "HIDDEN").await;
    writer.rollback().await.unwrap();
    assert_eq!(
        (w.head().await, w.outbox().await),
        (head, outbox),
        "a rollback moves neither"
    );
    let (writer, pending) = w.staged("hidden", "HIDDEN").await;
    w.h.emitter.outbox().commit(writer, vec![pending]).await.unwrap();
    assert_eq!(w.head().await, head + 1);
    assert_eq!(w.outbox().await, outbox + 1);
    relay.rollback().await.unwrap();
}

/// N2, N16: with the relay held no replica hears of the grant, and neither serves the old field
/// set; once it is released the same head is reused and the old allow does not come back.
#[sqlx::test(migrations = false)]
async fn no_replica_serves_the_old_field_set(pool: PgPoolOptions, connect: PgConnectOptions) {
    let w = World::new(pool, connect, all()).await;
    let second = replica(&w.h).await;
    for running in [&w.h.running, &second] {
        let (status, body) = w.read_on(running).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(
            body["data"]["attributes"]["hidden"], "private-control",
            "the warm allow"
        );
    }
    let mut relay = w.h.db.begin_platform("test: hold the relay").await.unwrap();
    sqlx::query("SELECT partition FROM outbox_partition ORDER BY partition FOR UPDATE")
        .execute(relay.conn())
        .await
        .unwrap();
    let (writer, pending) = w.staged("hidden", "HIDDEN").await;
    w.h.emitter.outbox().commit(writer, vec![pending]).await.unwrap();
    let projected = |status: StatusCode, body: &Value| {
        assert!(
            status == StatusCode::SERVICE_UNAVAILABLE
                || (status == StatusCode::OK && body["data"]["attributes"].get("hidden").is_none()),
            "projected or 503: {status} {body}"
        );
    };
    for running in [&second, &w.h.running] {
        let (status, body) = w.read_on(running).await;
        projected(status, &body);
    }
    relay.rollback().await.unwrap();
    for _ in 0..20 {
        for running in [&second, &w.h.running] {
            let (status, body) = w.read_on(running).await;
            projected(status, &body);
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
}

/// N3: a write admitted at the old head reaches the fence after the grant commits.
#[sqlx::test(migrations = false)]
async fn a_write_admitted_before_a_grant_is_refused_at_the_fence(pool: PgPoolOptions, connect: PgConnectOptions) {
    let w = World::new(pool, connect, all()).await;
    let (versions, _) = w.trail().await;
    // The row lock stops the write after its admission, short of the fence.
    let scope = w.h.scope(&w.h.b).await;
    let mut sql = w.h.tdb.admin().await;
    sqlx::query(
        "CREATE FUNCTION pg_temp.hold(schema text, tab text, record uuid) RETURNS void LANGUAGE plpgsql AS \
         $$ BEGIN EXECUTE format('SELECT 1 FROM %I.%I WHERE id = $1 FOR UPDATE', schema, tab) USING record; END $$",
    )
    .execute(&mut sql)
    .await
    .unwrap();
    sqlx::query("BEGIN").execute(&mut sql).await.unwrap();
    sqlx::query("SELECT pg_temp.hold($1, $2, $3)")
        .bind(scope.data_schema().as_str())
        .bind(COLLECTION)
        .bind(crate::testing::parse_any(&w.record).unwrap())
        .execute(&mut sql)
        .await
        .unwrap();
    let (raced, ()) = tokio::join!(w.write("hidden"), async {
        tokio::time::sleep(REACH).await;
        let (writer, pending) = w.staged("hidden", "HIDDEN").await;
        w.h.emitter.outbox().commit(writer, vec![pending]).await.unwrap();
        sqlx::query("COMMIT").execute(&mut sql).await.unwrap();
    });
    // The fence's `503` rolls the attempt back, and the request retries from admission itself.
    assert!(
        matches!(raced.0, StatusCode::FORBIDDEN | StatusCode::SERVICE_UNAVAILABLE),
        "{} {}",
        raced.0,
        raced.1
    );
    let (status, body) = w.write_settled("hidden").await;
    assert_eq!(status, StatusCode::FORBIDDEN, "the retry is refused: {body}");
    assert_eq!(w.stored("hidden").await, "private-control");
    assert_eq!(w.trail().await.0, versions, "nothing committed");
}

/// N3: the define route, a bumping writer, compares under its exclusive lock; its own retry reads
/// the evidence afresh, so the answer is the refusal or the `503`, never the write.
#[sqlx::test(migrations = false)]
async fn a_definition_admitted_before_a_revoke_is_refused(pool: PgPoolOptions, connect: PgConnectOptions) {
    let w = World::new(pool, connect, all()).await;
    for permission in ["MODIFY_ALL_DATA", "VIEW_ALL_DATA", "VIEW_SETUP"] {
        w.system(permission).await;
    }
    let path = definitions_path(&w.h.b, None);
    let first = definition("warm", json!([{"name": "title", "type": "STRING"}]));
    let (status, body) = w.h.call(Method::POST, &path, &w.h.b, Some(w.user), Some(first)).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");

    let scope = w.h.scope(&w.h.b).await;
    let mut writer =
        w.h.db
            .begin_tenant(&scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    writer
        .export_write_guard(kn_db::ExportGuardMode::RowExclusive)
        .await
        .unwrap();
    writer.security_metadata_exclusive(w.h.b.id).await.unwrap();
    sqlx::query(
        "DELETE FROM profile_system_permission \
         WHERE tenant_id = $1 AND profile_id = $2 AND permission_name = 'MODIFY_ALL_DATA'",
    )
    .bind(w.h.b.uuid())
    .bind(crate::testing::parse_any(&w.profile).unwrap())
    .execute(writer.conn())
    .await
    .unwrap();
    let pending = w.bump(&mut writer, "profile-system-permissions").await;
    let raced = definition("raced", json!([{"name": "title", "type": "STRING"}]));
    let ((status, body), ()) = tokio::join!(
        w.h.call(Method::POST, &path, &w.h.b, Some(w.user), Some(raced)),
        async {
            tokio::time::sleep(REACH).await;
            w.h.emitter.outbox().commit(writer, vec![pending]).await.unwrap();
        }
    );
    assert!(
        matches!(status, StatusCode::FORBIDDEN | StatusCode::SERVICE_UNAVAILABLE),
        "{status} {body}"
    );
    let defined =
        w.h.count(
            "SELECT count(*) FROM collection WHERE tenant_id = $1 AND name = 'raced'",
            &w.h.b,
        )
        .await;
    assert_eq!(defined, 0, "nothing committed");
}

/// N15: a move holds the caller's row, so a write in flight reads the new profile under its lock
/// and never commits under the old one.
#[sqlx::test(migrations = false)]
async fn a_write_in_flight_does_not_outrun_a_profile_move(pool: PgPoolOptions, connect: PgConnectOptions) {
    let w = World::new(pool, connect, all()).await;
    let (status, body) =
        w.h.post(&w.h.b, w.h.b.admin, "profiles", json!({"name": "Tighter"}))
            .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let tighter = crate::testing::parse_any(&resource_id(&body)).unwrap();
    let grant = json!({"profileId": tighter, "permissionName": "API_ACCESS"});
    let (status, body) = w.h.post(&w.h.b, w.h.b.admin, "profile-system-permissions", grant).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");

    let mut sql = w.h.tdb.admin().await;
    sqlx::query("BEGIN").execute(&mut sql).await.unwrap();
    sqlx::query("SELECT kn_test.root_profile((SELECT tenant_id FROM platform_user WHERE id = $2), $2, $1)")
        .bind(tighter)
        .bind(w.user)
        .execute(&mut sql)
        .await
        .unwrap();
    let (raced, ()) = tokio::join!(w.write("title"), async {
        tokio::time::sleep(REACH).await;
        sqlx::query("COMMIT").execute(&mut sql).await.unwrap();
    });
    assert!(
        matches!(raced.0, StatusCode::FORBIDDEN | StatusCode::SERVICE_UNAVAILABLE),
        "{} {}",
        raced.0,
        raced.1
    );
    let (status, body) = w.write_settled("title").await;
    assert_eq!(
        status,
        StatusCode::FORBIDDEN,
        "the retry runs under the new profile: {body}"
    );
    assert_eq!(w.stored("title").await, "control");
}

/// N4, N7: a field's name never changes (`immutable`), so a definition changes under a read by
/// delete and recreate. No answer pairs the old policy with the new identity, and the new field
/// under the old name inherits neither the grant nor the value.
#[sqlx::test(migrations = false)]
async fn a_recreated_field_is_a_new_identity(pool: PgPoolOptions, connect: PgConnectOptions) {
    let w = World::new(pool, connect, all()).await;
    w.grant("hidden", "HIDDEN").await;
    let id = w.fields["hidden"].to_string();
    let admin = w.h.b.admin;
    let (status, body) =
        w.h.patch(&w.h.b, admin, "fields", &id, json!({"name": "renamed"}))
            .await;
    assert_eq!((status, code(&body)), (StatusCode::BAD_REQUEST, "immutable"), "{body}");
    let collection = w.h.collection_id(&w.h.b, COLLECTION).await;
    let reads = async {
        for _ in 0..40 {
            let (status, body) = w.read_on(&w.h.running).await;
            assert!(
                matches!(status, StatusCode::OK | StatusCode::SERVICE_UNAVAILABLE),
                "{status} {body}"
            );
            assert!(!body.to_string().contains("private-control"), "{body}");
        }
    };
    let replace = async {
        let (status, body) =
            w.h.delete(&w.h.b, admin, "fields", &format!("{id}?confirmDestructive=true"))
                .await;
        assert!(status.is_success(), "{body}");
        let fresh = json!({"collectionId": collection, "name": "hidden", "fieldType": "STRING"});
        let (status, body) = w.h.post(&w.h.b, admin, "fields", fresh).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
    };
    tokio::join!(reads, replace);
    for _ in 0..100 {
        let (status, body) = w.read_on(&w.h.running).await;
        if status == StatusCode::OK && body["data"]["attributes"].get("hidden").is_some() {
            assert_eq!(
                body["data"]["attributes"]["hidden"],
                Value::Null,
                "a new identity starts empty"
            );
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("the new field never reached the caller");
}

/// N5: an include read while the included level's grant flips. A flip is timing, so this holds the
/// answers (`200` or `503`, never an error); the stamp comparison is `RequestTargets::target`.
#[sqlx::test(migrations = false)]
async fn an_include_survives_a_bundle_flip(pool: PgPoolOptions, connect: PgConnectOptions) {
    let w = World::new(pool, connect, all()).await;
    let admin = w.h.b.admin;
    let path = definitions_path(&w.h.b, None);
    let items = definition(
        "items",
        json!([
            {"name": "title", "type": "STRING"},
            {"name": "note", "type": "LOOKUP", "reference": {"collection": COLLECTION}},
        ]),
    );
    let (status, body) = w.h.call(Method::POST, &path, &w.h.b, Some(admin), Some(items)).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let mut object = all();
    object["profileId"] = json!(w.profile);
    object["collectionId"] = json!(w.h.collection_id(&w.h.b, "items").await);
    let (status, body) = w.h.post(&w.h.b, admin, "profile-object-permissions", object).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let mut child = create_body("items", json!({"title": "child"}));
    child["data"]["relationships"] = json!({"note": {"data": {"type": COLLECTION, "id": w.record}}});
    let (status, body) =
        w.h.call(
            Method::POST,
            &api_path(&w.h.b, "items"),
            &w.h.b,
            Some(admin),
            Some(child),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    w.grant("hidden", "HIDDEN").await;
    let grant: Uuid = sqlx::query_scalar("SELECT id FROM profile_field_permission WHERE field_id = $1")
        .bind(w.fields["hidden"])
        .fetch_one(&mut w.h.tdb.admin().await)
        .await
        .unwrap();
    let grant = grant.to_string();
    let reads = async {
        let path = api_path(&w.h.b, "items?include=note");
        for _ in 0..40 {
            let (status, body) = w.h.get(&path, &w.h.b, w.user).await;
            assert!(
                matches!(status, StatusCode::OK | StatusCode::SERVICE_UNAVAILABLE),
                "{status} {body}"
            );
        }
    };
    let flips = async {
        for visibility in ["VISIBLE", "HIDDEN", "VISIBLE", "HIDDEN"] {
            let change = json!({"visibility": visibility});
            let (status, body) =
                w.h.patch(&w.h.b, admin, "profile-field-permissions", &grant, change)
                    .await;
            assert_eq!(status, StatusCode::OK, "{body}");
        }
    };
    tokio::join!(reads, flips);
}

/// N17: share locks do not starve a bump: under sustained caller writes the grant edit completes
/// inside `api.authz-refresh-wait-ms` (seed 5000).
#[sqlx::test(migrations = false)]
async fn sustained_writes_do_not_delay_a_grant(pool: PgPoolOptions, connect: PgConnectOptions) {
    let w = World::new(pool, connect, all()).await;
    let stop = std::sync::atomic::AtomicBool::new(false);
    let writer = || async {
        while !stop.load(std::sync::atomic::Ordering::Relaxed) {
            let (status, body) = w.write("title").await;
            assert!(
                matches!(status, StatusCode::OK | StatusCode::SERVICE_UNAVAILABLE),
                "{status} {body}"
            );
        }
    };
    let edit = async {
        tokio::time::sleep(REACH).await;
        let start = std::time::Instant::now();
        let grant = json!({"profileId": w.profile, "fieldId": w.fields["fixed"], "visibility": "READ_ONLY"});
        let (status, body) = w.h.post(&w.h.b, w.h.b.admin, "profile-field-permissions", grant).await;
        let took = start.elapsed();
        stop.store(true, std::sync::atomic::Ordering::Relaxed);
        assert_eq!(status, StatusCode::CREATED, "{body}");
        assert!(took < Duration::from_secs(5), "the bump took {took:?}");
    };
    tokio::join!(writer(), writer(), writer(), writer(), edit);
}

/// Spec p2/30 A2: a platform admin's ordinary session reads history through its own field set.
#[sqlx::test(migrations = false)]
async fn platform_admin_history_obeys_field_restrictions(pool: PgPoolOptions, connect: PgConnectOptions) {
    let w = World::new(pool, connect, all()).await;
    let collection = w.h.collection_id(&w.h.b, COLLECTION).await;
    let (status, body) =
        w.h.patch(
            &w.h.b,
            w.h.b.admin,
            "collections",
            &collection.to_string(),
            json!({"trackHistory": true}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, body) =
        w.h.patch(
            &w.h.b,
            w.h.b.admin,
            COLLECTION,
            &w.record,
            json!({"title": "next", "hidden": "private-next"}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    w.grant("hidden", "HIDDEN").await;
    let mut tx = w.h.db.begin_platform("test: grant").await.unwrap();
    let granted = grant_platform_admin(&w.h.emitter, &mut tx, w.h.b.id, w.user)
        .await
        .unwrap();
    w.h.emitter.outbox().commit_platform(tx, granted.pending).await.unwrap();
    for route in ["_history", "_history/1", "_diff?fromVersion=1&toVersion=current"] {
        let (status, body) = w.read(&format!("/{}/{route}", w.record)).await;
        assert_eq!(status, StatusCode::OK, "{route}: {body}");
        assert!(!body.to_string().contains("private-"), "{route}: {body}");
    }
}
