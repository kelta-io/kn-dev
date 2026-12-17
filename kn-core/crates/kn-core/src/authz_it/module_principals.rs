//! Spec p4/02's service principals (C14–C18, C24, C25) on the core process as `serve` wires it:
//! the `SERVICE` row, its service profile, the lifecycle functions slice 03 calls and what a
//! principal cannot do, whatever its grants. The lifecycle runs as `core_modules` gives it to slice
//! 03: in a `TenantTx`, committed with its pending receipts.

use core_identity_data::signin;
use core_identity_data::users::{MANAGED_BY_MODULE, SERVICE_USER_DETAIL};
use core_metadata::PlatformWriter;
use core_modules::principals::{
    FieldGrant, Grants, Install, ObjectGrant, Principal, PrincipalError, Principals, RecordAction, Visibility,
};

use super::apply_prereqs::{SERVICE, with_amr};
use super::config_plan::item_path;
use super::*;

const HOST: Actor = Actor::Platform(PlatformWriter::MODULE_HOST);
const MODULE: &str = "sample-sync";
const CORRELATION: &str = "install-request-1";
const GADGETS: &str = "gadgets";

fn install(id: Uuid) -> Install<'static> {
    Install {
        id,
        module_id: MODULE,
        correlation_id: Some(CORRELATION),
    }
}

fn objects(collection: &str, actions: &[RecordAction]) -> ObjectGrant {
    ObjectGrant {
        collection: collection.to_owned(),
        actions: actions.to_vec(),
    }
}

fn system(names: &[&str]) -> Grants {
    Grants {
        system: names.iter().map(|n| (*n).to_owned()).collect(),
        ..Grants::default()
    }
}

/// One lifecycle step after `create`.
#[derive(Clone, Copy, Debug)]
enum Step {
    Suspend,
    Resume,
    Retire,
}

fn mint_body(name: &str) -> Value {
    let expires = jiff::Timestamp::now() + jiff::SignedDuration::from_hours(24);
    json!({"data": {"type": "personal-access-tokens", "attributes": {"name": name, "expiresAt": expires.to_string()}}})
}

impl Harness {
    fn principals(&self) -> Principals {
        Principals::new(self.pipeline.clone())
    }

    /// `create` for install `id` of `tenant`, committed.
    pub(super) async fn principal(&self, tenant: &T, id: Uuid, name: &str, grants: &Grants) -> Principal {
        let mut tx = self
            .db
            .begin_tenant(&self.scope(tenant).await, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
        let done = self
            .principals()
            .create(&mut tx, &install(id), name, grants)
            .await
            .unwrap();
        self.emitter.outbox().commit(tx, done.pending).await.unwrap();
        done.value
    }

    /// One step, committed when it succeeds; the `kn.inval.principal` rows it enqueued, counted in
    /// its transaction (the running relay deletes them once published).
    async fn step(&self, tenant: &T, id: Uuid, principal: &Principal, step: Step) -> Result<i64, PrincipalError> {
        let mut tx = self
            .db
            .begin_tenant(&self.scope(tenant).await, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
        let kind = format!("kn.inval.principal.{}", principal.user_id);
        // Rows of earlier steps the relay has not published yet are not this step's.
        let earlier: Vec<Uuid> = sqlx::query_scalar("SELECT id FROM outbox WHERE kind = $1")
            .bind(&kind)
            .fetch_all(tx.conn())
            .await
            .unwrap();
        let principals = self.principals();
        let install = install(id);
        let done = match step {
            Step::Suspend => principals.suspend(&mut tx, &install, principal).await,
            Step::Resume => principals.resume(&mut tx, &install, principal).await,
            Step::Retire => principals.retire(&mut tx, &install, principal).await,
        };
        match done {
            Ok(pending) => {
                let invalidations: i64 =
                    sqlx::query_scalar("SELECT count(*) FROM outbox WHERE kind = $1 AND NOT (id = ANY($2))")
                        .bind(&kind)
                        .bind(&earlier)
                        .fetch_one(tx.conn())
                        .await
                        .unwrap();
                self.emitter.outbox().commit(tx, pending).await.unwrap();
                Ok(invalidations)
            }
            Err(error) => {
                tx.rollback().await.unwrap();
                Err(error)
            }
        }
    }

    async fn set_grants(
        &self,
        tenant: &T,
        id: Uuid,
        principal: &Principal,
        grants: &Grants,
    ) -> Result<(), PrincipalError> {
        let mut tx = self
            .db
            .begin_tenant(&self.scope(tenant).await, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
        match self
            .principals()
            .set_grants(&mut tx, &install(id), principal, grants)
            .await
        {
            Ok(pending) => {
                self.emitter.outbox().commit(tx, pending).await.unwrap();
                Ok(())
            }
            Err(error) => {
                tx.rollback().await.unwrap();
                Err(error)
            }
        }
    }

    /// The stored user row: `(userType, email, username, status, firstName, retiredAt set)`.
    async fn service_row(&self, user: Uuid) -> (String, Option<String>, Option<String>, String, Option<String>, bool) {
        let mut admin = self.tdb.admin().await;
        sqlx::query_as(
            "SELECT user_type, email, username, status, first_name, retired_at IS NOT NULL FROM platform_user WHERE id = $1",
        )
        .bind(user)
        .fetch_one(&mut admin)
        .await
        .unwrap()
    }

    /// The stored `(status, retired)` of a principal.
    async fn status_of(&self, user: Uuid) -> (String, bool) {
        let row = self.service_row(user).await;
        (row.3, row.5)
    }

    /// The grant names the profile's rows hold: system names, `collection:flags` and
    /// `collection.field:visibility`.
    async fn held(&self, profile: Uuid) -> Vec<String> {
        let mut admin = self.tdb.admin().await;
        sqlx::query_scalar(
            "SELECT permission_name FROM profile_system_permission WHERE profile_id = $1 \
             UNION ALL SELECT c.name || ':' || g.can_read || g.can_create || g.can_edit || g.can_delete \
             FROM profile_object_permission g JOIN collection c ON c.id = g.collection_id WHERE g.profile_id = $1 \
             UNION ALL SELECT c.name || '.' || f.name || ':' || g.visibility FROM profile_field_permission g \
             JOIN field f ON f.id = g.field_id JOIN collection c ON c.id = f.collection_id WHERE g.profile_id = $1 \
             ORDER BY 1",
        )
        .bind(profile)
        .fetch_all(&mut admin)
        .await
        .unwrap()
    }

    /// A superuser statement on one row; its error text when refused.
    async fn try_sql(&self, sql: &'static str, id: Uuid) -> Result<(), String> {
        let mut admin = self.tdb.admin().await;
        sqlx::query(sql)
            .bind(id)
            .execute(&mut admin)
            .await
            .map(|_| ())
            .map_err(|e| e.to_string())
    }

    /// `gadgets` (`title`, `secret`) on `tenant`, defined by its admin.
    async fn gadgets(&self, tenant: &T) -> Uuid {
        let fields = json!([{"name": "title", "type": "STRING"}, {"name": "secret", "type": "STRING"}]);
        let path = definitions_path(tenant, None);
        let (status, body) = self
            .call(
                Method::POST,
                &path,
                tenant,
                Some(tenant.admin),
                Some(definition(GADGETS, fields)),
            )
            .await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        self.collection_id(tenant, GADGETS).await
    }

    /// `path` as the principal's token (`amr` `service`).
    pub(super) async fn as_service(
        &self,
        method: Method,
        path: &str,
        tenant: &T,
        principal: &Principal,
        body: Option<Value>,
    ) -> (StatusCode, Value) {
        with_amr(self, SERVICE, method, path, tenant, principal.user_id, body).await
    }

    /// Waits until the principal's `/api/me/permissions` satisfies `ready`.
    pub(super) async fn permissions_until(&self, tenant: &T, principal: &Principal, ready: impl Fn(&Value) -> bool) {
        let path = format!("/{}/api/me/permissions", tenant.slug);
        let mut last = Value::Null;
        for _ in 0..200 {
            let (status, body) = self.as_service(Method::GET, &path, tenant, principal, None).await;
            if status == StatusCode::OK && ready(&body["data"]["attributes"]) {
                return;
            }
            last = body;
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!("the principal's permissions never changed: {last}");
    }

    async fn audit_rows(
        &self,
        tenant: &T,
        user: Uuid,
        expected: usize,
    ) -> Vec<(String, String, Option<String>, Value)> {
        let mut admin = self.tdb.admin().await;
        let mut rows = Vec::new();
        for _ in 0..150 {
            rows = sqlx::query_as(
                "SELECT event_type, actor_type, correlation_id, details FROM audit_event \
                 WHERE tenant_id = $1 AND target_id = $2 AND event_type LIKE 'module-principal.%' \
                 ORDER BY occurred_at, id",
            )
            .bind(tenant.uuid())
            .bind(user.to_string())
            .fetch_all(&mut admin)
            .await
            .unwrap();
            if rows.len() >= expected {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        rows
    }
}

fn managed(status: StatusCode, body: &Value) {
    assert_eq!(
        (status, code(body)),
        (StatusCode::FORBIDDEN, MANAGED_BY_MODULE),
        "{body}"
    );
    assert_eq!(detail(body), SERVICE_USER_DETAIL, "{body}");
}

fn refused_as_managed(error: &WriteError) {
    assert!(
        matches!(error, WriteError::Refused { code, .. } if *code == MANAGED_BY_MODULE),
        "{error:?}"
    );
}

// --- C14: the SERVICE row ---

/// C14: a `SERVICE` row has no email and no username, and only `ACTIVE` or `INACTIVE`, by the
/// table's checks; every other row needs an email. Reads show `userType: SERVICE` and a null
/// email; the API's input enum stays `INTERNAL`/`PORTAL`.
#[sqlx::test(migrations = false)]
async fn service_rows_have_no_email_or_username(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let principal = h
        .principal(&h.b, Uuid::now_v7(), "Sample sync", &Grants::default())
        .await;
    let user = principal.user_id;
    let (kind, email, username, status, _, _) = h.service_row(user).await;
    assert_eq!(
        (kind.as_str(), email, username, status.as_str()),
        ("SERVICE", None, None, "ACTIVE")
    );

    // The table's checks, whoever writes.
    let refused = h
        .try_sql(
            "UPDATE platform_user SET email = 'set@b.example.com' WHERE id = $1",
            user,
        )
        .await
        .unwrap_err();
    assert!(refused.contains("platform_user_service_email"), "{refused}");
    let refused = h
        .try_sql("UPDATE platform_user SET username = 'named' WHERE id = $1", user)
        .await
        .unwrap_err();
    assert!(refused.contains("platform_user_service_username"), "{refused}");
    for status in ["LOCKED", "PENDING_ACTIVATION"] {
        let sql = if status == "LOCKED" {
            "UPDATE platform_user SET status = 'LOCKED' WHERE id = $1"
        } else {
            "UPDATE platform_user SET status = 'PENDING_ACTIVATION' WHERE id = $1"
        };
        assert!(h.try_sql(sql, user).await.is_err(), "{status}");
    }
    let refused = h
        .try_sql("UPDATE platform_user SET email = NULL WHERE id = $1", h.b.admin)
        .await
        .unwrap_err();
    assert!(refused.contains("platform_user_service_email"), "{refused}");
    // No row becomes or stops being a principal.
    assert!(
        h.try_sql("UPDATE platform_user SET user_type = 'INTERNAL' WHERE id = $1", user)
            .await
            .is_err()
    );
    assert!(
        h.try_sql(
            "UPDATE platform_user SET user_type = 'SERVICE' WHERE id = $1",
            h.b.admin
        )
        .await
        .is_err()
    );

    // The validator, for the module host too: no email, no username.
    for body in [json!({"email": "set@b.example.com"}), json!({"username": "named"})] {
        let refused = h.write_user(&h.b, &HOST, Some(user), body.clone()).await.unwrap_err();
        assert!(matches!(refused, WriteError::Validation(_)), "{body}: {refused:?}");
    }

    // Reads show the row as it is.
    let (status, body) = h.get(&api_path(&h.b, &format!("users/{user}")), &h.b, h.b.admin).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(attributes(&body)["userType"], "SERVICE", "{body}");
    assert!(attributes(&body)["email"].is_null(), "{body}");
    let (status, body) = h
        .get(&api_path(&h.b, "users?filter[userType][eq]=SERVICE"), &h.b, h.b.admin)
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["data"].as_array().map(Vec::len), Some(1), "{body}");

    // The API's enum is INTERNAL and PORTAL; an internal user still needs an email.
    let profile = h.profile(&h.b, "Standard User").await;
    let (status, body) = h
        .post(
            &h.b,
            h.b.admin,
            "users",
            json!({"userType": "SERVICE", "firstName": "x", "profileId": profile}),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(
        body["errors"][0]["source"]["pointer"], "/data/attributes/userType",
        "{body}"
    );
    let (status, body) = h
        .post(
            &h.b,
            h.b.admin,
            "users",
            json!({"firstName": "x", "profileId": profile}),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(
        body["errors"][0]["source"]["pointer"], "/data/attributes/email",
        "{body}"
    );
}

/// C14, R9: the users API refuses an update or delete of a `SERVICE` row with `403
/// MANAGED_BY_MODULE`, a platform admin's included; another platform writer is refused too; the
/// module host writes it, and no one deletes it.
#[sqlx::test(migrations = false)]
async fn only_module_host_writes_service_rows(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let principal = h
        .principal(&h.a, Uuid::now_v7(), "Sample sync", &Grants::default())
        .await;
    let id = principal.user_id.to_string();
    let admin = h.a.admin; // a platform admin too
    for change in [json!({"firstName": "Renamed"}), json!({"status": "INACTIVE"})] {
        let (status, body) = h.patch(&h.a, admin, "users", &id, change).await;
        managed(status, &body);
    }
    let standard = h.profile(&h.a, "Standard User").await;
    let (status, body) = h.patch(&h.a, admin, "users", &id, json!({"profileId": standard})).await;
    managed(status, &body);
    let (status, body) = h.delete(&h.a, admin, "users", &id).await;
    managed(status, &body);

    let refused = h
        .write_user(
            &h.a,
            &PLATFORM,
            Some(principal.user_id),
            json!({"firstName": "Renamed"}),
        )
        .await
        .unwrap_err();
    refused_as_managed(&refused);

    h.write_user(&h.a, &HOST, Some(principal.user_id), json!({"firstName": "Renamed"}))
        .await
        .unwrap();
    assert_eq!(h.service_row(principal.user_id).await.4.as_deref(), Some("Renamed"));
    let mut tx =
        h.db.begin_tenant(&h.scope(&h.a).await, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    let request = Request::platform(PlatformWriter::MODULE_HOST, None, None);
    let users = h.registry.get(USERS).unwrap();
    let refused = h
        .pipeline
        .delete(&mut Tx::Tenant(&mut tx), &request, users, principal.user_id, true)
        .await
        .unwrap_err();
    refused_as_managed(&refused);
    tx.rollback().await.unwrap();
}

/// C14, spec p1/06 R19: no sign-in lookup matches a `SERVICE` row, and no login is recorded for
/// one.
#[sqlx::test(migrations = false)]
async fn lookup_never_matches_service(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let principal = h
        .principal(&h.b, Uuid::now_v7(), "Sample sync", &Grants::default())
        .await;
    let mut tx =
        h.db.begin_tenant(&h.scope(&h.b).await, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    for login in ["Sample sync", "sample sync", MODULE, &principal.user_id.to_string(), ""] {
        assert!(signin::lookup(&mut tx, login).await.unwrap().is_none(), "{login}");
    }
    assert!(!signin::record_login(&mut tx, principal.user_id).await.unwrap());
    assert!(
        signin::lookup(&mut tx, "admin@tenant-b.example.com")
            .await
            .unwrap()
            .is_some()
    );
    tx.rollback().await.unwrap();
    let lookup = json!({"tenantId": h.b.uuid(), "login": "Sample sync"});
    let (status, body) = h
        .internal(Method::POST, "/internal/users/lookup", Some(TOKEN), Some(lookup))
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
}

/// C14: `/internal/principals/{tenantId}/{userId}` answers a `SERVICE` row with its type, a null
/// email and `retiredAt`.
#[sqlx::test(migrations = false)]
async fn principal_answers_service_rows(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let id = Uuid::now_v7();
    let principal = h.principal(&h.b, id, "Sample sync", &system(&["VIEW_SETUP"])).await;
    // Kn-dev spec p9/02 C14: a module's token is bound to its principal's root assignment.
    let path = format!(
        "/internal/principals/{}/{}?orgAssignment=root",
        h.b.uuid(),
        principal.user_id
    );
    let (status, body) = h.internal(Method::GET, &path, Some(TOKEN), None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["userType"], "SERVICE", "{body}");
    assert!(body["email"].is_null(), "{body}");
    assert!(body["retiredAt"].is_null(), "{body}");
    assert_eq!(body["status"], "ACTIVE", "{body}");
    assert_eq!(body["platformAdmin"], false, "{body}");
    let held = body["systemPermissions"].as_array().unwrap();
    assert!(
        held.contains(&json!("API_ACCESS")) && held.contains(&json!("VIEW_SETUP")),
        "{body}"
    );

    h.step(&h.b, id, &principal, Step::Retire).await.unwrap();
    let (status, body) = h.internal(Method::GET, &path, Some(TOKEN), None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["status"], "INACTIVE", "{body}");
    assert!(body["retiredAt"].is_string(), "{body}");
}

// --- C15: the service profile ---

/// C15: the service profile is held by its principal alone: no other user is given it, on create
/// or update, and the principal keeps it; a second `SERVICE` row cannot hold it, and a `SERVICE`
/// row holds only a service profile.
#[sqlx::test(migrations = false)]
async fn a_service_profile_is_held_by_its_principal_only(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let principal = h
        .principal(&h.b, Uuid::now_v7(), "Sample sync", &Grants::default())
        .await;
    let service = principal.profile_id;
    let (status, body) = h
        .get(&api_path(&h.b, &format!("profiles/{service}")), &h.b, h.b.admin)
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(attributes(&body)["servicePrincipal"], true, "{body}");

    let member = h.user(&h.b, "member@tenant-b.example.com", "Standard User").await;
    let (status, body) = h
        .patch(
            &h.b,
            h.b.admin,
            "users",
            &member.to_string(),
            json!({"profileId": service}),
        )
        .await;
    managed(status, &body);
    let (status, body) = h
        .post(
            &h.b,
            h.b.admin,
            "users",
            json!({"email": "new@tenant-b.example.com", "profileId": service}),
        )
        .await;
    managed(status, &body);
    let refused = h
        .write_user(&h.b, &PLATFORM, Some(member), json!({"profileId": service}))
        .await
        .unwrap_err();
    refused_as_managed(&refused);

    // The module host: not a second SERVICE row on it, and no SERVICE row on another profile.
    let second = json!({"userType": "SERVICE", "firstName": "Second", "status": "ACTIVE", "profileId": service});
    assert!(h.write_user(&h.b, &HOST, None, second).await.is_err());
    let standard = h.profile(&h.b, "Standard User").await;
    let elsewhere = json!({"userType": "SERVICE", "firstName": "Other", "status": "ACTIVE", "profileId": standard});
    let refused = h.write_user(&h.b, &HOST, None, elsewhere).await.unwrap_err();
    assert!(matches!(refused, WriteError::Validation(_)), "{refused:?}");
    let moved = json!({"profileId": standard});
    let refused = h
        .write_user(&h.b, &HOST, Some(principal.user_id), moved)
        .await
        .unwrap_err();
    assert!(matches!(refused, WriteError::Validation(_)), "{refused:?}");
    assert_eq!(
        h.count(
            "SELECT count(*) FROM platform_user WHERE tenant_id = $1 AND user_type = 'SERVICE'",
            &h.b
        )
        .await,
        1
    );
}

/// C15: the service profile's system, object and field grant rows refuse every API writer, its
/// admin's and a platform admin's, and every platform writer but the module host.
#[sqlx::test(migrations = false)]
async fn grant_rows_of_a_service_profile_refuse_every_api_writer(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let collection = h.gadgets(&h.a).await;
    let grants = Grants {
        system: vec!["VIEW_SETUP".into()],
        objects: vec![objects(GADGETS, &[RecordAction::Read])],
        fields: vec![FieldGrant {
            collection: GADGETS.into(),
            field: "secret".into(),
            visibility: Visibility::Hidden,
        }],
        user_collections: Vec::new(),
        direct_actions: false,
        read_only_system: Vec::new(),
        module_routes: Vec::new(),
    };
    let principal = h.principal(&h.a, Uuid::now_v7(), "Sample sync", &grants).await;
    let profile = principal.profile_id;
    let admin = h.a.admin; // the tenant's admin and a platform admin
    let field: Uuid = {
        let mut sql = h.tdb.admin().await;
        sqlx::query_scalar("SELECT id FROM field WHERE collection_id = $1 AND name = 'title'")
            .bind(collection)
            .fetch_one(&mut sql)
            .await
            .unwrap()
    };
    let creates = [
        (
            "profile-system-permissions",
            json!({"profileId": profile, "permissionName": "VIEW_CREDENTIALS"}),
        ),
        (
            "profile-object-permissions",
            json!({"profileId": profile, "collectionId": collection, "canRead": true}),
        ),
        (
            "profile-field-permissions",
            json!({"profileId": profile, "fieldId": field, "visibility": "READ_ONLY"}),
        ),
    ];
    for (kind, body) in creates {
        let (status, body) = h.post(&h.a, admin, kind, body).await;
        managed(status, &body);
    }
    let mut sql = h.tdb.admin().await;
    let rows: Vec<(String, Uuid)> = sqlx::query_as(
        "SELECT 'profile-system-permissions', id FROM profile_system_permission WHERE profile_id = $1 \
         UNION ALL SELECT 'profile-object-permissions', id FROM profile_object_permission WHERE profile_id = $1 \
         UNION ALL SELECT 'profile-field-permissions', id FROM profile_field_permission WHERE profile_id = $1",
    )
    .bind(profile)
    .fetch_all(&mut sql)
    .await
    .unwrap();
    assert_eq!(rows.len(), 4, "API_ACCESS, VIEW_SETUP, one object and one field grant");
    for (kind, id) in &rows {
        let id = id.to_string();
        if kind == "profile-object-permissions" {
            let (status, body) = h.patch(&h.a, admin, kind, &id, json!({"canEdit": true})).await;
            managed(status, &body);
        }
        if kind == "profile-field-permissions" {
            let (status, body) = h
                .patch(&h.a, admin, kind, &id, json!({"visibility": "READ_ONLY"}))
                .await;
            managed(status, &body);
        }
        let (status, body) = h.delete(&h.a, admin, kind, &id).await;
        managed(status, &body);
    }

    // Another platform writer through the pipeline.
    let mut tx =
        h.db.begin_tenant(&h.scope(&h.a).await, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    let request = Request::testing(&PLATFORM, None, None);
    let (kind, id) = &rows[0];
    let refused = h
        .pipeline
        .delete(
            &mut Tx::Tenant(&mut tx),
            &request,
            h.registry.get(kind).unwrap(),
            *id,
            true,
        )
        .await
        .unwrap_err();
    refused_as_managed(&refused);
    tx.rollback().await.unwrap();
    assert_eq!(h.held(profile).await.len(), 4);
}

/// C15: neither a tenant's admin nor a platform admin edits or deletes a service profile.
#[sqlx::test(migrations = false)]
async fn a_platform_admin_cannot_edit_a_service_profile(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let principal = h
        .principal(&h.a, Uuid::now_v7(), "Sample sync", &Grants::default())
        .await;
    let profile = principal.profile_id.to_string();
    let admin = h.a.admin; // the tenant's admin and a platform admin
    for change in [json!({"description": "taken over"}), json!({"name": "Renamed"})] {
        let (status, body) = h.patch(&h.a, admin, "profiles", &profile, change).await;
        managed(status, &body);
    }
    let (status, body) = h.delete(&h.a, admin, "profiles", &profile).await;
    managed(status, &body);
    // The flag is system-maintained: no API write sets or clears it.
    let (status, body) = h
        .patch(&h.a, admin, "profiles", &profile, json!({"servicePrincipal": false}))
        .await;
    assert_eq!(
        (status, code(&body)),
        (StatusCode::BAD_REQUEST, "systemMaintained"),
        "{body}"
    );
    let (status, body) = h
        .post(
            &h.a,
            admin,
            "profiles",
            json!({"name": "Pretender", "servicePrincipal": true}),
        )
        .await;
    assert_eq!(
        (status, code(&body)),
        (StatusCode::BAD_REQUEST, "systemMaintained"),
        "{body}"
    );
    let pretenders = h
        .count(
            "SELECT count(*) FROM profile WHERE tenant_id = $1 AND service_principal",
            &h.a,
        )
        .await;
    assert_eq!(pretenders, 1);
}

/// C15, m8: a service profile's grant goes with its field or collection (the reference cascade,
/// then `GRANT_CLEANUP`).
#[sqlx::test(migrations = false)]
async fn grant_cleanup_deletes_a_service_profiles_grant(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let collection = h.gadgets(&h.b).await;
    let grants = Grants {
        objects: vec![objects(GADGETS, &[RecordAction::Read, RecordAction::Edit])],
        fields: vec![FieldGrant {
            collection: GADGETS.into(),
            field: "secret".into(),
            visibility: Visibility::ReadOnly,
        }],
        ..Grants::default()
    };
    let principal = h.principal(&h.b, Uuid::now_v7(), "Sample sync", &grants).await;
    assert_eq!(
        h.held(principal.profile_id).await,
        ["API_ACCESS", "gadgets.secret:READ_ONLY", "gadgets:truefalsetruefalse"]
    );
    let field: Uuid = {
        let mut sql = h.tdb.admin().await;
        sqlx::query_scalar("SELECT id FROM field WHERE collection_id = $1 AND name = 'secret'")
            .bind(collection)
            .fetch_one(&mut sql)
            .await
            .unwrap()
    };
    let (status, body) = h
        .delete(&h.b, h.b.admin, "fields", &format!("{field}?confirmDestructive=true"))
        .await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    assert_eq!(
        h.held(principal.profile_id).await,
        ["API_ACCESS", "gadgets:truefalsetruefalse"]
    );
    let (status, body) = h
        .delete(
            &h.b,
            h.b.admin,
            "collections",
            &format!("{collection}?confirmDestructive=true"),
        )
        .await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    assert_eq!(h.held(principal.profile_id).await, ["API_ACCESS"]);
}

/// C15: service profiles and their grants are not in the config tree, and a plan that names one,
/// or adds a grant to one, is refused at apply (`422 ITEM_NOT_WRITABLE`).
#[sqlx::test(migrations = false)]
async fn a_plan_refuses_a_service_profile(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let id = Uuid::now_v7();
    h.principal(&h.b, id, "Sample sync", &system(&["VIEW_SETUP"])).await;
    let name = format!("module-{id}");
    let tree = h.tree(&h.b).await;
    assert!(
        !tree.0.iter().any(|f| f["path"].as_str().unwrap().contains(&name)),
        "a service profile and its grants leave the tree"
    );
    let (status, plan) = h.plan(&h.b, h.b.admin, &tree, json!({})).await;
    assert_eq!(status, StatusCode::OK, "{plan}");
    assert_eq!(
        plan["data"]["attributes"]["steps"],
        json!([]),
        "the tree plans nothing: {plan}"
    );

    // The profile itself, named in a tree.
    let mut named = tree.clone().authored();
    named.add(
        &item_path("profiles", &name),
        json!({"name": name, "description": "taken over"}),
    );
    let (status, body) = h.plan(&h.b, h.b.admin, &named, json!({})).await;
    assert_eq!(
        (status, code(&body)),
        (StatusCode::UNPROCESSABLE_ENTITY, "ITEM_NOT_WRITABLE"),
        "{body}"
    );

    // A grant added to it.
    let mut granted = tree.clone().authored();
    granted.add(
        &item_path("profile-system-permissions", &format!("{name}:VIEW_CREDENTIALS")),
        json!({"profileId": name, "permissionName": "VIEW_CREDENTIALS"}),
    );
    let (status, plan) = h.plan(&h.b, h.b.admin, &granted, json!({})).await;
    if status == StatusCode::OK {
        assert_eq!(
            plan["data"]["attributes"]["unwritable"].as_array().map(Vec::len),
            Some(1),
            "{plan}"
        );
        let (status, body) = h.apply(&h.b, h.b.admin, &granted, &plan, json!({})).await;
        assert_eq!(
            (status, code(&body)),
            (StatusCode::UNPROCESSABLE_ENTITY, "ITEM_NOT_WRITABLE"),
            "{body}"
        );
    } else {
        assert_eq!(
            (status, code(&plan)),
            (StatusCode::UNPROCESSABLE_ENTITY, "ITEM_NOT_WRITABLE"),
            "{plan}"
        );
    }
    let held = h
        .count(
            "SELECT count(*) FROM profile_system_permission g JOIN profile p ON p.id = g.profile_id \
             WHERE p.tenant_id = $1 AND p.service_principal",
            &h.b,
        )
        .await;
    assert_eq!(held, 2, "API_ACCESS and VIEW_SETUP");
}

/// C15: a principal's write runs as any user's: its field grants hold, owner scope limits what it
/// sees, and record history names it.
#[sqlx::test(migrations = false)]
async fn a_principal_write_is_field_secured_owner_scoped_and_historied(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let collection = h.gadgets(&h.b).await;
    let attributes =
        json!({"trackHistory": true, "ownerField": "createdBy", "ownerScope": "ALL", "ownerScopeReads": true});
    let (status, body) = h
        .patch(&h.b, h.b.admin, "collections", &collection.to_string(), attributes)
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, body) = h
        .post(&h.b, h.b.admin, GADGETS, json!({"title": "the admin's", "secret": "s"}))
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let foreign = resource_id(&body);
    let grants = Grants {
        objects: vec![objects(
            GADGETS,
            &[RecordAction::Read, RecordAction::Create, RecordAction::Edit],
        )],
        fields: vec![FieldGrant {
            collection: GADGETS.into(),
            field: "secret".into(),
            visibility: Visibility::ReadOnly,
        }],
        ..Grants::default()
    };
    let principal = h.principal(&h.b, Uuid::now_v7(), "Sample sync", &grants).await;
    h.permissions_until(&h.b, &principal, |p| {
        p["fieldPermissions"][GADGETS]["secret"] == "READ_ONLY" && p["objectPermissions"][GADGETS]["canCreate"] == true
    })
    .await;

    let path = api_path(&h.b, GADGETS);
    let refused = create_body(GADGETS, json!({"title": "mine", "secret": "x"}));
    let (status, body) = h.as_service(Method::POST, &path, &h.b, &principal, Some(refused)).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "field security: {body}");
    let (status, body) = h
        .as_service(
            Method::POST,
            &path,
            &h.b,
            &principal,
            Some(create_body(GADGETS, json!({"title": "mine"}))),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let own = resource_id(&body);

    let (status, body) = h.as_service(Method::GET, &path, &h.b, &principal, None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let ids: Vec<&str> = body["data"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|r| r["id"].as_str())
        .collect();
    assert_eq!(ids, [own.as_str()], "owner scope: {body}");
    let (status, _) = h
        .as_service(Method::GET, &format!("{path}/{foreign}"), &h.b, &principal, None)
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    let mut sql = h.tdb.admin().await;
    let changed: Vec<Option<Uuid>> =
        sqlx::query_scalar("SELECT changed_by FROM data_record_version WHERE tenant_id = $1 AND record_id = $2")
            .bind(h.b.uuid())
            .bind(crate::testing::parse_any(&own).unwrap())
            .fetch_all(&mut sql)
            .await
            .unwrap();
    assert_eq!(changed, [Some(principal.user_id)], "history names the principal");
}

// --- C15a: the catalog (unit: core_model::registry::tests::service_grantable_defaults_and_seeds) ---

// --- C16: the lifecycle ---

/// C16: create adds the profile, its grants with `API_ACCESS` and the `SERVICE` user; suspend,
/// resume and retire move its status, each a no-op when there is nothing to do; retired is a flag,
/// and the row and profile are kept.
#[sqlx::test(migrations = false)]
async fn create_suspend_resume_retire(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let id = Uuid::now_v7();
    let principal = h
        .principal(&h.b, id, "  Sample\u{0007} sync\u{200B} ", &system(&["VIEW_SETUP"]))
        .await;
    let mut sql = h.tdb.admin().await;
    let (name, description, flag): (String, String, bool) =
        sqlx::query_as("SELECT name, description, service_principal FROM profile WHERE id = $1")
            .bind(principal.profile_id)
            .fetch_one(&mut sql)
            .await
            .unwrap();
    assert_eq!(name, format!("module-{id}"));
    assert!(description.contains(MODULE), "{description}");
    assert!(flag);
    assert_eq!(h.held(principal.profile_id).await, ["API_ACCESS", "VIEW_SETUP"]);
    assert_eq!(
        h.service_row(principal.user_id).await,
        (
            "SERVICE".into(),
            None,
            None,
            "ACTIVE".into(),
            Some("Sample sync".into()),
            false
        )
    );

    h.step(&h.b, id, &principal, Step::Suspend).await.unwrap();
    assert_eq!(h.status_of(principal.user_id).await, ("INACTIVE".into(), false));
    h.step(&h.b, id, &principal, Step::Suspend).await.unwrap();
    h.step(&h.b, id, &principal, Step::Resume).await.unwrap();
    assert_eq!(h.status_of(principal.user_id).await, ("ACTIVE".into(), false));
    h.step(&h.b, id, &principal, Step::Resume).await.unwrap();
    h.step(&h.b, id, &principal, Step::Retire).await.unwrap();
    assert_eq!(h.status_of(principal.user_id).await, ("INACTIVE".into(), true));
    h.step(&h.b, id, &principal, Step::Retire).await.unwrap();
    let kept = h
        .count(
            "SELECT count(*) FROM platform_user u JOIN profile p ON p.id = u.profile_id \
             WHERE u.tenant_id = $1 AND u.user_type = 'SERVICE'",
            &h.b,
        )
        .await;
    assert_eq!(kept, 1, "a retired principal and its profile are kept");

    // An empty display name falls back to the module id.
    let other = h
        .principal(&h.b, Uuid::now_v7(), "\u{200B}\u{0007}", &Grants::default())
        .await;
    assert_eq!(h.service_row(other.user_id).await.4.as_deref(), Some(MODULE));
}

/// C16: a retired principal never resumes and its grants never change; a retired row cannot be
/// made active behind the lifecycle's back.
#[sqlx::test(migrations = false)]
async fn a_retired_principal_never_resumes(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let id = Uuid::now_v7();
    let principal = h.principal(&h.b, id, "Sample sync", &Grants::default()).await;
    h.step(&h.b, id, &principal, Step::Retire).await.unwrap();
    let resumed = h.step(&h.b, id, &principal, Step::Resume).await.unwrap_err();
    assert!(matches!(resumed, PrincipalError::Retired), "{resumed:?}");
    let changed = h
        .set_grants(&h.b, id, &principal, &system(&["VIEW_SETUP"]))
        .await
        .unwrap_err();
    assert!(matches!(changed, PrincipalError::Retired), "{changed:?}");
    assert_eq!(h.held(principal.profile_id).await, ["API_ACCESS"]);
    let refused = h
        .write_user(&h.b, &HOST, Some(principal.user_id), json!({"status": "ACTIVE"}))
        .await;
    assert!(refused.is_err(), "{refused:?}");
    let refused = h
        .try_sql(
            "UPDATE platform_user SET status = 'ACTIVE' WHERE id = $1",
            principal.user_id,
        )
        .await
        .unwrap_err();
    assert!(refused.contains("platform_user_service_retired"), "{refused}");
    assert_eq!(h.service_row(principal.user_id).await.3, "INACTIVE");
}

/// C16, R12: `set_grants` replaces the profile's grants, and the bundle recompiles from them: the
/// principal's next request sees the new grants, with no new token.
#[sqlx::test(migrations = false)]
async fn set_grants_recompiles_the_bundle(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    h.gadgets(&h.b).await;
    let id = Uuid::now_v7();
    let read = Grants {
        objects: vec![objects(GADGETS, &[RecordAction::Read])],
        ..Grants::default()
    };
    let principal = h.principal(&h.b, id, "Sample sync", &read).await;
    h.permissions_until(&h.b, &principal, |p| p["objectPermissions"][GADGETS]["canRead"] == true)
        .await;
    let path = api_path(&h.b, GADGETS);
    let create = || Some(create_body(GADGETS, json!({"title": "made"})));
    let (status, body) = h.as_service(Method::GET, &path, &h.b, &principal, None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, body) = h.as_service(Method::POST, &path, &h.b, &principal, create()).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");

    let wider = Grants {
        system: vec!["VIEW_SETUP".into()],
        objects: vec![objects(GADGETS, &[RecordAction::Read, RecordAction::Create])],
        ..Grants::default()
    };
    h.set_grants(&h.b, id, &principal, &wider).await.unwrap();
    assert_eq!(
        h.held(principal.profile_id).await,
        ["API_ACCESS", "VIEW_SETUP", "gadgets:truetruefalsefalse"]
    );
    h.permissions_until(&h.b, &principal, |p| {
        p["objectPermissions"][GADGETS]["canCreate"] == true
    })
    .await;
    let (status, body) = h.as_service(Method::POST, &path, &h.b, &principal, create()).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");

    h.set_grants(&h.b, id, &principal, &Grants::default()).await.unwrap();
    assert_eq!(h.held(principal.profile_id).await, ["API_ACCESS"]);
    h.permissions_until(&h.b, &principal, |p| p["objectPermissions"][GADGETS]["canRead"] != true)
        .await;
    let (status, body) = h.as_service(Method::GET, &path, &h.b, &principal, None).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");

    // A name the tenant does not have, or a platform-only one, is refused whole.
    for (grants, what) in [
        (system(&["NO_SUCH_PERMISSION"]), "permission"),
        (system(&["MANAGE_TENANTS"]), "platform-only"),
        (
            Grants {
                objects: vec![objects("nothing-here", &[RecordAction::Read])],
                ..Grants::default()
            },
            "collection",
        ),
    ] {
        assert!(h.set_grants(&h.b, id, &principal, &grants).await.is_err(), "{what}");
    }
    assert_eq!(h.held(principal.profile_id).await, ["API_ACCESS"]);
}

// --- C18: what a principal cannot do ---

/// C18: a principal creates no PAT for itself, by its own token or any other, and no one mints one
/// for it.
#[sqlx::test(migrations = false)]
async fn a_principal_cannot_create_a_pat(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let principal = h
        .principal(&h.b, Uuid::now_v7(), "Sample sync", &Grants::default())
        .await;
    let own = format!("/{}/api/me/tokens", h.b.slug);
    let (status, body) = h
        .as_service(Method::POST, &own, &h.b, &principal, Some(mint_body("own")))
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(detail(&body), core_authz::pats::MINT_NEEDS_SESSION_DETAIL, "{body}");
    // Even on an `oidc` assertion (a forged session), core refuses a SERVICE owner.
    let (status, body) = h
        .call(
            Method::POST,
            &own,
            &h.b,
            Some(principal.user_id),
            Some(mint_body("forged")),
        )
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    // The tenant's admin, on a session, mints none for it.
    let admin_route = format!("/{}/api/admin/users/{}/tokens", h.b.slug, principal.user_id);
    let (status, body) = h
        .call(
            Method::POST,
            &admin_route,
            &h.b,
            Some(h.b.admin),
            Some(mint_body("for it")),
        )
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(detail(&body), core_identity_data::pats::SERVICE_DETAIL, "{body}");
    let held = h
        .count(
            "SELECT count(*) FROM personal_access_token t JOIN platform_user u ON u.id = t.user_id \
             WHERE u.tenant_id = $1 AND u.user_type = 'SERVICE'",
            &h.b,
        )
        .await;
    assert_eq!(held, 0);
}

/// C18, B1: a principal mints no PAT for another user on either route, with `MANAGE_USERS` held by
/// a grant or the users collection's write actions held by a data action (`MODIFY_ALL_DATA`).
/// Slice 03's consent refuses both (`serviceGrantable: false`, no write action on a system
/// collection); this is the defence behind it.
#[sqlx::test(migrations = false)]
async fn a_principal_cannot_mint_a_pat_for_another_user(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let member = h.user(&h.b, "member@tenant-b.example.com", "Standard User").await;
    let by_grant = h
        .principal(&h.b, Uuid::now_v7(), "By grant", &system(&["MANAGE_USERS"]))
        .await;
    let by_data_action = h
        .principal(
            &h.b,
            Uuid::now_v7(),
            "By data action",
            &system(&["MODIFY_ALL_DATA", "VIEW_ALL_DATA"]),
        )
        .await;
    for principal in [&by_grant, &by_data_action] {
        for target in [member, h.b.admin] {
            for path in [
                format!("/{}/api/admin/users/{target}/tokens", h.b.slug),
                format!("/{}/api/me/tokens", h.b.slug),
            ] {
                let (status, body) = h
                    .as_service(Method::POST, &path, &h.b, principal, Some(mint_body("probe")))
                    .await;
                assert_eq!(status, StatusCode::FORBIDDEN, "{path}: {body}");
            }
        }
    }
    let minted = h
        .count(
            "SELECT count(*) FROM personal_access_token t JOIN platform_user u ON u.id = t.user_id WHERE u.tenant_id = $1",
            &h.b,
        )
        .await;
    assert_eq!(minted, 0);
}

/// C18: a principal never holds the platform-admin grant: the grant's validator refuses it, and
/// the table's trigger refuses a row written behind it.
#[sqlx::test(migrations = false)]
async fn a_principal_cannot_hold_platform_admin(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let principal = h
        .principal(&h.b, Uuid::now_v7(), "Sample sync", &Grants::default())
        .await;
    let grant = json!({"data": {"type": "platform-admins", "attributes": {
        "granteeTenantId": h.b.uuid(), "granteeUserId": principal.user_id}}});
    let (status, body) = h
        .call(
            Method::POST,
            &admin_path(&h.a, "platform-admins"),
            &h.a,
            Some(h.a.admin),
            Some(grant),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");

    let mut tx = h.db.begin_platform("test-bootstrap").await.unwrap();
    let granted = grant_platform_admin(&h.emitter, &mut tx, h.b.id, principal.user_id).await;
    assert!(granted.is_err());
    tx.rollback().await.unwrap();

    let mut admin = h.tdb.admin().await;
    let refused = sqlx::query(
        "INSERT INTO platform_admin (id, grantee_tenant_id, grantee_user_id) VALUES (gen_random_uuid(), $1, $2)",
    )
    .bind(h.b.uuid())
    .bind(principal.user_id)
    .execute(&mut admin)
    .await
    .unwrap_err();
    assert!(refused.to_string().contains("platform-admin grant"), "{refused}");
    let held = h
        .count(
            "SELECT count(*) FROM platform_admin WHERE grantee_tenant_id = $1 AND revoked_at IS NULL",
            &h.b,
        )
        .await;
    assert_eq!(held, 0);
}

/// C18, README design call 5: a principal never opens the realtime socket. The edge answers
/// `403` (C23); core holds behind it: an assertion with a socket's credential claims needs `amr`
/// `oidc` (kn-service), and one without them carries no credential, so either handshake is
/// `401`. A user's session opens it.
#[sqlx::test(migrations = false)]
async fn a_principal_cannot_open_the_realtime_socket(pool: PgPoolOptions, connect: PgConnectOptions) {
    use tokio_tungstenite::tungstenite::{self, client::IntoClientRequest as _};

    let h = Harness::new(pool, connect).await;
    let principal = h
        .principal(&h.b, Uuid::now_v7(), "Sample sync", &Grants::default())
        .await;
    let path = format!("/{}/ws/realtime", h.b.slug);
    let open = |user: Uuid, amr: &str, credential: bool| {
        let now = jiff::Timestamp::now().as_second();
        let mut claims = json!({
            "iss": kn_service::assertion::ISSUER, "aud": crate::AUDIENCE, "iat": now, "exp": now + 30,
            "tid": h.b.uuid(), "sub": user, "amr": amr, "htm": "GET", "htu": path,
        });
        if credential {
            claims["cexp"] = json!(now + 3600);
            claims["cjti"] = json!(Uuid::now_v7().to_string());
        }
        let assertion = h.running.sign_bound(&claims);
        let mut request = format!("ws://{}{path}", h.running.addr).into_client_request().unwrap();
        let headers = request.headers_mut();
        headers.insert(kn_service::assertion::HEADER, assertion.parse().unwrap());
        headers.insert("sec-websocket-protocol", "kn.realtime.v1".parse().unwrap());
        tokio_tungstenite::connect_async(request)
    };
    for credential in [true, false] {
        let refused = open(principal.user_id, SERVICE, credential).await.unwrap_err();
        let tungstenite::Error::Http(response) = refused else {
            panic!("not an HTTP refusal: {refused:?}")
        };
        assert_eq!(
            response.status(),
            StatusCode::UNAUTHORIZED,
            "credential claims: {credential}"
        );
    }
    let (mut ws, _) = open(h.b.admin, "oidc", true).await.unwrap();
    ws.close(None).await.unwrap();
}

// --- C24, C25: invalidation and audit ---

/// C24: suspend and retire set the principal `INACTIVE` and enqueue `kn.inval.principal.<userId>`
/// in their transaction; resume enqueues it too, and a no-op step enqueues nothing.
#[sqlx::test(migrations = false)]
async fn suspend_and_retire_enqueue_principal_inval(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let id = Uuid::now_v7();
    let principal = h.principal(&h.b, id, "Sample sync", &Grants::default()).await;
    assert_eq!(h.step(&h.b, id, &principal, Step::Suspend).await.unwrap(), 1);
    assert_eq!(h.step(&h.b, id, &principal, Step::Suspend).await.unwrap(), 0, "a no-op");
    assert_eq!(h.step(&h.b, id, &principal, Step::Resume).await.unwrap(), 1);
    assert_eq!(h.step(&h.b, id, &principal, Step::Retire).await.unwrap(), 1);
    assert_eq!(h.step(&h.b, id, &principal, Step::Retire).await.unwrap(), 0, "a no-op");
}

/// C25: each step is one `module-principal.*` entry about the principal, as the module host
/// (`system`), correlated by the install's request; grant names leave `API_ACCESS` out.
#[sqlx::test(migrations = false)]
async fn lifecycle_is_audited(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    h.gadgets(&h.b).await;
    let id = Uuid::now_v7();
    let principal = h.principal(&h.b, id, "Sample sync", &system(&["VIEW_SETUP"])).await;
    let wider = Grants {
        system: vec!["VIEW_SETUP".into()],
        objects: vec![objects(GADGETS, &[RecordAction::Edit, RecordAction::Read])],
        ..Grants::default()
    };
    h.set_grants(&h.b, id, &principal, &wider).await.unwrap();
    h.set_grants(&h.b, id, &principal, &wider).await.unwrap(); // unchanged: no entry
    h.step(&h.b, id, &principal, Step::Suspend).await.unwrap();
    h.step(&h.b, id, &principal, Step::Resume).await.unwrap();
    h.step(&h.b, id, &principal, Step::Retire).await.unwrap();
    let rows = h.audit_rows(&h.b, principal.user_id, 5).await;
    let types: Vec<&str> = rows.iter().map(|r| r.0.as_str()).collect();
    assert_eq!(
        types,
        [
            "module-principal.created",
            "module-principal.grants-changed",
            "module-principal.suspended",
            "module-principal.resumed",
            "module-principal.retired",
        ]
    );
    for (_, actor, correlation, details) in &rows {
        assert_eq!(actor, "system");
        assert_eq!(correlation.as_deref(), Some(CORRELATION));
        assert_eq!(details["installId"], json!(id));
    }
    let created = &rows[0].3;
    assert_eq!(created["moduleId"], MODULE);
    assert_eq!(created["profileId"], json!(principal.profile_id));
    assert_eq!(created["grants"], json!(["system:VIEW_SETUP"]));
    let changed = &rows[1].3;
    assert_eq!(changed["added"], json!(["object:gadgets:read,edit"]));
    assert_eq!(changed["removed"], json!([]));
    assert!(!rows.iter().any(|r| r.3.to_string().contains("API_ACCESS")));
}

// --- Kn-dev spec p5/01 C6: the delegation profile ---

const DELEGATING: &str = "acc-delegating";

impl Harness {
    /// The delegation profile of install `id` of `tenant` with `grants`, created (`profile`
    /// `None`) or rewritten as the module host, committed; its id.
    async fn delegation(&self, tenant: &T, id: Uuid, profile: Option<Uuid>, grants: &Grants) -> Uuid {
        let mut tx = self
            .db
            .begin_tenant(&self.scope(tenant).await, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
        let done = self
            .principals()
            .set_delegated_grants(&mut tx, &install(id), profile, grants)
            .await
            .unwrap();
        self.emitter.outbox().commit(tx, done.pending).await.unwrap();
        done.value
    }

    /// `(servicePrincipal, delegation, name)` of profile `id`.
    async fn profile_flags(&self, id: Uuid) -> (bool, bool, String) {
        let mut admin = self.tdb.admin().await;
        sqlx::query_as("SELECT service_principal, delegation, name FROM profile WHERE id = $1")
            .bind(id)
            .fetch_one(&mut admin)
            .await
            .unwrap()
    }

    /// The users holding profile `id`.
    async fn holders(&self, id: Uuid) -> i64 {
        let mut admin = self.tdb.admin().await;
        sqlx::query_scalar("SELECT count(*) FROM platform_user WHERE profile_id = $1")
            .bind(id)
            .fetch_one(&mut admin)
            .await
            .unwrap()
    }
}

/// A validation refusal at `profileId` with the code `VALIDATION_FAILED`.
fn refused_as_unheld(error: &WriteError) {
    let WriteError::Validation(errors) = error else {
        panic!("not a validation refusal: {error:?}");
    };
    assert!(
        errors.iter().any(|e| e.field.as_deref() == Some("profileId")
            && e.code.as_deref() == Some(core_metadata::error::VALIDATION_FAILED)),
        "{errors:?}"
    );
}

/// An install of [`DELEGATING`] with one acting route and the delegated grant `MANAGE_LISTVIEWS`,
/// in tenant `b`: the fixture, the install and its principal.
async fn delegating_install(
    pool: PgPoolOptions,
    connect: PgConnectOptions,
) -> (super::module_installs::Fixture, Uuid, Uuid) {
    let routes = json!({ "formatVersion": 1, "routes": [{
        "key": "act", "path": "/act", "methods": ["GET"],
        "auth": "required", "permission": "API_ACCESS", "actsFor": "caller"
    }]});
    let version = super::module_installs::Version {
        id: DELEGATING,
        version: "1.0.0",
        files: vec![json!({ "path": "module-routes.json", "content": routes.to_string() })],
        permissions: json!({
            "system": [], "objects": [], "fields": [],
            "delegated": { "system": ["MANAGE_LISTVIEWS"], "objects": [], "fields": [] }
        }),
    };
    let f = super::module_installs::Fixture::new(pool, connect, &[]).await;
    let stored = f.stored(&version).await;
    let (install, _) = f.install(&stored).await;
    let row = f.settled(install).await;
    assert_eq!(row.status, "active", "{row:?}");
    (f, install, row.principal)
}

/// The install's `delegation_profile_id`.
async fn delegation_profile_of(h: &Harness, install: Uuid) -> Option<Uuid> {
    let mut admin = h.tdb.admin().await;
    sqlx::query_scalar("SELECT delegation_profile_id FROM tenant_module WHERE id = $1")
        .bind(install)
        .fetch_optional(&mut admin)
        .await
        .unwrap()
        .flatten()
}

/// C6: a delegation profile is held by no user: the table's trigger refuses it under any writer,
/// and the `users` write path refuses it with `VALIDATION_FAILED` for every actor, the module
/// host and the install's own principal included.
#[sqlx::test(migrations = false)]
async fn delegation_profile_has_no_holder(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let id = Uuid::now_v7();
    let principal = h.principal(&h.b, id, "Sample sync", &Grants::default()).await;
    let profile = h.delegation(&h.b, id, None, &system(&["MANAGE_LISTVIEWS"])).await;
    assert_eq!(
        h.profile_flags(profile).await,
        (true, true, format!("module-{id}-delegated"))
    );
    assert_eq!(h.held(profile).await, ["API_ACCESS", "MANAGE_LISTVIEWS"]);
    let member = h.user(&h.b, "member@tenant-b.example.com", "Standard User").await;

    // The trigger, below every write path.
    for user in [member, principal.user_id] {
        let mut admin = h.tdb.admin().await;
        let refused =
            sqlx::query("SELECT kn_test.root_profile((SELECT tenant_id FROM platform_user WHERE id = $2), $2, $1)")
                .bind(profile)
                .bind(user)
                .execute(&mut admin)
                .await
                .unwrap_err()
                .to_string();
        assert!(refused.contains("a delegation profile is held by no user"), "{refused}");
    }

    // The `users` write path: an API caller, a platform writer and the module host.
    let (status, body) = h
        .patch(
            &h.b,
            h.b.admin,
            "users",
            &member.to_string(),
            json!({"profileId": profile}),
        )
        .await;
    assert_eq!(
        (status, code(&body)),
        (StatusCode::BAD_REQUEST, "VALIDATION_FAILED"),
        "{body}"
    );
    let (status, body) = h
        .post(
            &h.b,
            h.b.admin,
            "users",
            json!({"email": "new@tenant-b.example.com", "profileId": profile}),
        )
        .await;
    assert_eq!(
        (status, code(&body)),
        (StatusCode::BAD_REQUEST, "VALIDATION_FAILED"),
        "{body}"
    );
    let refused = h
        .write_user(&h.b, &PLATFORM, Some(member), json!({"profileId": profile}))
        .await
        .unwrap_err();
    refused_as_unheld(&refused);
    let refused = h
        .write_user(&h.b, &HOST, Some(principal.user_id), json!({"profileId": profile}))
        .await
        .unwrap_err();
    refused_as_unheld(&refused);
    let second = json!({"userType": "SERVICE", "firstName": "Second", "status": "ACTIVE", "profileId": profile});
    let refused = h.write_user(&h.b, &HOST, None, second).await.unwrap_err();
    refused_as_unheld(&refused);
    assert_eq!(h.holders(profile).await, 0);
}

/// C6: only `PlatformWriter::MODULE_HOST` writes the delegation profile and its grants: a
/// tenant's admin (a platform admin too) and another platform writer are refused, and its flag is
/// system-maintained.
#[sqlx::test(migrations = false)]
async fn only_module_host_writes_the_delegation_profile(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let id = Uuid::now_v7();
    h.principal(&h.a, id, "Sample sync", &Grants::default()).await;
    let profile = h.delegation(&h.a, id, None, &system(&["MANAGE_LISTVIEWS"])).await;
    let admin = h.a.admin; // the tenant's admin and a platform admin
    let path = profile.to_string();
    for change in [json!({"description": "taken over"}), json!({"name": "Renamed"})] {
        let (status, body) = h.patch(&h.a, admin, "profiles", &path, change).await;
        managed(status, &body);
    }
    let (status, body) = h.delete(&h.a, admin, "profiles", &path).await;
    managed(status, &body);
    let (status, body) = h
        .patch(&h.a, admin, "profiles", &path, json!({"delegation": false}))
        .await;
    assert_eq!(
        (status, code(&body)),
        (StatusCode::BAD_REQUEST, "systemMaintained"),
        "{body}"
    );
    let (status, body) = h
        .post(
            &h.a,
            admin,
            "profiles",
            json!({"name": "Pretender", "delegation": true}),
        )
        .await;
    assert_eq!(
        (status, code(&body)),
        (StatusCode::BAD_REQUEST, "systemMaintained"),
        "{body}"
    );
    // Its grant rows.
    let (status, body) = h
        .post(
            &h.a,
            admin,
            "profile-system-permissions",
            json!({"profileId": profile, "permissionName": "VIEW_SETUP"}),
        )
        .await;
    managed(status, &body);
    let grant: Uuid = {
        let mut sql = h.tdb.admin().await;
        sqlx::query_scalar(
            "SELECT id FROM profile_system_permission WHERE profile_id = $1 AND permission_name = 'MANAGE_LISTVIEWS'",
        )
        .bind(profile)
        .fetch_one(&mut sql)
        .await
        .unwrap()
    };
    let (status, body) = h
        .delete(&h.a, admin, "profile-system-permissions", &grant.to_string())
        .await;
    managed(status, &body);
    // Another platform writer through the pipeline.
    let mut tx =
        h.db.begin_tenant(&h.scope(&h.a).await, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    let request = Request::testing(&PLATFORM, None, None);
    let refused = h
        .pipeline
        .delete(
            &mut Tx::Tenant(&mut tx),
            &request,
            h.registry.get("profile-system-permissions").unwrap(),
            grant,
            true,
        )
        .await
        .unwrap_err();
    refused_as_managed(&refused);
    tx.rollback().await.unwrap();
    assert_eq!(h.held(profile).await, ["API_ACCESS", "MANAGE_LISTVIEWS"]);
    // The module host rewrites it.
    let again = h.delegation(&h.a, id, Some(profile), &system(&["VIEW_SETUP"])).await;
    assert_eq!(again, profile);
    assert_eq!(h.held(profile).await, ["API_ACCESS", "VIEW_SETUP"]);
    let delegation_profiles = h
        .count("SELECT count(*) FROM profile WHERE tenant_id = $1 AND delegation", &h.a)
        .await;
    assert_eq!(delegation_profiles, 1);
}

/// C6: an uninstall retires the delegation profile with the principal: its delegated grants go,
/// no user holds it, and the principal read no longer names it.
#[sqlx::test(migrations = false)]
async fn uninstall_retires_the_delegation_profile(pool: PgPoolOptions, connect: PgConnectOptions) {
    let (f, install, principal) = delegating_install(pool, connect).await;
    let h = &f.h;
    let profile = delegation_profile_of(h, install)
        .await
        .expect("the install's delegation profile");
    assert_eq!(h.held(profile).await, ["API_ACCESS", "MANAGE_LISTVIEWS"]);
    f.applied(&super::module_installs::uninstall_of(install, true), true)
        .await;
    assert!(f.row(install).await.is_none(), "the install is gone");
    let left = h.held(profile).await;
    assert!(
        left.iter().all(|grant| grant == "API_ACCESS"),
        "the delegated grants outlived the uninstall: {left:?}"
    );
    assert_eq!(h.holders(profile).await, 0);
    assert_eq!(
        h.status_of(principal).await,
        ("INACTIVE".to_owned(), true),
        "the principal is retired"
    );
    let path = format!("/internal/principals/{}/{principal}", h.b.uuid());
    let (code, body) = h.internal(Method::GET, &path, Some(TOKEN), None).await;
    assert_eq!(code, StatusCode::OK, "{body}");
    assert!(body["tenantModuleId"].is_null(), "{body}");
    assert!(body["delegationProfileId"].is_null(), "{body}");
}

/// C6, C8 (9): `/internal/principals/{tenantId}/{id}` answers a `SERVICE` row's
/// `tenantModuleId` and `delegationProfileId`, and null for any other user.
#[sqlx::test(migrations = false)]
async fn principal_read_answers_delegation_profile_id(pool: PgPoolOptions, connect: PgConnectOptions) {
    let (f, install, principal) = delegating_install(pool, connect).await;
    let h = &f.h;
    let profile = delegation_profile_of(h, install)
        .await
        .expect("the install's delegation profile");
    let path = format!("/internal/principals/{}/{principal}", h.b.uuid());
    let (status, body) = h.internal(Method::GET, &path, Some(TOKEN), None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["userType"], "SERVICE", "{body}");
    assert_eq!(body["tenantModuleId"], json!(install), "{body}");
    assert_eq!(body["delegationProfileId"], json!(profile), "{body}");
    assert_ne!(
        body["profileId"],
        json!(profile),
        "the principal never holds it: {body}"
    );
    let path = format!("/internal/principals/{}/{}", h.b.uuid(), h.b.admin);
    let (status, body) = h.internal(Method::GET, &path, Some(TOKEN), None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(body["tenantModuleId"].is_null(), "{body}");
    assert!(body["delegationProfileId"].is_null(), "{body}");
}
