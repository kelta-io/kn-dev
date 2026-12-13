//! Kn-dev spec p8/06 R3–R5 (a) on the core process as `serve` wires it, against a real Postgres:
//! a module's read-only delegated grants (`permissions.delegated.readOnlySystem`) pass a caller's
//! reads and never a write, follow the catalog's `delegationReadable` at each decision, and reach
//! kn-identity and kn-notify through the via-keyed internal principal read.

use super::module_installs::{Fixture, Version};
use super::*;

/// A module that reads `MANAGE_SANDBOXES` and `MANAGE_CONNECTED_APPS` for a caller and may use
/// `VIEW_SETUP` in full.
fn reader() -> Version<'static> {
    Version {
        id: "ro-reader",
        version: "1.0.0",
        files: vec![],
        permissions: json!({ "system": [], "objects": [], "delegated": {
            "system": ["VIEW_SETUP"],
            "objects": [{ "collection": "connected-apps", "actions": ["read"] }],
            "readOnlySystem": ["MANAGE_SANDBOXES", "MANAGE_CONNECTED_APPS"],
        }}),
    }
}

async fn installed(pool: PgPoolOptions, connect: PgConnectOptions) -> (Fixture, Uuid, Uuid) {
    let f = Fixture::new(pool, connect, &[]).await;
    let (install, via) = f.acting_install(&reader()).await;
    (f, install, via)
}

/// R3: the plan's consent lists the read-only grants with their disclosure, and the stored
/// grants keep them apart from `system`.
#[sqlx::test(migrations = false)]
async fn read_only_grants_are_consented_and_stored(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect, &[]).await;
    let stored = f.stored(&reader()).await;
    let (status, body) = f.plan(&super::module_installs::install_of(&stored)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let consent = &body["data"]["attributes"]["consent"]["delegated"]["readOnlySystem"];
    assert_eq!(consent["kind"], "readOnlySystem", "{body}");
    assert_eq!(
        consent["permissions"],
        json!(["MANAGE_SANDBOXES", "MANAGE_CONNECTED_APPS"]),
        "{body}"
    );
    assert_eq!(
        consent["disclosure"],
        core_modules::installs::grants::READ_ONLY_SYSTEM_DISCLOSURE,
        "{body}"
    );
}

/// R4: a delegated `GET` passes on a read-only grant (the sandboxes list's `MANAGE_SANDBOXES`
/// admission, the connected apps list's `readPermission`); a delegated write never does.
/// `/api/me/permissions` reports the grants apart from `systemPermissions`.
#[sqlx::test(migrations = false)]
async fn a_read_only_grant_passes_reads_only(pool: PgPoolOptions, connect: PgConnectOptions) {
    let (f, _, via) = installed(pool, connect).await;
    let admin = f.h.b.admin;
    let sandboxes = format!("/{}/api/admin/sandboxes", f.h.b.slug);
    let (status, body) = f.delegated(admin, via, Method::GET, &sandboxes, None).await;
    assert_eq!(status, StatusCode::OK, "a read passes: {body}");
    let apps = api_path(&f.h.b, "connected-apps");
    let (status, body) = f.delegated(admin, via, Method::GET, &apps, None).await;
    assert_eq!(status, StatusCode::OK, "a record list passes: {body}");
    let app = json!({"data": {"type": "connected-apps", "attributes": {"name": "ro-app"}}});
    let (status, body) = f.delegated(admin, via, Method::POST, &apps, Some(app)).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "a write never passes: {body}");

    let me = format!("/{}/api/me/permissions", f.h.b.slug);
    let (status, body) = f.delegated(admin, via, Method::GET, &me, None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let attributes = &body["data"]["attributes"];
    assert_eq!(attributes["systemPermissions"]["MANAGE_SANDBOXES"], false, "{body}");
    assert_eq!(attributes["systemPermissions"]["VIEW_SETUP"], true, "{body}");
    assert_eq!(
        attributes["readOnlySystemPermissions"],
        json!({"MANAGE_CONNECTED_APPS": true, "MANAGE_SANDBOXES": true}),
        "{body}"
    );
    let (status, body) = f.h.call(Method::GET, &me, &f.h.b, Some(admin), None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(
        body["data"]["attributes"].get("readOnlySystemPermissions").is_none(),
        "a session has none: {body}"
    );
}

/// R3, N4: a catalog change that turns `delegationReadable` off withholds the grant at the next
/// decision, with no install change.
#[sqlx::test(migrations = false)]
async fn read_only_grant_drops_when_delegation_readable_turns_false(pool: PgPoolOptions, connect: PgConnectOptions) {
    let (f, _, via) = installed(pool, connect).await;
    let admin = f.h.b.admin;
    let sandboxes = format!("/{}/api/admin/sandboxes", f.h.b.slug);
    let (status, body) = f.delegated(admin, via, Method::GET, &sandboxes, None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let mut sql = f.h.tdb.admin().await;
    sqlx::query("UPDATE permission SET delegation_readable = false WHERE tenant_id = $1 AND name = 'MANAGE_SANDBOXES'")
        .bind(f.h.b.uuid())
        .execute(&mut sql)
        .await
        .unwrap();
    let (status, body) = f.delegated(admin, via, Method::GET, &sandboxes, None).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "withheld at once: {body}");
}

/// R5 (a): with `via`, the internal principal read answers the two-sided principal: the full
/// grants both sides hold, the read-only grants apart, `via`, and never the platform-admin flag.
#[sqlx::test(migrations = false)]
async fn principal_with_via_is_two_sided(pool: PgPoolOptions, connect: PgConnectOptions) {
    let (f, _, via) = installed(pool, connect).await;
    let admin = f.h.b.admin;
    // Kn-dev spec p9/02 C14: the caller's side is its bound assignment's, here the root.
    let path = format!("/internal/principals/{}/{admin}?orgAssignment=root", f.h.b.uuid());
    let (status, own) = f.h.internal(Method::GET, &path, Some(TOKEN), None).await;
    assert_eq!(status, StatusCode::OK, "{own}");
    let held = own["systemPermissions"].as_array().unwrap();
    assert!(held.contains(&json!("MANAGE_SANDBOXES")), "the caller's own: {own}");
    assert_eq!(own["readOnlySystemPermissions"], json!([]), "{own}");
    assert!(own["via"].is_null(), "{own}");

    let (status, body) =
        f.h.internal(Method::GET, &format!("{path}&via={via}"), Some(TOKEN), None)
            .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let held: Vec<&str> = body["systemPermissions"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(Value::as_str)
        .collect();
    assert!(held.contains(&"VIEW_SETUP") && held.contains(&"API_ACCESS"), "{body}");
    assert!(
        !held.contains(&"MANAGE_SANDBOXES"),
        "a read-only grant is not held: {body}"
    );
    assert_eq!(
        body["readOnlySystemPermissions"],
        json!(["MANAGE_CONNECTED_APPS", "MANAGE_SANDBOXES"]),
        "{body}"
    );
    assert_eq!(body["via"], json!(via), "{body}");
    assert_eq!(body["platformAdmin"], false, "{body}");
}

/// R5 (a): a `via` that is no enabled install's active principal is `404`, the caller's own id
/// included; a malformed `via` or another parameter is `400`.
#[sqlx::test(migrations = false)]
async fn an_unknown_via_is_404(pool: PgPoolOptions, connect: PgConnectOptions) {
    let (f, install, via) = installed(pool, connect).await;
    let admin = f.h.b.admin;
    let path = format!("/internal/principals/{}/{admin}", f.h.b.uuid());
    for unknown in [Uuid::now_v7(), admin] {
        let (status, body) =
            f.h.internal(Method::GET, &format!("{path}?via={unknown}"), Some(TOKEN), None)
                .await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{unknown}: {body}");
    }
    for query in ["via=not-a-uuid", &format!("via={via}&via={via}"), &format!("act={via}")] {
        let (status, body) =
            f.h.internal(Method::GET, &format!("{path}?{query}"), Some(TOKEN), None)
                .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{query}: {body}");
    }
    let (status, _) = f.patch_enabled(install, false, false).await;
    assert!(status.is_success());
    let (status, body) =
        f.h.internal(Method::GET, &format!("{path}?via={via}"), Some(TOKEN), None)
            .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "a disabled install: {body}");
}
