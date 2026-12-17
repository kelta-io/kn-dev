//! Kn-dev spec p5/11 (the headless portal) on the core process as `serve` wires it: kn-identity's
//! three portal-signup routes (`POST /internal/tenants/{tenantId}/portal-signups`, `…/{userId}/activation`,
//! `…/expired`), the connected-app portal fields and their session rule, and the profile guards
//! that keep a signup profile below setup grade.

use super::apply_prereqs::pat;
use super::system_calls::{identity, system_call};
use super::*;

const OFF: &str = "PORTAL_SIGNUP_OFF";
const TAKEN: &str = "PORTAL_SIGNUP_EMAIL_TAKEN";
const NOT_PENDING: &str = "PORTAL_SIGNUP_NOT_PENDING";
const PENDING_LIMIT: &str = "PORTAL_SIGNUP_PENDING_LIMIT";

async fn harness(pool: PgPoolOptions, connect: PgConnectOptions, platform: &[(&str, &str)]) -> Harness {
    let (identity, _) = identity().await;
    Harness::with_identity(
        pool,
        connect,
        platform,
        identity,
        core_modules::native::NativeAddresses::none(),
    )
    .await
}

/// One call to `path` with `token` and, when `call` names one, a fresh system call for this body.
async fn post(
    h: &Harness,
    path: &str,
    token: Option<&str>,
    call: Option<(&str, Uuid)>,
    body: &Value,
) -> (StatusCode, Value) {
    let bytes = body.to_string().into_bytes();
    let mut request = h
        .http
        .post(h.running.url(path))
        .header("content-type", "application/json")
        .body(bytes.clone());
    if let Some(token) = token {
        request = request.bearer_auth(token);
    }
    if let Some((module, tenant)) = call {
        request = request.header("kn-system-call", system_call(module, tenant, &bytes, Uuid::new_v4()));
    }
    read(request.send().await.unwrap()).await
}

fn signups(tenant: &T) -> String {
    format!("/internal/tenants/{}/portal-signups", tenant.uuid())
}

/// A self-signup app of `tenant`, its signup profile `profile` (none: the default); its client id.
async fn app(h: &Harness, tenant: &T, name: &str, profile: Option<&str>) -> String {
    let mut attributes = json!({
        "name": name, "clientType": "public", "grantTypes": ["authorization_code"],
        "scopes": ["openid"], "redirectUris": ["https://portal.example.com/cb"],
        "signInLinks": true, "selfSignup": true,
    });
    if let Some(profile) = profile {
        attributes["signupProfile"] = json!(profile);
    }
    let (status, body) = h.post(tenant, tenant.admin, "connected-apps", attributes).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    body["data"]["attributes"]["clientId"].as_str().unwrap().to_owned()
}

/// A profile of `a` with `API_ACCESS` only: eligible as a signup profile.
async fn member_profile(h: &Harness, name: &str) -> String {
    let admin = h.a.admin;
    let (status, body) = h.post(&h.a, admin, "profiles", json!({"name": name})).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let profile = body["data"]["id"].as_str().unwrap().to_owned();
    let grant = json!({"profileId": profile, "permissionName": "API_ACCESS"});
    let (status, body) = h.post(&h.a, admin, "profile-system-permissions", grant).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    profile
}

fn in_an_hour() -> String {
    (jiff::Timestamp::now() + jiff::SignedDuration::from_secs(3600)).to_string()
}

/// kn-identity's signup call for `tenant`.
async fn signup(h: &Harness, tenant: &T, client: &str, email: &str, first: &str) -> (StatusCode, Value) {
    let body = json!({"clientId": client, "email": email, "firstName": first, "lastName": "Member",
        "expiresAt": in_an_hour()});
    post(
        h,
        &signups(tenant),
        Some(TOKEN),
        Some(("kn-identity", tenant.uuid())),
        &body,
    )
    .await
}

async fn activate(
    h: &Harness,
    tenant: &T,
    user: &str,
    client: &str,
    email: &str,
    generation: &str,
) -> (StatusCode, Value) {
    let path = format!("{}/{user}/activation", signups(tenant));
    let body = json!({"email": email, "clientId": client, "subjectGeneration": generation});
    post(h, &path, Some(TOKEN), Some(("kn-identity", tenant.uuid())), &body).await
}

async fn expired(h: &Harness, tenant: &T) -> (StatusCode, Value) {
    let path = format!("{}/expired", signups(tenant));
    post(h, &path, Some(TOKEN), Some(("kn-identity", tenant.uuid())), &json!({})).await
}

/// Moves `user`'s link into the past.
async fn expire(h: &Harness, tenant: &T, user: &str) {
    h.execute(
        "UPDATE platform_user SET signup_pending_until = now() - interval '1 minute' WHERE tenant_id = $1 AND id = $2",
        tenant.uuid(),
        crate::testing::parse_any(user).unwrap(),
    )
    .await;
}

/// `(status, email, first_name, profile name, signup_pending_until, email_verified_at)`.
type Row = (
    String,
    Option<String>,
    Option<String>,
    String,
    Option<String>,
    Option<String>,
);

async fn row(h: &Harness, tenant: &T, user: &str) -> Row {
    let mut admin = h.tdb.admin().await;
    sqlx::query_as(
        "SELECT u.status, u.email, u.first_name, p.name, u.signup_pending_until::text, u.email_verified_at::text \
         FROM platform_user u JOIN profile p ON p.tenant_id = u.tenant_id AND p.id = u.profile_id \
         WHERE u.tenant_id = $1 AND u.id = $2::uuid",
    )
    .bind(tenant.uuid())
    .bind(user)
    .fetch_one(&mut admin)
    .await
    .unwrap()
}

fn id(body: &Value) -> String {
    body["userId"].as_str().unwrap_or_else(|| panic!("{body}")).to_owned()
}

/// C9: only kn-identity's system call for the path's tenant reaches the routes: no token is
/// `401`; the token alone, another module's call and a call for another tenant are `403`.
#[sqlx::test(migrations = false)]
async fn only_kn_identity_may_call(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = harness(pool, connect, &[]).await;
    let a = &h.a;
    let client = app(&h, a, "portal", None).await;
    let body = json!({"clientId": client, "email": "new@tenant-a.example.com", "expiresAt": in_an_hour()});
    let path = signups(a);
    let (status, _) = post(&h, &path, None, Some(("kn-identity", a.uuid())), &body).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let (status, _) = post(&h, &path, Some(TOKEN), None, &body).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "the token names no caller");
    let (status, _) = post(&h, &path, Some(TOKEN), Some(("kn-notify", a.uuid())), &body).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "another module");
    let (status, _) = post(&h, &path, Some(TOKEN), Some(("kn-identity", h.b.uuid())), &body).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "the call's tenant is not the path's");
    let expired_path = format!("{path}/expired");
    let (status, _) = post(
        &h,
        &expired_path,
        Some(TOKEN),
        Some(("kn-notify", a.uuid())),
        &json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, body) = post(&h, &path, Some(TOKEN), Some(("kn-identity", a.uuid())), &body).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");

    // An app without self-signup, or none: `409 PORTAL_SIGNUP_OFF`.
    let (status, body) = signup(&h, a, "kca_00000000000000000000000000", "x@tenant-a.example.com", "X").await;
    assert_eq!((status, code(&body)), (StatusCode::CONFLICT, OFF), "{body}");
    // A body that is not the contract's: `400`.
    let extra =
        json!({"clientId": client, "email": "y@tenant-a.example.com", "expiresAt": in_an_hour(), "profileId": "x"});
    let (status, body) = post(&h, &signups(a), Some(TOKEN), Some(("kn-identity", a.uuid())), &extra).await;
    assert_eq!(
        (status, code(&body)),
        (StatusCode::BAD_REQUEST, "INVALID_PAYLOAD"),
        "{body}"
    );
}

/// C6: a new signup is a `PORTAL`, `PENDING_ACTIVATION` user on the app's signup profile with
/// `signupPendingUntil`; a repeat for the same pending address takes the newer app's profile and
/// names (`200`); another user's address is `409 PORTAL_SIGNUP_EMAIL_TAKEN`.
#[sqlx::test(migrations = false)]
async fn a_repeat_signup_takes_the_new_apps_profile_and_names(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = harness(pool, connect, &[]).await;
    let a = &h.a;
    member_profile(&h, "Members").await;
    let first = app(&h, a, "portal", None).await;
    let second = app(&h, a, "members", Some("Members")).await;

    let (status, body) = signup(&h, a, &first, "Ann@Tenant-A.example.com", "Ann").await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let user = id(&body);
    assert!(body["subjectGeneration"].is_string(), "{body}");
    let (state, email, name, profile, pending, verified) = row(&h, a, &user).await;
    assert_eq!(
        (state.as_str(), email.as_deref(), name.as_deref(), profile.as_str()),
        (
            "PENDING_ACTIVATION",
            Some("ann@tenant-a.example.com"),
            Some("Ann"),
            "Portal User"
        )
    );
    assert!(pending.is_some() && verified.is_none());

    let (status, body) = signup(&h, a, &second, "ann@tenant-a.example.com", "Annie").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(id(&body), user, "the same row");
    let (_, _, name, profile, _, _) = row(&h, a, &user).await;
    assert_eq!((name.as_deref(), profile.as_str()), (Some("Annie"), "Members"));

    let (status, body) = signup(&h, a, &first, "admin@tenant-a.example.com", "Admin").await;
    assert_eq!((status, code(&body)), (StatusCode::CONFLICT, TAKEN), "{body}");
}

/// C6: a repeat moves the link only up to `created_at + max-pending-seconds`, never past it.
#[sqlx::test(migrations = false)]
async fn repeats_never_extend_past_the_lifetime_bound(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = harness(pool, connect, &[]).await;
    let a = &h.a;
    let client = app(&h, a, "portal", None).await;
    let (status, body) = signup(&h, a, &client, "bea@tenant-a.example.com", "Bea").await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let user = id(&body);
    // The row is almost a day old: the default lifetime (86400 s) leaves about 400 s.
    h.execute(
        "UPDATE platform_user SET created_at = now() - interval '86000 seconds' WHERE tenant_id = $1 AND id = $2",
        a.uuid(),
        crate::testing::parse_any(&user).unwrap(),
    )
    .await;
    let (status, body) = signup(&h, a, &client, "bea@tenant-a.example.com", "Bea").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let mut admin = h.tdb.admin().await;
    let left: f64 = sqlx::query_scalar(
        "SELECT extract(epoch FROM signup_pending_until - now())::float8 FROM platform_user WHERE tenant_id = $1 AND id = $2::uuid",
    )
    .bind(a.uuid())
    .bind(&user)
    .fetch_one(&mut admin)
    .await
    .unwrap();
    assert!(left > 0.0 && left <= 400.0, "the bound holds the link: {left}");
}

/// C6: an expired signup holds no seat of `quota.max-portal-users`; the next signup takes it.
#[sqlx::test(migrations = false)]
async fn an_expired_signup_holds_no_seat(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = harness(pool, connect, &[("quota.max-portal-users", "1")]).await;
    let a = &h.a;
    let client = app(&h, a, "portal", None).await;
    let (status, body) = signup(&h, a, &client, "cai@tenant-a.example.com", "Cai").await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let first = id(&body);
    let (status, body) = signup(&h, a, &client, "dee@tenant-a.example.com", "Dee").await;
    assert_eq!((status, code(&body)), (StatusCode::CONFLICT, PENDING_LIMIT), "{body}");
    expire(&h, a, &first).await;
    let (status, body) = signup(&h, a, &client, "dee@tenant-a.example.com", "Dee").await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
}

/// C6: more than `identity.portal-signup.max-pending` unexpired signups: `409
/// PORTAL_SIGNUP_PENDING_LIMIT`, nothing written.
#[sqlx::test(migrations = false)]
async fn the_pending_limit_refuses(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = harness(pool, connect, &[("identity.portal-signup.max-pending", "1")]).await;
    let a = &h.a;
    let client = app(&h, a, "portal", None).await;
    let (status, body) = signup(&h, a, &client, "eve@tenant-a.example.com", "Eve").await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let (status, body) = signup(&h, a, &client, "fay@tenant-a.example.com", "Fay").await;
    assert_eq!((status, code(&body)), (StatusCode::CONFLICT, PENDING_LIMIT), "{body}");
    let mut admin = h.tdb.admin().await;
    let rows: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM platform_user WHERE tenant_id = $1 AND email = 'fay@tenant-a.example.com'",
    )
    .bind(a.uuid())
    .fetch_one(&mut admin)
    .await
    .unwrap();
    assert_eq!(rows, 0);
}

/// C6, C10: the next signup anonymizes expired signups first; the cleanup route does the rest
/// in batches and answers `{anonymized, more}`.
#[sqlx::test(migrations = false)]
async fn the_next_signup_anonymizes_expired_signups(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = harness(pool, connect, &[]).await;
    let a = &h.a;
    let client = app(&h, a, "portal", None).await;
    let (_, body) = signup(&h, a, &client, "gus@tenant-a.example.com", "Gus").await;
    let gus = id(&body);
    expire(&h, a, &gus).await;
    let (status, body) = signup(&h, a, &client, "hal@tenant-a.example.com", "Hal").await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let hal = id(&body);
    let (state, email, name, _, pending, _) = row(&h, a, &gus).await;
    assert_eq!(
        (state.as_str(), email, name, pending),
        ("ANONYMIZED", None, None, None),
        "the expired signup is anonymized"
    );

    // The cleanup route: Hal's expired row, then nothing.
    expire(&h, a, &hal).await;
    let (status, body) = expired(&h, a).await;
    assert_eq!(
        (status, body.clone()),
        (StatusCode::OK, json!({"anonymized": 1, "more": false})),
        "{body}"
    );
    assert_eq!(row(&h, a, &hal).await.0, "ANONYMIZED");
    let (status, body) = expired(&h, a).await;
    assert_eq!(
        (status, body),
        (StatusCode::OK, json!({"anonymized": 0, "more": false}))
    );
    // An anonymized address is free again.
    let (status, body) = signup(&h, a, &client, "gus@tenant-a.example.com", "Gus").await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
}

/// C7: an activation of a pending signup sets `ACTIVE`, `emailVerifiedAt` and clears
/// `signupPendingUntil` (`activated: true`); the same call again is `activated: false`; an
/// expired link or another email is `409 PORTAL_SIGNUP_NOT_PENDING`; an unknown user `404`.
#[sqlx::test(migrations = false)]
async fn activation_is_idempotent_and_refuses_expired(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = harness(pool, connect, &[]).await;
    let a = &h.a;
    let client = app(&h, a, "portal", None).await;
    let (_, body) = signup(&h, a, &client, "ida@tenant-a.example.com", "Ida").await;
    let (user, generation) = (id(&body), body["subjectGeneration"].as_str().unwrap().to_owned());

    let (status, body) = activate(&h, a, &user, &client, "other@tenant-a.example.com", &generation).await;
    assert_eq!((status, code(&body)), (StatusCode::CONFLICT, NOT_PENDING), "{body}");

    let (status, body) = activate(&h, a, &user, &client, "ida@tenant-a.example.com", &generation).await;
    assert_eq!(
        (status, body["activated"].clone()),
        (StatusCode::OK, json!(true)),
        "{body}"
    );
    let after = body["subjectGeneration"].as_str().unwrap().to_owned();
    let (state, _, _, _, pending, verified) = row(&h, a, &user).await;
    assert_eq!(
        (state.as_str(), pending.is_none(), verified.is_some()),
        ("ACTIVE", true, true)
    );

    let (status, body) = activate(&h, a, &user, &client, "ida@tenant-a.example.com", &generation).await;
    assert_eq!(
        (status, body["activated"].clone(), body["subjectGeneration"].as_str()),
        (StatusCode::OK, json!(false), Some(after.as_str())),
        "{body}"
    );

    let (_, body) = signup(&h, a, &client, "jo@tenant-a.example.com", "Jo").await;
    let (late, generation) = (id(&body), body["subjectGeneration"].as_str().unwrap().to_owned());
    expire(&h, a, &late).await;
    let (status, body) = activate(&h, a, &late, &client, "jo@tenant-a.example.com", &generation).await;
    assert_eq!((status, code(&body)), (StatusCode::CONFLICT, NOT_PENDING), "{body}");
    assert_eq!(row(&h, a, &late).await.0, "PENDING_ACTIVATION");

    let (status, _) = activate(
        &h,
        a,
        &Uuid::now_v7().to_string(),
        &client,
        "jo@tenant-a.example.com",
        &generation,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

/// C5: the signup profile is checked again at create: one that gained a setup-grade grant
/// behind the API's back makes the app's signup `409 PORTAL_SIGNUP_OFF`, nothing written.
#[sqlx::test(migrations = false)]
async fn the_signup_profile_is_rechecked_at_create(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = harness(pool, connect, &[]).await;
    let a = &h.a;
    let profile = member_profile(&h, "Members").await;
    let client = app(&h, a, "members", Some("Members")).await;
    h.execute(
        "INSERT INTO profile_system_permission (id, tenant_id, profile_id, permission_name, updated_at) \
         VALUES (gen_random_uuid(), $1, $2, 'MANAGE_USERS', now())",
        a.uuid(),
        crate::testing::parse_any(&profile).unwrap(),
    )
    .await;
    let (status, body) = signup(&h, a, &client, "kim@tenant-a.example.com", "Kim").await;
    assert_eq!((status, code(&body)), (StatusCode::CONFLICT, OFF), "{body}");
    let mut admin = h.tdb.admin().await;
    let rows: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM platform_user WHERE tenant_id = $1 AND email = 'kim@tenant-a.example.com'",
    )
    .bind(a.uuid())
    .fetch_one(&mut admin)
    .await
    .unwrap();
    assert_eq!(rows, 0);
}

/// C5: a profile an active self-signup app names takes no
/// setup-grade grant (`409 PROFILE_USED_BY_SIGNUP`), and is not deleted while named (`409
/// PROFILE_IN_USE`); an app may not name a setup-grade profile (`400 SIGNUP_PROFILE_INVALID`).
#[sqlx::test(migrations = false)]
async fn a_setup_grade_grant_on_a_signup_profile_is_refused(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = harness(pool, connect, &[]).await;
    let (a, admin) = (&h.a, h.a.admin);
    let profile = member_profile(&h, "Members").await;
    app(&h, a, "members", Some("Members")).await;
    let grant = json!({"profileId": profile, "permissionName": "MANAGE_USERS"});
    let (status, body) = h.post(a, admin, "profile-system-permissions", grant).await;
    assert_eq!(
        (status, code(&body)),
        (StatusCode::CONFLICT, "PROFILE_USED_BY_SIGNUP"),
        "{body}"
    );
    assert_eq!(body["errors"][0]["meta"]["connectedApp"], json!("members"), "{body}");

    // The default profile of an app that names none, `Portal User`, is built in: its grants
    // never change (spec p2/04), so the guard needs no case of its own there.
    let (status, body) = h.delete(a, admin, "profiles", &profile).await;
    assert_eq!(
        (status, code(&body)),
        (StatusCode::CONFLICT, "PROFILE_IN_USE"),
        "{body}"
    );

    let (status, body) = h
        .post(
            a,
            admin,
            "connected-apps",
            json!({"name": "admins", "clientType": "public", "grantTypes": ["authorization_code"],
                   "scopes": ["openid"], "redirectUris": ["https://portal.example.com/cb"],
                   "signInLinks": true, "selfSignup": true, "signupProfile": "System Administrator"}),
        )
        .await;
    assert_eq!(
        (status, code(&body)),
        (StatusCode::BAD_REQUEST, "SIGNUP_PROFILE_INVALID"),
        "{body}"
    );
}

/// C5 beside spec p2/24 C8: the signup guards are invariant checks, so a `MANAGE_USERS` caller
/// without `MANAGE_CONNECTED_APPS` writes grants on a signup profile, and its refusals do not
/// name the app it cannot read.
#[sqlx::test(migrations = false)]
async fn a_user_admin_writes_grants_on_a_signup_profile(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = harness(pool, connect, &[]).await;
    let (a, admin) = (&h.a, h.a.admin);
    let profile = member_profile(&h, "Members").await;
    app(&h, a, "members", Some("Members")).await;
    let (status, body) = h.post(a, admin, "profiles", json!({"name": "User Admins"})).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let admins = body["data"]["id"].as_str().unwrap().to_owned();
    for permission in ["API_ACCESS", "MANAGE_USERS"] {
        let grant = json!({"profileId": admins, "permissionName": permission});
        let (status, body) = h.post(a, admin, "profile-system-permissions", grant).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
    }
    let user_admin = h.user(a, "user-admin@tenant-a.example.com", "User Admins").await;

    let grant = json!({"profileId": profile, "permissionName": "MANAGE_LISTVIEWS"});
    let (status, body) = h.post(a, user_admin, "profile-system-permissions", grant).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");

    let grant = json!({"profileId": profile, "permissionName": "MANAGE_USERS"});
    let (status, body) = h.post(a, user_admin, "profile-system-permissions", grant).await;
    assert_eq!(
        (status, code(&body)),
        (StatusCode::CONFLICT, "PROFILE_USED_BY_SIGNUP"),
        "{body}"
    );
    assert!(body["errors"][0]["meta"].get("connectedApp").is_none(), "{body}");
    assert!(!body.to_string().contains("members"), "{body}");
}

/// C3a: turning `signInLinks` or `selfSignup` on, or naming a signup profile, needs a session; a
/// PAT is `403 CONNECTED_APP_NEEDS_SESSION`, and turning them off is allowed.
#[sqlx::test(migrations = false)]
async fn portal_fields_need_a_session(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = harness(pool, connect, &[]).await;
    let (a, admin) = (&h.a, h.a.admin);
    let (status, body) = h
        .post(
            a,
            admin,
            "connected-apps",
            json!({"name": "portal", "clientType": "public", "grantTypes": ["authorization_code"],
                   "scopes": ["openid"], "redirectUris": ["https://portal.example.com/cb"]}),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let app = body["data"]["id"].as_str().unwrap().to_owned();
    let path = format!("/{}/api/connected-apps/{app}", a.slug);
    let patch =
        |attributes: Value| Some(json!({"data": {"type": "connected-apps", "id": app, "attributes": attributes}}));
    let (status, body) = pat(&h, Method::PATCH, &path, a, admin, patch(json!({"signInLinks": true}))).await;
    assert_eq!(
        (status, code(&body)),
        (StatusCode::FORBIDDEN, "CONNECTED_APP_NEEDS_SESSION"),
        "{body}"
    );
    let (status, body) = h
        .patch(
            a,
            admin,
            "connected-apps",
            &app,
            json!({"signInLinks": true, "selfSignup": true}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, body) = pat(
        &h,
        Method::PATCH,
        &path,
        a,
        admin,
        patch(json!({"signupProfile": "Portal User"})),
    )
    .await;
    assert_eq!(
        (status, code(&body)),
        (StatusCode::FORBIDDEN, "CONNECTED_APP_NEEDS_SESSION"),
        "{body}"
    );
    let (status, body) = pat(&h, Method::PATCH, &path, a, admin, patch(json!({"selfSignup": false}))).await;
    assert_eq!(status, StatusCode::OK, "turning it off needs no session: {body}");
}
