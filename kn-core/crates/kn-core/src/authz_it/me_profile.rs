//! Kn-dev spec p8/27 R20–R27 on the core process against a real Postgres: `PATCH /api/me` (the
//! allow-list, the checks, the credential rule) and the inbox's reach (an admin never reads
//! another member's row; anonymizing deletes the rows).

use super::apis::as_amr;
use super::*;

fn path(h: &Harness) -> String {
    format!("/{}/api/me", h.a.slug)
}

fn body(id: &str, attributes: Value) -> Value {
    json!({"data": {"type": "principals", "id": id, "attributes": attributes}})
}

/// The caller's id as `GET /api/me` serves it, and the document.
async fn me(h: &Harness, user: Uuid) -> (String, Value) {
    let (status, doc) = as_amr(h, Method::GET, &path(h), &h.a, user, "oidc", None).await;
    assert_eq!(status, StatusCode::OK, "{doc}");
    (doc["data"]["id"].as_str().unwrap().to_owned(), doc)
}

async fn patch_me(h: &Harness, user: Uuid, amr: &str, id: &str, attributes: Value) -> (StatusCode, Value) {
    as_amr(h, Method::PATCH, &path(h), &h.a, user, amr, Some(body(id, attributes))).await
}

fn pointer(doc: &Value) -> &str {
    doc["errors"][0]["source"]["pointer"].as_str().unwrap_or_default()
}

/// R20, R21, R23: names are cleaned, a zone and a locale are checked, an unknown member is `400`
/// at its pointer, a no-op answers the document, and `GET` serves the new values.
#[sqlx::test(migrations = false)]
async fn patch_me_checks_and_writes(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let user = h.user(&h.a, "member@tenant-a.example.com", "Standard User").await;
    let (id, before) = me(&h, user).await;
    assert_eq!(
        before["meta"]["editable"],
        json!(["firstName", "lastName", "locale", "timezone"])
    );
    assert_eq!(before["data"]["attributes"]["firstName"], json!("Test"));

    let (status, doc) = patch_me(&h, user, "oidc", &id, json!({"email": "x@example.com"})).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{doc}");
    assert_eq!(pointer(&doc), "/data/attributes/email");
    let (status, doc) = patch_me(&h, user, "oidc", &id, json!({"timezone": "Mars/Olympus"})).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{doc}");
    assert_eq!(pointer(&doc), "/data/attributes/timezone");
    let (status, doc) = patch_me(&h, user, "oidc", &id, json!({"locale": "xx_YY"})).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{doc}");
    assert_eq!(pointer(&doc), "/data/attributes/locale");
    let (status, doc) = patch_me(&h, user, "oidc", &id, json!({"firstName": 5})).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{doc}");
    let (status, doc) = patch_me(
        &h,
        user,
        "oidc",
        &id,
        json!({"firstName": "  Ada\u{7} ", "lastName": "Lovelace", "timezone": "Europe/Paris", "locale": "fr_FR"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{doc}");
    let attributes = &doc["data"]["attributes"];
    assert_eq!(attributes["firstName"], json!("Ada"));
    assert_eq!(attributes["displayName"], json!("Ada Lovelace"));
    assert_eq!(attributes["timezone"], json!("Europe/Paris"));
    assert_eq!(attributes["timeZone"], json!("Europe/Paris"));
    assert_eq!(attributes["ownLocale"], json!("fr_FR"));
    assert_eq!(attributes["locale"], json!("fr-FR"));
    // Another user is untouched.
    let other = h.user(&h.a, "other@tenant-a.example.com", "Standard User").await;
    let (_, theirs) = me(&h, other).await;
    assert_eq!(theirs["data"]["attributes"]["firstName"], json!("Test"));
    // A no-op and a clear.
    let (status, again) = patch_me(&h, user, "oidc", &id, json!({"firstName": "Ada"})).await;
    assert_eq!(status, StatusCode::OK, "{again}");
    let (status, cleared) = patch_me(&h, user, "oidc", &id, json!({"timezone": null})).await;
    assert_eq!(status, StatusCode::OK, "{cleared}");
    assert_eq!(cleared["data"]["attributes"]["timezone"], Value::Null);
    // Another's id is refused.
    let (status, doc) = patch_me(&h, user, "oidc", "00000000-0000-7000-8000-000000000000", json!({})).await;
    assert!(status.is_client_error(), "{doc}");
}

/// R22: `users.self-edit.fields` narrows the list; a member outside it is `403`, and `[]` turns
/// every edit off.
#[sqlx::test(migrations = false)]
async fn the_self_edit_setting_narrows_the_list(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let user = h.user(&h.a, "member@tenant-a.example.com", "Standard User").await;
    let set = json!({"data": {"type": "setting-values", "attributes": {
        "key": "users.self-edit.fields", "scope": "tenant", "value": ["locale", "timezone"]}}});
    let (status, doc) = as_amr(
        &h,
        Method::POST,
        &format!("/{}/api/admin/setting-values", h.a.slug),
        &h.a,
        h.a.admin,
        "oidc",
        Some(set),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{doc}");
    let (id, mut doc) = me(&h, user).await;
    for _ in 0..40 {
        if doc["meta"]["editable"] == json!(["locale", "timezone"]) {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(250)).await;
        doc = me(&h, user).await.1;
    }
    assert_eq!(doc["meta"]["editable"], json!(["locale", "timezone"]), "{doc}");
    let (status, doc) = patch_me(&h, user, "oidc", &id, json!({"firstName": "Nope"})).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{doc}");
    let (status, doc) = patch_me(&h, user, "oidc", &id, json!({"timezone": "Europe/Paris"})).await;
    assert_eq!(status, StatusCode::OK, "{doc}");
}

/// R24: a profile is edited in a signed-in session only. A PAT, a service principal and a
/// delegated token are `403` (or refused earlier) and change nothing.
#[sqlx::test(migrations = false)]
async fn self_edit_needs_a_session(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let user = h.user(&h.a, "member@tenant-a.example.com", "Standard User").await;
    let (id, _) = me(&h, user).await;
    for amr in ["pat", "service", "delegated", "impersonation"] {
        let (status, doc) = patch_me(&h, user, amr, &id, json!({"firstName": "Nope"})).await;
        assert!(
            status == StatusCode::FORBIDDEN || status == StatusCode::UNAUTHORIZED,
            "{amr}: {status} {doc}"
        );
    }
    let (status, doc) = patch_me(&h, user, "pat", &id, json!({"firstName": "Nope"})).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{doc}");
    let (_, after) = me(&h, user).await;
    assert_eq!(after["data"]["attributes"]["firstName"], json!("Test"));
    let (status, doc) = patch_me(&h, user, "oidc", &id, json!({"firstName": "Yes"})).await;
    assert_eq!(status, StatusCode::OK, "{doc}");
    // `GET` by a PAT lists nothing as editable.
    let (status, doc) = as_amr(&h, Method::GET, &path(&h), &h.a, user, "pat", None).await;
    assert_eq!(status, StatusCode::OK, "{doc}");
    assert_eq!(doc["meta"]["editable"], json!([]));
}

async fn notify(h: &Harness, user: Uuid, title: &str) -> Uuid {
    let id = Uuid::now_v7();
    let mut admin = h.tdb.admin().await;
    sqlx::query(
        "INSERT INTO notification (id, tenant_id, recipient_id, title, body, updated_at) \
         VALUES ($1, $2, $3, $4, 'b', now())",
    )
    .bind(id)
    .bind(h.a.uuid())
    .bind(user)
    .bind(title)
    .execute(&mut admin)
    .await
    .unwrap();
    id
}

/// R27: a member lists and reads only their rows; an admin, whatever they hold, gets `404` on
/// another's row and lists none of them; the member's PATCH of `readAt` works and of anything
/// else is `403`; a create is `403`.
#[sqlx::test(migrations = false)]
async fn the_inbox_is_the_recipients_alone(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let member = h.user(&h.a, "member@tenant-a.example.com", "Standard User").await;
    let other = h.user(&h.a, "other@tenant-a.example.com", "Standard User").await;
    let mine = notify(&h, member, "mine").await;
    let theirs = notify(&h, other, "theirs").await;
    let (status, list) = h.get(&format!("/{}/api/notifications", h.a.slug), &h.a, member).await;
    assert_eq!(status, StatusCode::OK, "{list}");
    let ids: Vec<&str> = list["data"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["attributes"]["title"].as_str().unwrap())
        .collect();
    assert_eq!(ids, ["mine"], "{list}");
    let (status, doc) = h
        .get(&format!("/{}/api/notifications/{theirs}", h.a.slug), &h.a, member)
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{doc}");
    let (status, doc) = h
        .get(&format!("/{}/api/notifications/{theirs}", h.a.slug), &h.a, h.a.admin)
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{doc}");
    let (status, list) = h
        .get(&format!("/{}/api/notifications", h.a.slug), &h.a, h.a.admin)
        .await;
    assert_eq!(status, StatusCode::OK, "{list}");
    assert!(list["data"].as_array().unwrap().is_empty(), "{list}");
    let patch = |attributes: Value| json!({"data": {"type": "notifications", "id": mine.to_string(), "attributes": attributes}});
    let at = format!("/{}/api/notifications/{mine}", h.a.slug);
    let (status, doc) = h
        .call(
            Method::PATCH,
            &at,
            &h.a,
            Some(member),
            Some(patch(json!({"title": "x"}))),
        )
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{doc}");
    let (status, doc) = h
        .call(
            Method::PATCH,
            &at,
            &h.a,
            Some(member),
            Some(patch(json!({"readAt": "2999-01-01T00:00:00Z"}))),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{doc}");
    let now = jiff::Timestamp::now().to_string();
    let (status, doc) = h
        .call(
            Method::PATCH,
            &at,
            &h.a,
            Some(member),
            Some(patch(json!({"readAt": now}))),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{doc}");
    let (status, doc) = h
        .call(
            Method::PATCH,
            &format!("/{}/api/notifications/{theirs}", h.a.slug),
            &h.a,
            Some(h.a.admin),
            Some(json!({"data": {"type": "notifications", "id": theirs.to_string(), "attributes": {"readAt": now}}})),
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{doc}");
    let create = json!({"data": {"type": "notifications", "attributes": {"title": "t", "body": "b"}}});
    let (status, doc) = h
        .call(
            Method::POST,
            &format!("/{}/api/notifications", h.a.slug),
            &h.a,
            Some(member),
            Some(create),
        )
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{doc}");
}

/// R27 (spec p8/27 P8): a move to `ANONYMIZED` deletes the user's inbox rows.
#[sqlx::test(migrations = false)]
async fn anonymizing_deletes_the_inbox(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let member = h.user(&h.a, "member@tenant-a.example.com", "Standard User").await;
    let other = h.user(&h.a, "other@tenant-a.example.com", "Standard User").await;
    let mine = notify(&h, member, "mine").await;
    let kept = notify(&h, other, "kept").await;
    h.write_user(&h.a, &PLATFORM, Some(member), json!({"status": "ANONYMIZED"}))
        .await
        .unwrap();
    let mut admin = h.tdb.admin().await;
    let count = |id: Uuid| sqlx::query_scalar::<_, i64>("SELECT count(*) FROM notification WHERE id = $1").bind(id);
    assert_eq!(count(mine).fetch_one(&mut admin).await.unwrap(), 0);
    assert_eq!(count(kept).fetch_one(&mut admin).await.unwrap(), 1);
}
