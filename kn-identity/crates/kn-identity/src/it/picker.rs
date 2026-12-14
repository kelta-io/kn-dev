//! Kn-dev spec p9/02 R11 to R14: the pick in the consent step and the picker.

use super::*;
use crate::testing::root_assignment;

/// The picker request id of a `Location` to the picker, else `None`.
pub(crate) fn picker_of(answer: &Answer) -> Option<String> {
    let location = answer.location();
    let path = location.strip_prefix(ISSUER_BASE)?;
    path.starts_with(&format!("/{SLUG}/assignment-picker?"))
        .then(|| answer.location_query().get("request").cloned())
        .flatten()
}

impl Stack {
    /// `GET I/assignment-picker?request=<id>` with the jar's cookies.
    pub(crate) async fn picker_page(&self, jar: &Jar, request: &str) -> Answer {
        self.send(
            "GET",
            &format!("/{SLUG}/assignment-picker?request={request}"),
            None,
            &[("cookie", jar.header())],
            None,
        )
        .await
    }

    /// `POST I/assignment-picker` from the page.
    pub(crate) async fn pick(&self, jar: &mut Jar, request: &str, assignment: Uuid) -> Answer {
        let answer = self
            .form(
                &format!("/{SLUG}/assignment-picker"),
                jar,
                &[
                    ("assignment_request", request),
                    ("org_assignment", &assignment.to_string()),
                ],
            )
            .await;
        jar.take(&answer);
        answer
    }

    /// Ada with a password and a second live assignment ("Sales"): the sign-in needs the picker.
    pub(crate) async fn ada_with_two(&self) -> (Principal, Uuid, Uuid) {
        let ada = self.user_with_password("ada@example.test", PASSWORD).await;
        let node = self.h.core.add_node("Sales", None);
        let team = self.h.core.add_assignment(self.tenant, ada.user_id, node, "Sales", &[]);
        (ada, team, node)
    }
}

/// The `org_assignment` of the access token a code redeems to.
async fn bound_by(s: &Stack, code: &str) -> Value {
    let answer = s.redeem(code).await;
    assert_eq!(answer.status, 200, "{}", answer.body);
    claims_of(answer.json()["access_token"].as_str().unwrap())["org_assignment"].clone()
}

/// R11, R12: two live assignments and none used: the picker, one row each; the choice binds the
/// code; the next sign-in of any client starts at it (R11 (b)), and `prompt=select_account`
/// shows the picker again: nothing is remembered per client.
#[sqlx::test(migrations = false)]
async fn the_pick_is_not_remembered_per_client(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    let (ada, team, _) = s.ada_with_two().await;
    let mut jar = Jar::default();
    let posted = s.sign_in(&mut jar, "ada@example.test", PASSWORD).await;
    assert_eq!(posted.status, 303, "{}", posted.body);
    let request = picker_of(&posted).expect("the picker");
    let page = s.picker_page(&jar, &request).await;
    assert_eq!(page.status, 200, "{}", page.body);
    assert!(page.body.contains("form id=\"assignment-picker\""));
    assert!(page.body.contains(&team.to_string()));
    assert!(page.body.contains(&root_assignment(s.tenant, ada.user_id).to_string()));
    assert!(page.body.contains("Sales"));

    let chosen = s.pick(&mut jar, &request, team).await;
    assert_eq!(chosen.status, 303, "{}", chosen.body);
    let code = chosen.location_query()["code"].clone();
    assert_eq!(bound_by(&s, &code).await, json!(team));

    // R11 (b): the silent sign-in from the session starts at the one used last.
    let silent = s.authorize(&mut jar).await;
    assert_eq!(silent.status, 302, "{}", silent.body);
    let code = silent.location_query()["code"].clone();
    assert_eq!(bound_by(&s, &code).await, json!(team));

    // R11 (a): `prompt=select_account` asks again.
    let asked = s.authorize_with(&mut jar, &[("prompt", "select_account")]).await;
    assert!(picker_of(&asked).is_some(), "{}", asked.location());
    // R14: `prompt=none` that needs the picker shows nothing.
    s.h.core.change_assignment(team, |a| a.last_used_at = None);
    let none = s.authorize_with(&mut jar, &[("prompt", "none")]).await;
    assert_eq!(
        none.location_query().get("error").map(String::as_str),
        Some("account_selection_required"),
        "{}",
        none.location()
    );
}

/// R12: the request is bound to the browser that signed in: another browser's cookie is the
/// `400` page and spends nothing.
#[sqlx::test(migrations = false)]
async fn ticket_is_bound_to_the_browser(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    let (_, team, _) = s.ada_with_two().await;
    let mut jar = Jar::default();
    let posted = s.sign_in(&mut jar, "ada@example.test", PASSWORD).await;
    let request = picker_of(&posted).unwrap();
    let mut other = Jar::default();
    assert_eq!(s.picker_page(&other, &request).await.status, 400);
    assert_eq!(s.pick(&mut other, &request, team).await.status, 400);
    // The owner still picks.
    let chosen = s.pick(&mut jar, &request, team).await;
    assert_eq!(chosen.status, 303, "{}", chosen.body);
    assert!(chosen.location_query().contains_key("code"));
}

/// R12: an id that is not one of the live assignments spends nothing; a used request is `400`.
#[sqlx::test(migrations = false)]
async fn a_spent_ticket_spends_nothing(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    let (_, team, _) = s.ada_with_two().await;
    let bob = s.user("bob@example.test").await;
    let mut jar = Jar::default();
    let posted = s.sign_in(&mut jar, "ada@example.test", PASSWORD).await;
    let request = picker_of(&posted).unwrap();
    let foreign = s.pick(&mut jar, &request, root_assignment(s.tenant, bob.user_id)).await;
    assert_eq!(foreign.status, 400, "{}", foreign.body);
    let chosen = s.pick(&mut jar, &request, team).await;
    assert_eq!(chosen.status, 303, "{}", chosen.body);
    let again = s.pick(&mut jar, &request, team).await;
    assert_eq!(again.status, 400, "{}", again.body);
}

/// R12: an expired request is the `400` page.
#[sqlx::test(migrations = false)]
async fn an_expired_ticket_answers_400(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    let (_, team, _) = s.ada_with_two().await;
    let mut jar = Jar::default();
    let posted = s.sign_in(&mut jar, "ada@example.test", PASSWORD).await;
    let request = picker_of(&posted).unwrap();
    s.h.clock.advance(std::time::Duration::from_secs(3600));
    assert_eq!(s.picker_page(&jar, &request).await.status, 400);
    assert_eq!(s.pick(&mut jar, &request, team).await.status, 400);
}

/// R13: no live assignment the method allows: `access_denied` "No active assignment", the session
/// stays.
#[sqlx::test(migrations = false)]
async fn no_live_assignment_no_code(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    let ada = s.user_with_password("ada@example.test", PASSWORD).await;
    let mut jar = Jar::default();
    s.code(&mut jar, "ada@example.test").await;
    s.h.core
        .suspend_assignment(root_assignment(s.tenant, ada.user_id), Timestamp::now());
    let posted = s.authorize(&mut jar).await;
    assert!(jar.session().is_some(), "the session stays");
    let query = posted.location_query();
    assert_eq!(
        query.get("error").map(String::as_str),
        Some("access_denied"),
        "{}",
        posted.location()
    );
    assert_eq!(
        query.get("error_description").map(String::as_str),
        Some(crate::assignments::picker::NO_ACTIVE_ASSIGNMENT)
    );
}

/// Kn-dev spec p9/10 R31: on a custom host, R11 (b) and (c) consider only the live assignments at
/// or below its node, so the one used last elsewhere is not picked; with two there and none used,
/// `prompt=none` is `account_selection_required` and the picker shows every row, those at or
/// below the host node first.
#[sqlx::test(migrations = false)]
async fn host_node_orders_the_picker(pool: PgPoolOptions, connect: PgConnectOptions) {
    use crate::it::hosts::{HOST, HOST_CALLBACK, HOST_ORIGIN};
    let s = stack(pool, connect).await;
    let (ada, team, sales) = s.ada_with_two().await;
    let support = s.h.core.add_node("Support", None);
    let elsewhere = s.h.core.add_assignment(s.tenant, ada.user_id, support, "Support", &[]);
    s.h.custom_host(HOST, s.tenant, sales).await;

    // "Support" is used last (picked on the issuer's own callback).
    let mut jar = Jar::default();
    let posted = s.sign_in(&mut jar, "ada@example.test", PASSWORD).await;
    let request = picker_of(&posted).expect("the picker");
    let chosen = s.pick(&mut jar, &request, elsewhere).await;
    assert!(chosen.location_query().contains_key("code"), "{}", chosen.location());

    // On the host: (b) skips it, (c) binds the one at the host node; no picker.
    let asked = s.host_authorize(&mut jar, &[]).await;
    assert!(asked.location().starts_with(HOST_CALLBACK), "{}", asked.location());
    let code = asked.location_query()["code"].clone();
    let answer = s.host_redeem(&code, Some(HOST), HOST_ORIGIN).await;
    assert_eq!(answer.status, 200, "{}", answer.body);
    let claims = claims_of(answer.json()["access_token"].as_str().unwrap());
    assert_eq!(claims["org_assignment"], json!(team.to_string()));

    // Bob: the root, "Sales" and "East" below it, none used: (c) finds two at the host.
    let bob = s.user_with_password("bob@example.test", PASSWORD).await;
    let root = root_assignment(s.tenant, bob.user_id);
    let bob_sales = s.h.core.add_assignment(s.tenant, bob.user_id, sales, "Sales", &[]);
    let east = s.h.core.add_node("East", Some(sales));
    let bob_east = s.h.core.add_assignment(s.tenant, bob.user_id, east, "East", &[]);
    let mut jar = Jar::default();
    let posted = s.host_sign_in(&mut jar, "bob@example.test", &[]).await;
    let request = picker_of(&posted).expect("the picker");
    let page = s.picker_page(&jar, &request).await;
    assert_eq!(page.status, 200, "{}", page.body);
    let at = |id: Uuid| {
        page.body
            .find(&id.to_string())
            .unwrap_or_else(|| panic!("{id}: {}", page.body))
    };
    assert!(at(bob_sales) < at(root) && at(bob_east) < at(root), "{}", page.body);
    let none = s.host_authorize(&mut jar, &[("prompt", "none")]).await;
    assert!(none.location().starts_with(HOST_CALLBACK), "{}", none.location());
    assert_eq!(none.location_query()["error"], "account_selection_required");
    // Any row may be chosen.
    let chosen = s.pick(&mut jar, &request, root).await;
    assert!(chosen.location().starts_with(HOST_CALLBACK), "{}", chosen.location());
}

/// Kn-dev spec p9/08 R16, p9/10 R31: `kn_org_node` never picks, on the issuer's callback or on a
/// custom host: with two live assignments and none used, the hint naming one still shows the
/// picker.
#[sqlx::test(migrations = false)]
async fn the_hint_never_picks(pool: PgPoolOptions, connect: PgConnectOptions) {
    use crate::it::hosts::HOST;
    let s = stack(pool, connect).await;
    let (_, _, sales) = s.ada_with_two().await;
    let hint = sales.to_string();
    let mut jar = Jar::default();
    let posted = s
        .sign_in_with(&mut jar, "ada@example.test", PASSWORD, &[("kn_org_node", &hint)])
        .await;
    assert!(picker_of(&posted).is_some(), "the picker: {}", posted.location());

    s.h.custom_host(HOST, s.tenant, s.tenant).await;
    let mut jar = Jar::default();
    let posted = s
        .host_sign_in(&mut jar, "ada@example.test", &[("kn_org_node", &hint)])
        .await;
    assert!(picker_of(&posted).is_some(), "the picker: {}", posted.location());
}

/// Kn-dev spec p9/09 R28: the sign-in data with a tenant-wide password method and the `oidc`
/// method `corp` bound to `node`.
fn with_node_method(s: &Stack, node: Uuid) {
    let mut data = crate::testing::seeded_sign_in();
    data["methods"].as_array_mut().unwrap().push(json!({
        "name": "corp", "kind": "oidc", "label": "Corp", "position": 10,
        "userTypes": ["INTERNAL"], "provider": "corp-idp", "mfa": {"required": "never"},
        "orgNodeId": node,
        "oidc": {"displayName": "Corp", "issuer": "https://idp.corp.test", "clientId": "c",
                 "authorizationEndpoint": "https://idp.corp.test/a",
                 "tokenEndpoint": "https://idp.corp.test/t", "jwksUri": "https://idp.corp.test/j",
                 "tokenEndpointAuthMethod": "client_secret_basic", "scopes": ["openid", "email"],
                 "idTokenSigningAlgs": ["RS256"], "linkRule": "verified-email", "emailTrust": "claim",
                 "issParameterSupported": false},
    }));
    s.h.core.set_sign_in(crate::testing::SignInStub::Data(data));
}

/// The `href` of the picker page's `a#assignment-other-<assignment>`, as a path.
fn other_link(page: &Answer, assignment: Uuid) -> String {
    let marker = format!("id=\"assignment-other-{assignment}\" href=\"");
    let at = page
        .body
        .find(&marker)
        .unwrap_or_else(|| panic!("no link: {}", page.body))
        + marker.len();
    let href = &page.body[at..at + page.body[at..].find('"').unwrap()];
    let href = href.replace("&#x2f;", "/").replace("&#x3d;", "=").replace("&amp;", "&");
    href.strip_prefix(ISSUER_BASE).unwrap_or(&href).to_owned()
}

/// Ada signed in by password at her root assignment, with a second one at `node`, whose policy
/// allows only `corp`; then `prompt=select_account`'s picker: `(ada, team, jar, request)`.
async fn picker_with_a_disabled_row(s: &Stack) -> (Principal, Uuid, Uuid, Jar, String) {
    let (ada, team, node) = s.ada_with_two().await;
    s.h.core.set_node_policy(node, crate::it::assignments::only(&["corp"]));
    with_node_method(s, node);
    let mut jar = Jar::default();
    let posted = s.sign_in(&mut jar, "ada@example.test", PASSWORD).await;
    assert_eq!(posted.status, 303, "{}", posted.body);
    let request = match picker_of(&posted) {
        Some(request) => request,
        None => {
            let asked = s.authorize_with(&mut jar, &[("prompt", "select_account")]).await;
            picker_of(&asked).expect("the picker")
        }
    };
    (ada, team, node, jar, request)
}

/// Kn-dev spec p9/09 R28: a disabled row links to `I/assignment-picker/other`, which sets the
/// session aside (purging nothing) and shows the sign-in page discovering at the row's node, so
/// that node's method is offered there.
#[sqlx::test(migrations = false)]
async fn other_method_link_sets_the_session_aside(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    let (ada, team, node, jar, request) = picker_with_a_disabled_row(&s).await;
    let page = s.picker_page(&jar, &request).await;
    assert_eq!(page.status, 200, "{}", page.body);
    let session = s.session_key_of(ada.user_id, &jar);
    let link = other_link(&page, team);
    assert!(!page.body.contains(&format!(
        "id=\"assignment-other-{}\"",
        root_assignment(s.tenant, ada.user_id)
    )));
    let answer = s.send("GET", &link, None, &[("cookie", jar.header())], None).await;
    assert_eq!(answer.status, 303, "{}", answer.body);
    let login = answer.location();
    let login = login.strip_prefix(ISSUER_BASE).unwrap_or(&login).to_owned();
    assert!(login.starts_with(&format!("/{SLUG}/login?auth_request=")), "{login}");
    assert!(s.has_session(&session).await, "nothing is purged");
    let shown = s.send("GET", &login, None, &[("cookie", jar.header())], None).await;
    assert_eq!(shown.status, 200, "{}", shown.body);
    assert!(shown.body.contains("id=\"method-corp\""), "{}", shown.body);
    assert_eq!(s.h.core.sign_in_queries().last().unwrap().0, Some(node));
}

/// Kn-dev spec p9/09 R28: the route is bound to the picker's browser, and only a live assignment
/// of the request's user names its node: any other id, or a suspended one, discovers at the root.
#[sqlx::test(migrations = false)]
async fn other_route_needs_a_live_assignment(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    let (_, team, _, jar, request) = picker_with_a_disabled_row(&s).await;
    let page = s.picker_page(&jar, &request).await;
    let link = other_link(&page, team);
    // Another browser.
    let other = s.send("GET", &link, None, &[], None).await;
    assert_eq!(other.status, 400, "{}", other.body);
    // Not a live assignment: the root.
    let bob = s.user("bob@example.test").await;
    let foreign = link.replace(&team.to_string(), &root_assignment(s.tenant, bob.user_id).to_string());
    s.h.core.suspend_assignment(team, Timestamp::now());
    for path in [foreign, link] {
        let answer = s.send("GET", &path, None, &[("cookie", jar.header())], None).await;
        assert_eq!(answer.status, 303, "{}", answer.body);
        let login = answer.location();
        let login = login.strip_prefix(ISSUER_BASE).unwrap_or(&login).to_owned();
        let shown = s.send("GET", &login, None, &[("cookie", jar.header())], None).await;
        assert_eq!(shown.status, 200, "{}", shown.body);
        assert!(!shown.body.contains("id=\"method-corp\""), "{}", shown.body);
        assert_eq!(s.h.core.sign_in_queries().last().unwrap().0, None, "the root");
    }
}
