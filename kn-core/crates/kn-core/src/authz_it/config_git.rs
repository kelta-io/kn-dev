//! Spec p3/15: the git connector through the real Core router, a real PostgreSQL and NATS, and
//! core's real egress to a local HTTPS stand-in serving `core_config_git::testing::FakeGitHub`
//! (spec §6's `core_config_git::it` rows: the crate is pure, so they run here, beside the routes
//! and the job workers they drive).

use std::sync::Arc;

use core_config_git::testing::{CallKind, FakeGitHub, Fault};

use super::apply_prereqs::pat;
use super::vault::{messages_holding, tables_holding};
use super::*;

const PUSHES: &str = "config-git-pushes";
const OWNER: &str = "acme";
const REPO: &str = "site";
const TOKEN: &str = "ghGitConnector1";
const SAVE_BRANCH: &str = "kelta/save/default";

/// A harness whose egress lets the stand-in through, with `settings` as platform values.
async fn stand_in(
    pool: PgPoolOptions,
    connect: PgConnectOptions,
    settings: &[(&str, &str)],
) -> (Harness, u16, Arc<FakeGitHub>) {
    let (port, fake) = crate::testing::https_github().await;
    let hosts = format!("[\"localhost:{port}\"]");
    let mut all = vec![("net.egress.allowed-hosts", hosts.as_str())];
    all.extend_from_slice(settings);
    let h = Harness::with_settings(pool, connect, &all).await;
    (h, port, fake)
}

/// The deployment's packages, as `migrate` records them (the export needs them, spec p2/20).
async fn installed(h: &Harness, tenant: &T) {
    h.execute(
        "INSERT INTO package_state (id, package_key, version, package_hash, installed_at, updated_at) \
         SELECT gen_random_uuid(), package_key, version, package_hash, now(), now() FROM package_install \
         WHERE tenant_id = $1 AND $2::uuid IS NOT NULL ON CONFLICT (package_key) DO NOTHING",
        tenant.uuid(),
        tenant.uuid(),
    )
    .await;
}

/// Sets the tenant value of `key` as the tenant's admin (create, or update when one exists).
async fn tenant_value(h: &Harness, tenant: &T, key: &str, value: Value) -> (StatusCode, Value) {
    let values = format!("/{}/api/admin/setting-values", tenant.slug);
    let body =
        json!({"data": {"type": "setting-values", "attributes": {"scope": "tenant", "key": key, "value": value}}});
    let (status, answer) = h
        .call(Method::POST, &values, tenant, Some(tenant.admin), Some(body))
        .await;
    if status != StatusCode::CONFLICT {
        return (status, answer);
    }
    let id = answer["errors"][0]["meta"]["id"].as_str().unwrap().to_owned();
    let body = json!({"data": {"type": "setting-values", "id": id, "attributes": {"value": value}}});
    h.call(
        Method::PATCH,
        &format!("{values}/{id}"),
        tenant,
        Some(tenant.admin),
        Some(body),
    )
    .await
}

async fn tenant_set(h: &Harness, tenant: &T, key: &str, value: Value) {
    let (status, body) = tenant_value(h, tenant, key, value).await;
    assert!(status.is_success(), "{key}: {body}");
}

/// A `github-token` credential `name` bound to the stand-in's `acme/site`: its id.
async fn credential(h: &Harness, tenant: &T, port: u16, name: &str, token: &str) -> String {
    let body = json!({"data": {"type": "credentials", "attributes": {
        "name": name,
        "credentialType": "github-token",
        "properties": {"apiBaseUrl": format!("https://localhost:{port}"), "repository": format!("{OWNER}/{REPO}")},
        "secret": {"token": token},
    }}});
    let (status, body) = h
        .call(
            Method::POST,
            &api_path(tenant, "credentials"),
            tenant,
            Some(tenant.admin),
            Some(body),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    resource_id(&body)
}

/// The repository with one commit on `main`, a token with `push`, and the tenant connected to
/// it: the base head.
async fn connected(h: &Harness, tenant: &T, port: u16, fake: &FakeGitHub) -> String {
    let head = fake
        .add_repository(OWNER, REPO, &[("README.md", "Configuration of the site.\n")])
        .unwrap();
    fake.add_token(OWNER, REPO, TOKEN, true);
    credential(h, tenant, port, "git", TOKEN).await;
    tenant_set(h, tenant, "config.git.credential", json!("git")).await;
    installed(h, tenant).await;
    head
}

fn push_body(title: Option<&str>) -> Value {
    match title {
        Some(title) => json!({"data": {"type": PUSHES, "attributes": {"title": title}}}),
        None => json!({"data": {"type": PUSHES}}),
    }
}

/// `POST /api/config-git-pushes` as `user` on a session: status, `Location` and body.
async fn save_as(h: &Harness, tenant: &T, user: Uuid, title: Option<&str>) -> (StatusCode, Option<String>, Value) {
    let response = h
        .send(
            Method::POST,
            &api_path(tenant, PUSHES),
            tenant,
            Some(user),
            Some(push_body(title)),
        )
        .await;
    let location = response
        .headers()
        .get("location")
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned);
    let (status, body) = read(response).await;
    (status, location, body)
}

/// A save by the tenant's admin: the push's id.
async fn saved(h: &Harness, tenant: &T) -> String {
    let (status, _, body) = save_as(h, tenant, tenant.admin, None).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    resource_id(&body)
}

/// The push's attributes once it is final.
async fn finished(h: &Harness, tenant: &T, id: &str) -> Value {
    let path = api_path(tenant, &format!("{PUSHES}/{id}"));
    let mut last = Value::Null;
    for _ in 0..600 {
        let (status, body) = h.get(&path, tenant, tenant.admin).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        last = body["data"]["attributes"].clone();
        if matches!(last["status"].as_str(), Some("SUCCEEDED" | "FAILED")) {
            return last;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("push {id} did not finish: {last}");
}

/// A save, run to its end: its id and attributes.
async fn pushed(h: &Harness, tenant: &T) -> (String, Value) {
    let id = saved(h, tenant).await;
    let row = finished(h, tenant, &id).await;
    (id, row)
}

fn failed_with(row: &Value, code: &str) {
    assert_eq!(row["status"], json!("FAILED"), "{row}");
    assert_eq!(row["errorCode"], json!(code), "{row}");
}

fn committed(row: &Value) {
    assert_eq!(row["status"], json!("SUCCEEDED"), "{row}");
    assert_eq!(row["outcome"], json!("COMMITTED"), "{row}");
}

/// The tenant's `event_type`s of `config-git.*` and `vault-credential.read`, oldest first, once
/// `expected` are stored.
async fn audited(h: &Harness, tenant: &T, expected: usize) -> Vec<(String, Value)> {
    let mut admin = h.tdb.admin().await;
    let mut rows: Vec<(String, Value)> = Vec::new();
    for _ in 0..150 {
        rows = sqlx::query_as(
            "SELECT event_type, details FROM audit_event WHERE tenant_id = $1 \
             AND (event_type LIKE 'config-git.%' OR event_type = 'vault-credential.read') ORDER BY occurred_at, id",
        )
        .bind(tenant.uuid())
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

/// A new profile, a change in the tenant's tree: its id.
async fn change_config(h: &Harness, tenant: &T, name: &str) -> String {
    let (status, body) = h.post(tenant, tenant.admin, "profiles", json!({"name": name})).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    resource_id(&body)
}

/// C3, C4, C6, C7, C13: the `POST` copies the connection, enqueues and answers at once; the job
/// commits the export on the save branch on the base head and opens one pull request; the base
/// branch is untouched; the row shows the result and a derived link.
#[sqlx::test(migrations = false)]
async fn post_copies_the_connection_and_enqueues_in_one_transaction(pool: PgPoolOptions, connect: PgConnectOptions) {
    let (h, port, fake) = stand_in(pool, connect, &[]).await;
    let tenant = &h.b;
    let (status, _, body) = save_as(&h, tenant, tenant.admin, None).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(code(&body), "CONFIG_GIT_NOT_CONFIGURED");
    let base = connected(&h, tenant, port, &fake).await;
    let (status, location, body) = save_as(&h, tenant, tenant.admin, Some("First save")).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let id = resource_id(&body);
    let wire_id = h.registry.prefixes().wire(PUSHES, &id);
    assert!(location.unwrap().ends_with(&format!("/{PUSHES}/{wire_id}")));
    let mut admin = h.tdb.admin().await;
    let copy: (String, String, String, String, String, String, bool, String) = sqlx::query_as(
        "SELECT credential_name, api_base_url, repository, environment, conn_branch, conn_branch_prefix, \
                conn_allow_public, via FROM config_git_push WHERE id = $1",
    )
    .bind(crate::testing::parse_any(&id).unwrap())
    .fetch_one(&mut admin)
    .await
    .unwrap();
    assert_eq!(
        copy,
        (
            "git".to_owned(),
            format!("https://localhost:{port}"),
            format!("{OWNER}/{REPO}"),
            "default".to_owned(),
            String::new(),
            "kelta/save/".to_owned(),
            false,
            "session".to_owned()
        )
    );
    let row = finished(&h, tenant, &id).await;
    committed(&row);
    assert_eq!(row["title"], json!("First save"));
    assert_eq!(row["baseBranch"], json!("main"));
    assert_eq!(row["baseCommit"], json!(base));
    assert_eq!(row["branch"], json!(SAVE_BRANCH));
    assert_eq!(row["attempts"], json!(1));
    assert!(row["written"].as_u64().unwrap() > 0, "{row}");
    assert_eq!(row["removed"], json!(0));
    assert!(row["contentSentAt"].is_string(), "{row}");
    let number = row["pullRequestNumber"].as_u64().unwrap();
    assert_eq!(
        row["pullRequestUrl"],
        json!(format!("https://localhost:{port}/{OWNER}/{REPO}/pull/{number}"))
    );
    let branch = fake.branch(OWNER, REPO, SAVE_BRANCH).unwrap();
    assert_eq!(row["commit"], json!(branch.commit));
    assert_eq!(branch.parents, std::slice::from_ref(&base));
    assert!(branch.message.starts_with("First save\n\n"), "{}", branch.message);
    assert!(
        branch.message.ends_with(&format!("\n\nKelta-Push: {id}")),
        "{}",
        branch.message
    );
    assert!(branch.files.contains_key("README.md"));
    assert!(
        !branch.files.contains_key("config-tree.json"),
        "the manifest is never committed"
    );
    assert_eq!(fake.branch(OWNER, REPO, "main").unwrap().commit, base);
    let pulls = fake.pulls(OWNER, REPO);
    assert_eq!(pulls.len(), 1);
    assert_eq!(pulls[0].number, number);
    assert_eq!((pulls[0].head.as_str(), pulls[0].base.as_str()), (SAVE_BRANCH, "main"));
    assert!(
        pulls[0].body.ends_with(&format!("Kelta push {id}")),
        "{}",
        pulls[0].body
    );
    let requests = fake.requests();
    assert!(requests.iter().all(|r| r.authorized), "{requests:?}");
    assert!(
        requests.iter().all(|r| r.force != Some(true)),
        "no force push: {requests:?}"
    );
    let (status, list) = h.get(&api_path(tenant, PUSHES), tenant, tenant.admin).await;
    assert_eq!(status, StatusCode::OK, "{list}");
    assert_eq!(list["data"][0]["id"], json!(id), "{list}");
    assert_eq!(
        list["data"][0]["relationships"]["requestedBy"]["data"]["id"],
        json!(tenant.admin.to_string()),
        "{list}"
    );
}

/// C4: one live push per tenant; the second request names the first.
#[sqlx::test(migrations = false)]
async fn a_second_live_push_is_409_with_its_id(pool: PgPoolOptions, connect: PgConnectOptions) {
    let (h, port, fake) = stand_in(pool, connect, &[]).await;
    let tenant = &h.b;
    connected(&h, tenant, port, &fake).await;
    fake.latency(Duration::from_millis(500));
    let first = saved(&h, tenant).await;
    let (status, _, body) = save_as(&h, tenant, tenant.admin, None).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(code(&body), "CONFIG_GIT_PUSH_IN_PROGRESS");
    assert_eq!(body["errors"][0]["meta"]["pushId"], json!(first));
    fake.latency(Duration::ZERO);
    committed(&finished(&h, tenant, &first).await);
    let (status, _, body) = save_as(&h, tenant, tenant.admin, None).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
}

/// C3, C7: only `config.git.pushes.keep` rows stay, and the save branch stays ours after its
/// push's row is pruned: the next save fast-forwards it and keeps the pull request.
#[sqlx::test(migrations = false)]
async fn pushes_keep_only_the_newest_and_ownership_survives_pruning(pool: PgPoolOptions, connect: PgConnectOptions) {
    let (h, port, fake) = stand_in(pool, connect, &[("config.git.pushes.keep", "1")]).await;
    let tenant = &h.b;
    let base = connected(&h, tenant, port, &fake).await;
    let (first, row) = pushed(&h, tenant).await;
    committed(&row);
    let written = row["written"].as_u64().unwrap();
    let before = fake.branch(OWNER, REPO, SAVE_BRANCH).unwrap().commit;
    change_config(&h, tenant, "Git Reviewers").await;
    let (second, row) = pushed(&h, tenant).await;
    committed(&row);
    // Counts are against the base head, which still lacks every file; one more item is written.
    assert_eq!(row["written"], json!(written + 1), "{row}");
    let branch = fake.branch(OWNER, REPO, SAVE_BRANCH).unwrap();
    assert_eq!(branch.parents, [before, base]);
    assert_eq!(fake.pulls(OWNER, REPO).len(), 1);
    let (status, list) = h.get(&api_path(tenant, PUSHES), tenant, tenant.admin).await;
    assert_eq!(status, StatusCode::OK, "{list}");
    let ids: Vec<&str> = list["data"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, [second.as_str()], "{first} is pruned");
}

/// C5, C7: nothing to change is `NO_CHANGES` with no write, and closes our open pull request.
#[sqlx::test(migrations = false)]
async fn no_changes_closes_our_open_pull_request(pool: PgPoolOptions, connect: PgConnectOptions) {
    let (h, port, fake) = stand_in(pool, connect, &[]).await;
    let tenant = &h.b;
    connected(&h, tenant, port, &fake).await;
    committed(&pushed(&h, tenant).await.1);
    let number = fake.pulls(OWNER, REPO)[0].number;
    let merged = fake.merge_pull(OWNER, REPO, number, true).unwrap();
    fake.clear_requests();
    let (_, row) = pushed(&h, tenant).await;
    assert_eq!(row["status"], json!("SUCCEEDED"), "{row}");
    assert_eq!(row["outcome"], json!("NO_CHANGES"), "{row}");
    assert_eq!(row["baseCommit"], json!(merged));
    assert!(
        fake.requests().iter().all(|r| !r.kind.is_some_and(CallKind::write)),
        "no write: {:?}",
        fake.requests()
    );
    // A later change opens a new save; undoing it leaves nothing to save, which closes that
    // save's pull request.
    let profile = change_config(&h, tenant, "Git Auditors").await;
    committed(&pushed(&h, tenant).await.1);
    let open = fake.pulls(OWNER, REPO).into_iter().find(|p| p.state == "open").unwrap();
    let (status, body) = h.delete(tenant, tenant.admin, "profiles", &profile).await;
    assert!(status.is_success(), "{body}");
    let (_, row) = pushed(&h, tenant).await;
    assert_eq!(row["outcome"], json!("NO_CHANGES"), "{row}");
    assert_eq!(row["pullRequestNumber"], json!(open.number), "{row}");
    let closed = fake
        .pulls(OWNER, REPO)
        .into_iter()
        .find(|p| p.number == open.number)
        .unwrap();
    assert_eq!(closed.state, "closed");
}

/// C3: the rows refuse every write but the push's, and another tenant cannot read one.
#[sqlx::test(migrations = false)]
async fn rows_are_read_only_and_tenant_bound(pool: PgPoolOptions, connect: PgConnectOptions) {
    let (h, port, fake) = stand_in(pool, connect, &[]).await;
    let tenant = &h.b;
    connected(&h, tenant, port, &fake).await;
    let (id, _) = pushed(&h, tenant).await;
    let one = api_path(tenant, &format!("{PUSHES}/{id}"));
    let (status, body) = h
        .call(
            Method::PATCH,
            &one,
            tenant,
            Some(tenant.admin),
            Some(json!({"data": {"type": PUSHES, "id": id, "attributes": {"title": "edited"}}})),
        )
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(code(&body), "READ_ONLY_COLLECTION");
    let (status, body) = h.delete(tenant, tenant.admin, PUSHES, &id).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    let other = api_path(&h.a, &format!("{PUSHES}/{id}"));
    let (status, body) = h.get(&other, &h.a, h.a.admin).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
}

/// R2, C4: saving needs export authority; a member is `403` and nothing is queued.
#[sqlx::test(migrations = false)]
async fn a_member_cannot_save(pool: PgPoolOptions, connect: PgConnectOptions) {
    let (h, port, fake) = stand_in(pool, connect, &[]).await;
    let tenant = &h.b;
    connected(&h, tenant, port, &fake).await;
    let member = h.user(tenant, "member@b.example.test", "Standard User").await;
    let (status, _, body) = save_as(&h, tenant, member, None).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(
        h.count("SELECT count(*) FROM config_git_push WHERE tenant_id = $1", tenant)
            .await,
        0
    );
}

/// A PAT of `user`, valid for a day.
async fn issue_pat(h: &Harness, tenant: &T, user: Uuid) -> Uuid {
    let id = Uuid::now_v7();
    let mut admin = h.tdb.admin().await;
    sqlx::query(
        "INSERT INTO personal_access_token (id, tenant_id, user_id, name, token_prefix, token_hash, expires_at, \
             created_at) VALUES ($1, $2, $3, $4, 'klt_abcd', $5, now() + interval '1 day', now() - interval '1 minute')",
    )
    .bind(id)
    .bind(tenant.uuid())
    .bind(user)
    .bind(format!("git-{}", id.simple()))
    .bind(id.as_bytes().repeat(2))
    .execute(&mut admin)
    .await
    .unwrap();
    id
}

/// C4, D5: a PAT may save and the row says so; a revoked PAT's queued save fails `NOT_PERMITTED`
/// before any write.
#[sqlx::test(migrations = false)]
async fn a_revoked_pat_fails_its_queued_push(pool: PgPoolOptions, connect: PgConnectOptions) {
    let (h, port, fake) = stand_in(pool, connect, &[]).await;
    let tenant = &h.b;
    connected(&h, tenant, port, &fake).await;
    let token = issue_pat(&h, tenant, tenant.admin).await;
    let path = api_path(tenant, PUSHES);
    let (status, body) = pat(&h, Method::POST, &path, tenant, tenant.admin, Some(push_body(None))).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let id = resource_id(&body);
    committed(&finished(&h, tenant, &id).await);
    let mut admin = h.tdb.admin().await;
    let via: String = sqlx::query_scalar("SELECT via FROM config_git_push WHERE id = $1")
        .bind(crate::testing::parse_any(&id).unwrap())
        .fetch_one(&mut admin)
        .await
        .unwrap();
    assert_eq!(via, "pat");
    change_config(&h, tenant, "Git Reviewers").await;
    let before = fake.branch(OWNER, REPO, SAVE_BRANCH).unwrap().commit;
    fake.latency(Duration::from_millis(700));
    let (status, body) = pat(&h, Method::POST, &path, tenant, tenant.admin, Some(push_body(None))).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let id = resource_id(&body);
    sqlx::query("UPDATE personal_access_token SET revoked_at = now() WHERE id = $1")
        .bind(token)
        .execute(&mut admin)
        .await
        .unwrap();
    let row = finished(&h, tenant, &id).await;
    failed_with(&row, "NOT_PERMITTED");
    assert!(row["contentSentAt"].is_null(), "{row}");
    assert_eq!(fake.branch(OWNER, REPO, SAVE_BRANCH).unwrap().commit, before);
}

/// C4: an expired PAT no longer admits its queued push, even while the requester holds another
/// valid PAT (the assertion does not say which PAT asked).
#[sqlx::test(migrations = false)]
async fn an_expired_pat_fails_its_queued_push(pool: PgPoolOptions, connect: PgConnectOptions) {
    let (h, port, fake) = stand_in(pool, connect, &[]).await;
    let tenant = &h.b;
    connected(&h, tenant, port, &fake).await;
    let token = issue_pat(&h, tenant, tenant.admin).await;
    issue_pat(&h, tenant, tenant.admin).await;
    fake.latency(Duration::from_millis(700));
    let path = api_path(tenant, PUSHES);
    let (status, body) = pat(&h, Method::POST, &path, tenant, tenant.admin, Some(push_body(None))).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let id = resource_id(&body);
    let mut admin = h.tdb.admin().await;
    sqlx::query("UPDATE personal_access_token SET expires_at = now() WHERE id = $1")
        .bind(token)
        .execute(&mut admin)
        .await
        .unwrap();
    let row = finished(&h, tenant, &id).await;
    failed_with(&row, "NOT_PERMITTED");
    assert!(row["contentSentAt"].is_null(), "{row}");
    assert!(fake.branch(OWNER, REPO, SAVE_BRANCH).is_none(), "nothing is written");
}

/// C4: the requester's admission is read again in each attempt: a requester deactivated after
/// the request fails `NOT_PERMITTED`, and nothing is written.
#[sqlx::test(migrations = false)]
async fn the_admission_is_checked_again(pool: PgPoolOptions, connect: PgConnectOptions) {
    let (h, port, fake) = stand_in(pool, connect, &[]).await;
    let tenant = &h.b;
    connected(&h, tenant, port, &fake).await;
    let saver = h.user(tenant, "saver@b.example.test", "System Administrator").await;
    fake.latency(Duration::from_millis(700));
    let (status, _, body) = save_as(&h, tenant, saver, None).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let id = resource_id(&body);
    h.execute(
        "UPDATE platform_user SET status = 'INACTIVE' WHERE id = $1 AND tenant_id = $2",
        saver,
        tenant.uuid(),
    )
    .await;
    let row = finished(&h, tenant, &id).await;
    failed_with(&row, "NOT_PERMITTED");
    assert!(fake.branch(OWNER, REPO, SAVE_BRANCH).is_none());
}

/// C4: the push runs with its copy; a connection changed before the first write fails
/// `CONFIG_GIT_CONNECTION_CHANGED` and writes nothing.
#[sqlx::test(migrations = false)]
async fn a_change_before_the_first_write_fails_connection_changed(pool: PgPoolOptions, connect: PgConnectOptions) {
    let (h, port, fake) = stand_in(pool, connect, &[]).await;
    let tenant = &h.b;
    connected(&h, tenant, port, &fake).await;
    fake.latency(Duration::from_millis(700));
    let id = saved(&h, tenant).await;
    tenant_set(&h, tenant, "config.git.branch-prefix", json!("kelta/other/")).await;
    let row = finished(&h, tenant, &id).await;
    failed_with(&row, "CONFIG_GIT_CONNECTION_CHANGED");
    assert!(
        fake.branches(OWNER, REPO).iter().all(|b| b == "main"),
        "{:?}",
        fake.branches(OWNER, REPO)
    );
}

/// C5: a public repository fails `GIT_REPOSITORY_PUBLIC` unless allowed.
#[sqlx::test(migrations = false)]
async fn public_repositories_need_the_setting(pool: PgPoolOptions, connect: PgConnectOptions) {
    let (h, port, fake) = stand_in(pool, connect, &[]).await;
    let tenant = &h.b;
    connected(&h, tenant, port, &fake).await;
    fake.set_visibility(OWNER, REPO, "public");
    let (_, row) = pushed(&h, tenant).await;
    failed_with(&row, "GIT_REPOSITORY_PUBLIC");
    assert!(row["contentSentAt"].is_null(), "{row}");
    tenant_set(&h, tenant, "config.git.allow-public-repository", json!(true)).await;
    committed(&pushed(&h, tenant).await.1);
}

/// C11, C14: a push is audited when requested, before content leaves and when it commits, with
/// the capability's read; a push that fails at the pull request call was audited requested and
/// content-sent, never pushed.
#[sqlx::test(migrations = false)]
async fn requests_content_and_commits_are_audited(pool: PgPoolOptions, connect: PgConnectOptions) {
    let (h, port, fake) = stand_in(pool, connect, &[]).await;
    let tenant = &h.b;
    connected(&h, tenant, port, &fake).await;
    fake.fault(CallKind::CreatePull, Fault::Status(403));
    let (_, row) = pushed(&h, tenant).await;
    failed_with(&row, "INSUFFICIENT_ACCESS");
    assert!(row["contentSentAt"].is_string(), "{row}");
    let rows = audited(&h, tenant, 3).await;
    let kinds: Vec<&str> = rows.iter().map(|(k, _)| k.as_str()).collect();
    assert_eq!(
        kinds,
        [
            "config-git.push-requested",
            "vault-credential.read",
            "config-git.content-sent"
        ],
        "{rows:?}"
    );
    assert_eq!(rows[0].1["via"], json!("session"));
    assert_eq!(rows[0].1["credential"], json!("git"));
    assert_eq!(rows[0].1["repository"], json!("acme/site"));
    assert_eq!(rows[2].1["branch"], json!(SAVE_BRANCH));
    // The branch is still ours: the next save keeps it and opens the pull request.
    let (_, row) = pushed(&h, tenant).await;
    committed(&row);
    let rows = audited(&h, tenant, 6).await;
    let last = rows.last().unwrap();
    assert_eq!(last.0, "config-git.pushed", "{rows:?}");
    assert_eq!(last.1["commit"], row["commit"]);
    assert_eq!(last.1["pullRequestNumber"], row["pullRequestNumber"]);
    assert_eq!(fake.branches(OWNER, REPO).len(), 2);
    assert_eq!(fake.pulls(OWNER, REPO).len(), 1);
}

/// C8: a `5xx` is retried after the backoff and the second attempt resumes with no duplicate
/// branch or pull request; a final code is not retried.
#[sqlx::test(migrations = false)]
async fn retried_codes_and_final_codes(pool: PgPoolOptions, connect: PgConnectOptions) {
    let (h, port, fake) = stand_in(pool, connect, &[("config.git.push.backoff-seconds", "1")]).await;
    let tenant = &h.b;
    connected(&h, tenant, port, &fake).await;
    fake.fault(CallKind::CreatePull, Fault::Status(502));
    let (_, row) = pushed(&h, tenant).await;
    committed(&row);
    assert_eq!(row["attempts"], json!(2), "{row}");
    assert_eq!(fake.branches(OWNER, REPO).len(), 2);
    assert_eq!(fake.pulls(OWNER, REPO).len(), 1);
    fake.add_token(OWNER, REPO, TOKEN, false);
    change_config(&h, tenant, "Git Reviewers").await;
    let (_, row) = pushed(&h, tenant).await;
    failed_with(&row, "INSUFFICIENT_ACCESS");
    assert_eq!(row["attempts"], json!(1), "{row}");
}

/// The seeded drift job's id in `tenant`.
async fn drift_job(h: &Harness, tenant: &T) -> String {
    let (status, body) = h
        .get(
            &api_path(tenant, "scheduled-jobs?filter[name][eq]=config-git-drift"),
            tenant,
            tenant.admin,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    body["data"][0]["id"].as_str().unwrap().to_owned()
}

/// Runs drift now: the run's status, error detail and output.
async fn drift(h: &Harness, tenant: &T) -> (String, Option<String>, Value) {
    let job = drift_job(h, tenant).await;
    let body = json!({"data": {"type": "job-runs", "relationships": {
        "scheduledJob": {"data": {"type": "scheduled-jobs", "id": job}}}}});
    let (status, created) = h
        .call(
            Method::POST,
            &api_path(tenant, "job-runs"),
            tenant,
            Some(tenant.admin),
            Some(body),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let run = crate::testing::parse_any(&resource_id(&created)).unwrap();
    let mut admin = h.tdb.admin().await;
    for _ in 0..600 {
        let row: (String, Option<String>, Option<Value>) =
            sqlx::query_as("SELECT status, error_detail, output FROM job_run WHERE id = $1")
                .bind(run)
                .fetch_one(&mut admin)
                .await
                .unwrap();
        if matches!(row.0.as_str(), "SUCCEEDED" | "FAILED") {
            return (row.0, row.1, row.2.unwrap_or(Value::Null));
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("drift run {run} did not finish");
}

/// C9, C10: drift without a connection does nothing; with one it compares as a push would, as
/// counts only, writes nothing to GitHub, and is in sync after a merged save until a change.
#[sqlx::test(migrations = false)]
async fn drift_counts_match_a_push_on_the_same_head(pool: PgPoolOptions, connect: PgConnectOptions) {
    let (h, port, fake) = stand_in(pool, connect, &[]).await;
    let tenant = &h.b;
    installed(&h, tenant).await;
    let (status, _, output) = drift(&h, tenant).await;
    assert_eq!(status, "SUCCEEDED");
    assert_eq!(output, json!({"configured": false}));
    connected(&h, tenant, port, &fake).await;
    let (status, detail, output) = drift(&h, tenant).await;
    assert_eq!(status, "SUCCEEDED", "{detail:?}");
    let (_, row) = pushed(&h, tenant).await;
    committed(&row);
    assert_eq!(output["configured"], json!(true));
    assert_eq!(output["inSync"], json!(false));
    assert_eq!(output["written"], row["written"]);
    assert_eq!(output["removed"], row["removed"]);
    assert_eq!(output["unchanged"], row["unchanged"]);
    assert_eq!(output["baseBranch"], json!("main"));
    // Sorted: the workspace unifies serde_json's `preserve_order`.
    let mut keys: Vec<&String> = output.as_object().unwrap().keys().collect();
    keys.sort_unstable();
    assert_eq!(
        keys,
        [
            "baseBranch",
            "commit",
            "configured",
            "environment",
            "inSync",
            "removed",
            "repository",
            "unchanged",
            "written"
        ]
    );
    let number = fake.pulls(OWNER, REPO)[0].number;
    let merged = fake.merge_pull(OWNER, REPO, number, true).unwrap();
    fake.clear_requests();
    let (_, _, output) = drift(&h, tenant).await;
    assert_eq!(output["inSync"], json!(true), "{output}");
    assert_eq!(output["commit"], json!(merged));
    change_config(&h, tenant, "Git Reviewers").await;
    let (_, _, output) = drift(&h, tenant).await;
    assert_eq!(output["inSync"], json!(false), "{output}");
    assert_eq!(output["written"], json!(1), "{output}");
    assert!(
        fake.requests().iter().all(|r| !r.kind.is_some_and(CallKind::write)),
        "drift writes nothing"
    );
    let rows = audited(&h, tenant, 1).await;
    assert!(
        rows.iter()
            .any(|(kind, details)| kind == "vault-credential.read" && details["capability"] == json!("config.git")),
        "{rows:?}"
    );
}

/// C12: a canary token through a push and a drift run (the stand-in echoing it in its error
/// bodies) reaches no table, NATS message or answer.
#[sqlx::test(migrations = false)]
async fn the_token_reaches_no_row_log_event_or_audit(pool: PgPoolOptions, connect: PgConnectOptions) {
    let (h, port, fake) = stand_in(pool, connect, &[]).await;
    let tenant = &h.b;
    let canary = "ghCanaryToken7Q";
    fake.add_repository(OWNER, REPO, &[("README.md", "x\n")]).unwrap();
    fake.add_token(OWNER, REPO, canary, true);
    fake.echo_token(true);
    credential(&h, tenant, port, "git", canary).await;
    tenant_set(&h, tenant, "config.git.credential", json!("git")).await;
    installed(&h, tenant).await;
    fake.fault(CallKind::CreatePull, Fault::Status(422));
    let (id, row) = pushed(&h, tenant).await;
    assert_eq!(row["status"], json!("FAILED"), "{row}");
    committed(&pushed(&h, tenant).await.1);
    drift(&h, tenant).await;
    let (_, body) = h
        .get(&api_path(tenant, &format!("{PUSHES}/{id}")), tenant, tenant.admin)
        .await;
    assert!(!body.to_string().contains(canary));
    assert_eq!(tables_holding(&h, canary).await, Vec::<String>::new());
    assert_eq!(messages_holding(&h, canary).await, Vec::<String>::new());
}

/// C1: the credential the connection names cannot be deleted, and the setting must name a
/// `github-token`.
#[sqlx::test(migrations = false)]
async fn a_connected_credential_is_in_use(pool: PgPoolOptions, connect: PgConnectOptions) {
    let (h, port, fake) = stand_in(pool, connect, &[]).await;
    let tenant = &h.b;
    connected(&h, tenant, port, &fake).await;
    let (status, body) = h
        .get(
            &api_path(tenant, "credentials?filter[name][eq]=git"),
            tenant,
            tenant.admin,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let id = body["data"][0]["id"].as_str().unwrap().to_owned();
    let (status, body) = h.delete(tenant, tenant.admin, "credentials", &id).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(code(&body), "IN_USE");
    let (status, body) = tenant_value(&h, tenant, "config.git.credential", json!("missing")).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(body["errors"][0]["source"]["pointer"], json!("/data/attributes/value"));
    tenant_set(&h, tenant, "config.git.credential", Value::Null).await;
    let (status, body) = h.delete(tenant, tenant.admin, "credentials", &id).await;
    assert!(status.is_success(), "{body}");
}

/// C2: a local setting's values are in no export.
#[sqlx::test(migrations = false)]
async fn local_setting_values_are_not_exported(pool: PgPoolOptions, connect: PgConnectOptions) {
    let (h, port, fake) = stand_in(pool, connect, &[]).await;
    let tenant = &h.b;
    connected(&h, tenant, port, &fake).await;
    tenant_set(&h, tenant, "config.git.branch-prefix", json!("kelta/env/")).await;
    tenant_set(&h, tenant, "config.git.path", json!("tenants/b")).await;
    let (status, body) = h
        .call(
            Method::POST,
            &format!("/{}/api/admin/config/exports", tenant.slug),
            tenant,
            Some(tenant.admin),
            Some(json!({"data": {"type": "config-exports", "attributes": {}}})),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let files = body["data"]["attributes"]["files"].as_array().unwrap();
    assert!(!files.is_empty());
    for file in files {
        let content = file["content"].as_str().unwrap();
        assert!(!content.contains("config.git."), "{}", file["path"]);
    }
}

/// C2: a local setting's value in a tree is `422 ITEM_NOT_WRITABLE`, as a protected one is: no
/// apply can carry a connection to another environment.
#[sqlx::test(migrations = false)]
async fn a_local_setting_in_a_tree_is_item_not_writable(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let mut tree = h.tree(&h.b).await.authored();
    tree.add_setting("config.git.branch", json!("main"));
    let (status, refused) = h.plan(&h.b, h.b.admin, &tree, json!({})).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{refused}");
    assert_eq!(refused["errors"][0]["code"], "ITEM_NOT_WRITABLE", "{refused}");
}

/// C2: a tree never holds the tenant's local values, so a full plan of it never deletes them.
#[sqlx::test(migrations = false)]
async fn a_local_value_never_plans_a_delete(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    // A full tree holds at least one item (`TREE_EMPTY`).
    change_config(&h, &h.b, "Git Reviewers").await;
    tenant_set(&h, &h.b, "config.git.branch", json!("main")).await;
    tenant_set(&h, &h.b, "config.git.environment", json!("staging")).await;
    let tree = h.tree(&h.b).await.authored();
    let (status, plan) = h.plan(&h.b, h.b.admin, &tree, json!({})).await;
    assert_eq!(status, StatusCode::OK, "{plan}");
    assert_eq!(plan["data"]["attributes"]["steps"], json!([]), "{plan}");
    let (status, applied) = h.apply(&h.b, h.b.admin, &tree, &plan, json!({})).await;
    assert_eq!(status, StatusCode::OK, "{applied}");
    let mut admin = h.tdb.admin().await;
    let kept: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM setting_value WHERE tenant_id = $1 AND key IN ('config.git.branch', 'config.git.environment')",
    )
    .bind(h.b.uuid())
    .fetch_one(&mut admin)
    .await
    .unwrap();
    assert_eq!(kept, 2);
}

/// C2 (spec p2/37 R14): `config.managed-by-git: block` refuses the tenant admin's other writes but
/// admits the local settings, which no apply can write.
#[sqlx::test(migrations = false)]
async fn managed_by_git_block_admits_local_settings(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    tenant_set(&h, &h.b, "config.managed-by-git", json!("block")).await;
    let (status, refused) = tenant_value(&h, &h.b, "query.page-size.default", json!(7)).await;
    assert!(!status.is_success(), "{refused}");
    assert_eq!(refused["errors"][0]["code"], "CONFIG_MANAGED_BY_GIT", "{refused}");
    tenant_set(&h, &h.b, "config.git.branch", json!("main")).await;
    tenant_set(&h, &h.b, "config.git.branch", json!("release")).await;
    tenant_set(&h, &h.b, "config.git.environment", json!("staging")).await;
}

/// C1: `config.git.credential` names one of the tenant's own credentials: a name no credential has
/// is `400 reference` at the value, on the settings route and on generic `setting-values` CRUD,
/// and nothing is stored.
#[sqlx::test(migrations = false)]
async fn a_tenant_credential_reference_is_checked(pool: PgPoolOptions, connect: PgConnectOptions) {
    let (h, port, _fake) = stand_in(pool, connect, &[]).await;
    let (status, body) = tenant_value(&h, &h.b, "config.git.credential", json!("nope")).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(
        body["errors"][0]["source"]["pointer"],
        json!("/data/attributes/value"),
        "{body}"
    );
    assert_eq!(body["errors"][0]["code"], json!("reference"), "{body}");
    let generic = json!({"scope": "tenant", "key": "config.git.credential", "value": "nope"});
    let (status, body) = h.post(&h.b, h.b.admin, "setting-values", generic).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(body["errors"][0]["code"], json!("reference"), "{body}");
    // Tenant A's credential is not tenant B's.
    credential(&h, &h.a, port, "git", TOKEN).await;
    let (status, body) = tenant_value(&h, &h.b, "config.git.credential", json!("git")).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    credential(&h, &h.b, port, "git", TOKEN).await;
    tenant_set(&h, &h.b, "config.git.credential", json!("git")).await;
}

/// C3: push rows are not config: no export holds them.
#[sqlx::test(migrations = false)]
async fn push_rows_are_not_config(pool: PgPoolOptions, connect: PgConnectOptions) {
    let (h, port, fake) = stand_in(pool, connect, &[]).await;
    let tenant = &h.b;
    connected(&h, tenant, port, &fake).await;
    let (_, row) = pushed(&h, tenant).await;
    committed(&row);
    let files = h.tree(tenant).await;
    for file in &files.0 {
        let path = file["path"].as_str().unwrap();
        assert!(!path.contains(PUSHES), "{path}");
        assert!(!file["content"].as_str().unwrap().contains(SAVE_BRANCH), "{path}");
    }
}

/// C5: the export comes first; a refused export fails the push with the export's code and opens,
/// audits and calls nothing.
#[sqlx::test(migrations = false)]
async fn a_refused_export_opens_no_credential(pool: PgPoolOptions, connect: PgConnectOptions) {
    let (h, port, fake) = stand_in(pool, connect, &[("export.max-items", "1")]).await;
    let tenant = &h.b;
    connected(&h, tenant, port, &fake).await;
    fake.clear_requests();
    let (_, row) = pushed(&h, tenant).await;
    failed_with(&row, "EXPORT_LIMIT_EXCEEDED");
    assert!(fake.requests().is_empty(), "{:?}", fake.requests());
    let events: Vec<String> = audited(&h, tenant, 1).await.into_iter().map(|(kind, _)| kind).collect();
    assert_eq!(events, ["config-git.push-requested"]);
}

/// C12: the capability refuses an inactive credential, before any call.
#[sqlx::test(migrations = false)]
async fn the_capability_refuses_an_inactive_credential(pool: PgPoolOptions, connect: PgConnectOptions) {
    let (h, port, fake) = stand_in(pool, connect, &[]).await;
    let tenant = &h.b;
    fake.add_repository(OWNER, REPO, &[("README.md", "x\n")]).unwrap();
    fake.add_token(OWNER, REPO, TOKEN, true);
    let id = credential(&h, tenant, port, "git", TOKEN).await;
    tenant_set(&h, tenant, "config.git.credential", json!("git")).await;
    installed(&h, tenant).await;
    let (status, body) = h
        .patch(tenant, tenant.admin, "credentials", &id, json!({"active": false}))
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    fake.clear_requests();
    let (_, row) = pushed(&h, tenant).await;
    failed_with(&row, "CREDENTIAL_UNAVAILABLE");
    assert!(fake.requests().is_empty(), "{:?}", fake.requests());
}
