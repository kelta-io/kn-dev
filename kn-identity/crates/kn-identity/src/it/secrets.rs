//! Spec p1/09b → Secrets (finding 6, X19): `identity_secrets::tests::*`. A capture layer sees
//! every tracing event and span of requests to the routes this slice adds; no marker value, token,
//! password, ticket or cookie reaches it.

use super::*;

const MARKER_REFRESH: &str = "marker-refresh-param-0101";
const MARKER_REVOKE: &str = "marker-revoke-token-0202";
const MARKER_HINT: &str = "marker-logout-hint-0303";
const MARKER_CURRENT: &str = "marker current password 0404";
const MARKER_NEW: &str = "marker velvet anchor prism 0505";
const MARKER_FORCED_CURRENT: &str = "marker forced current 0606";
const MARKER_FORCED_NEW: &str = "marker quartz willow ember 0707";
const MARKER_CONFIRM: &str = "marker-logout-request-0808";

/// A capture of every tracing field from here on (see `full_flow_and_no_secret_reaches_tracing`
/// for the second dispatcher).
pub(crate) fn capture() -> (Captured, tracing::subscriber::DefaultGuard, tracing::Dispatch) {
    let captured = Captured::default();
    let subscriber = tracing_subscriber::registry().with(
        captured
            .clone()
            .with_filter(tracing_subscriber::filter::LevelFilter::TRACE),
    );
    let second = tracing::Dispatch::new(tracing::subscriber::NoSubscriber::default());
    let guard = tracing::subscriber::set_default(subscriber);
    (captured, guard, second)
}

pub(crate) fn assert_clean(captured: &Captured, secrets: &[String]) {
    let lines = captured.0.lock().unwrap().clone();
    assert!(lines.len() > 5, "the capture saw the requests: {}", lines.len());
    // Every secret here is a long random or marker value; a short cookie value such as the
    // notice's `expired` is no secret.
    let secrets: Vec<&String> = secrets.iter().filter(|s| s.len() >= 16).collect();
    assert!(!secrets.is_empty());
    for line in &lines {
        for secret in &secrets {
            assert!(!line.contains(secret.as_str()), "a secret reached tracing: {line}");
        }
    }
}

/// Finding 6 (X19): one request to each route this slice adds (the refresh grant at
/// `/oauth2/token`, `/oauth2/revoke`, `/connect/logout`, (P4, C20) `/connect/logout/confirm`,
/// `/auth/password/change` and `/change-password`, failing and succeeding) puts no body or query
/// value into tracing.
#[sqlx::test(migrations = false)]
async fn new_route_bodies_are_not_logged(pool: PgPoolOptions, connect: PgConnectOptions) {
    let (captured, _guard, _second) = capture();
    let s = stack(pool, connect).await;
    s.user_with_password("ada@example.test", PASSWORD).await;
    let mut jar = Jar::default();
    let (tokens, mut refresh) = s.tokens(&mut jar, "ada@example.test").await;
    let access = tokens["access_token"].as_str().unwrap().to_owned();
    let mut secrets: Vec<String> = vec![
        PASSWORD.to_owned(),
        access.clone(),
        tokens["id_token"].as_str().unwrap().to_owned(),
        jar.session().unwrap(),
    ];
    secrets.extend(refresh.0.values().cloned());

    // The refresh grant: a refresh token in the body (refused) and the cookie (rotated).
    s.form(
        &format!("/{SLUG}/oauth2/token"),
        &Jar::default(),
        &[
            ("grant_type", "refresh_token"),
            ("client_id", CLIENT),
            ("refresh_token", MARKER_REFRESH),
        ],
    )
    .await;
    assert_eq!(s.refresh(&mut refresh).await.status, 200);
    secrets.extend(refresh.0.values().cloned());
    // Revocation of an unknown token.
    s.form(
        &format!("/{SLUG}/oauth2/revoke"),
        &Jar::default(),
        &[("token", MARKER_REVOKE), ("client_id", CLIENT)],
    )
    .await;
    // End-session with a bad hint, in the query and in the body.
    s.end_session(&mut Jar::default(), "GET", &[("id_token_hint", MARKER_HINT)])
        .await;
    s.end_session(&mut Jar::default(), "POST", &[("id_token_hint", MARKER_HINT)])
        .await;
    // The sign-out confirmation: an unknown ticket, then this browser's own.
    let confirm = format!("/{SLUG}/connect/logout/confirm");
    let mut signed_in = Jar::default();
    s.tokens(&mut signed_in, "ada@example.test").await;
    secrets.push(signed_in.session().unwrap());
    let unknown = s
        .form(&confirm, &signed_in, &[("logout_request", MARKER_CONFIRM)])
        .await;
    assert_eq!(unknown.status, 400, "{}", unknown.body);
    let page = s.end_session(&mut signed_in, "GET", &[]).await;
    assert_eq!(page.status, 200, "{}", page.body);
    let marker = r#"name="logout_request" value=""#;
    let start = page.body.find(marker).unwrap() + marker.len();
    let logout_request = page.body[start..start + page.body[start..].find('"').unwrap()].to_owned();
    let confirmed = s
        .form(&confirm, &signed_in, &[("logout_request", logout_request.as_str())])
        .await;
    assert_eq!(confirmed.status, 200, "{}", confirmed.body);
    secrets.push(logout_request);
    // The self-service change: refused, then done.
    let body = |current: &str, new: &str| {
        json!({"data": {"type": "password-changes", "attributes": {"currentPassword": current, "newPassword": new}}})
            .to_string()
    };
    let path = format!("/{SLUG}/auth/password/change");
    let bearer = [("authorization", format!("Bearer {access}"))];
    let refused = s
        .send(
            "POST",
            &path,
            None,
            &bearer,
            Some(("application/vnd.api+json", body(MARKER_CURRENT, MARKER_NEW))),
        )
        .await;
    assert_eq!(refused.status, 400, "{}", refused.body);
    let changed = s
        .send(
            "POST",
            &path,
            None,
            &bearer,
            Some(("application/vnd.api+json", body(PASSWORD, MARKER_NEW))),
        )
        .await;
    assert_eq!(changed.status, 201, "{}", changed.body);
    // The forced change: refused, then done.
    let root = s.user_with_password("root@example.test", PASSWORD).await;
    let mut admin = s.tdb.admin().await;
    sqlx::query("UPDATE identity.password_credential SET force_change = true WHERE user_id = $1")
        .bind(root.user_id)
        .execute(&mut admin)
        .await
        .unwrap();
    let mut browser = Jar::default();
    let form = s.sign_in(&mut browser, "root@example.test", PASSWORD).await;
    assert_eq!(form.status, 200, "{}", form.body);
    let marker = r#"name="change_request" value=""#;
    let start = form.body.find(marker).unwrap() + marker.len();
    let ticket = form.body[start..start + form.body[start..].find('"').unwrap()].to_owned();
    let post = |current: &'static str| {
        let (ticket, browser) = (ticket.clone(), Jar(browser.0.clone()));
        let s = &s;
        async move {
            s.form(
                &format!("/{SLUG}/change-password"),
                &browser,
                &[
                    ("change_request", ticket.as_str()),
                    ("authorize_url", &Stack::authorize_path(&[])),
                    ("currentPassword", current),
                    ("newPassword", MARKER_FORCED_NEW),
                    ("confirmPassword", MARKER_FORCED_NEW),
                ],
            )
            .await
        }
    };
    assert_eq!(post(MARKER_FORCED_CURRENT).await.status, 200);
    let done = post(PASSWORD).await;
    assert_eq!(done.status, 303, "{}", done.body);
    secrets.push(ticket);
    secrets.push(done.location_query()["code"].clone());
    secrets.extend(browser.0.values().cloned());
    secrets.extend(
        [
            MARKER_REFRESH,
            MARKER_REVOKE,
            MARKER_HINT,
            MARKER_CURRENT,
            MARKER_NEW,
            MARKER_FORCED_CURRENT,
            MARKER_FORCED_NEW,
            MARKER_CONFIRM,
        ]
        .map(str::to_owned),
    );
    s.served.stop().await;
    let lines = captured.0.lock().unwrap().clone();
    assert!(lines.iter().any(|l| l == "action=password.changed"));
    assert!(lines.iter().any(|l| l == "action=password.forced_change_completed"));
    assert!(lines.iter().any(|l| l == "action=password.change_refused"));
    assert!(
        lines.iter().any(|l| l == "confirmed=true"),
        "the confirmation's security line"
    );
    assert_clean(&captured, &secrets);
}

/// Spec 11 review (X19): the refresh cookie's value, in a request's `Cookie` and an answer's
/// `Set-Cookie`, reaches no tracing event at the token or the revocation endpoint.
#[sqlx::test(migrations = false)]
async fn refresh_cookie_is_not_logged(pool: PgPoolOptions, connect: PgConnectOptions) {
    let (captured, _guard, _second) = capture();
    let s = stack(pool, connect).await;
    s.user_with_password("ada@example.test", PASSWORD).await;
    let (_, mut refresh) = s.tokens(&mut Jar::default(), "ada@example.test").await;
    let mut secrets: Vec<String> = refresh.0.values().cloned().collect();
    assert!(!secrets.is_empty(), "the client keeps its refresh token in the cookie");
    for _ in 0..2 {
        assert_eq!(s.refresh(&mut refresh).await.status, 200);
        secrets.extend(refresh.0.values().cloned());
    }
    let revoked = s
        .form(&format!("/{SLUG}/oauth2/revoke"), &refresh, &[("client_id", CLIENT)])
        .await;
    assert_eq!(revoked.status, 200, "{}", revoked.body);
    s.served.stop().await;
    assert_clean(&captured, &secrets);
}
