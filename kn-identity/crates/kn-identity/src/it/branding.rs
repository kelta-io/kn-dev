//! Kn-dev spec p9/08 R15, R16: the branding node of kn-identity's pages over the served routes,
//! with core's stand-in answering the brand of the node a page sends as `orgNode`.

use super::*;
use crate::it::consent::{APP, request_of, web_app};
use crate::it::picker::picker_of;
use crate::testing::{SignInStub, root_assignment, seeded_sign_in};

const ROOT_BRAND: &str = "Root Brand";
const SALES_BRAND: &str = "Sales Brand";

/// `<title>` of a page branded `name`.
fn titled(name: &str) -> String {
    format!("<title>{name}</title>")
}

impl Stack {
    /// A node "Sales" under the root, branded [`SALES_BRAND`]; the root branded [`ROOT_BRAND`].
    fn sales_node(&self) -> Uuid {
        let node = self.h.core.add_node("Sales", None);
        self.h.core.set_brand(node, SALES_BRAND);
        self.h.core.set_brand(self.tenant, ROOT_BRAND);
        node
    }

    /// `GET` of `path` with no cookie.
    async fn plain_page(&self, path: &str) -> Answer {
        self.send("GET", path, None, &[], None).await
    }

    /// The `orgNode` the last sign-in data read sent.
    fn last_node(&self) -> Option<Uuid> {
        *self.h.core.sign_in_nodes().last().expect("a sign-in data read")
    }
}

/// R15 (a): after the pick, the consent page and the MFA step are branded by the picked
/// assignment's node; the picker before it, by the root (no hint).
#[sqlx::test(migrations = false)]
async fn the_picked_node_brands_consent_and_mfa(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    web_app(&s, APP).await;
    let support = s.h.core.add_node("Support", None);
    s.h.core.set_brand(support, "Support Brand");
    s.h.core.set_brand(s.tenant, ROOT_BRAND);
    let bob = s.user_with_password("bob@example.test", PASSWORD).await;
    let team = s.h.core.add_assignment(s.tenant, bob.user_id, support, "Support", &[]);

    // Consent: the picker at the root, then the consent page at the picked node.
    let mut jar = Jar::default();
    let posted = s
        .app_sign_in(&mut jar, "bob@example.test", APP, "openid email", &[])
        .await;
    let picker = picker_of(&posted).expect("the picker");
    let page = s.picker_page(&jar, &picker).await;
    assert_eq!(page.status, 200, "{}", page.body);
    assert!(page.body.contains(&titled(ROOT_BRAND)), "{}", page.body);
    assert_eq!(s.last_node(), None);
    let picked = s.pick(&mut jar, &picker, team).await;
    let request = request_of(&picked).unwrap_or_else(|| panic!("consent: {}", picked.location()));
    let page = s.consent_page(&jar, &request).await;
    assert_eq!(page.status, 200, "{}", page.body);
    assert!(page.body.contains(&titled("Support Brand")), "{}", page.body);
    assert_eq!(s.last_node(), Some(support));

    // MFA: the step-up sign-in for the picked "Sales" assignment and its MFA step.
    let mut data = seeded_sign_in();
    data["methods"][0]["mfa"] = json!({ "required": "profiles", "profiles": ["Sales"] });
    s.h.core.set_sign_in(SignInStub::Data(data));
    let (ada, sales_team, node) = s.ada_with_two().await;
    s.h.core.set_brand(node, SALES_BRAND);
    let mut jar = Jar::default();
    let posted = s.sign_in(&mut jar, "ada@example.test", PASSWORD).await;
    let request = picker_of(&posted).expect("the picker, no MFA step yet");
    let root = s.pick(&mut jar, &request, root_assignment(s.tenant, ada.user_id)).await;
    assert!(root.location_query().contains_key("code"), "{}", root.location());
    let asked = s.authorize_with(&mut jar, &[("prompt", "select_account")]).await;
    let request = picker_of(&asked).unwrap();
    let step_up = s.pick(&mut jar, &request, sales_team).await;
    assert_eq!(step_up.status, 303, "{}", step_up.body);
    let login = step_up.location().strip_prefix(ISSUER_BASE).unwrap().to_owned();
    let page = s.send("GET", &login, None, &[("cookie", jar.header())], None).await;
    assert_eq!(page.status, 200, "{}", page.body);
    assert!(
        page.body.contains(&titled(SALES_BRAND)),
        "the step-up sign-in: {}",
        page.body
    );
    let auth_request = step_up.location_query()["auth_request"].clone();
    let page = s
        .form(
            &format!("/{SLUG}/login"),
            &jar,
            &[
                ("auth_request", &auth_request),
                ("authorize_url", &Stack::authorize_path(&[("prompt", "select_account")])),
                ("username", "ada@example.test"),
                ("password", PASSWORD),
            ],
        )
        .await;
    assert_eq!(page.status, 200, "{}", page.body);
    assert!(page.body.contains("mfa_request"), "the MFA step: {}", page.body);
    assert!(page.body.contains(&titled(SALES_BRAND)), "{}", page.body);
    assert_eq!(s.last_node(), Some(node));
}

/// R15 (c): forgot-password, magic-link, claim and verify-email take their own `kn_org_node`;
/// the form posts it back, so the answer is branded too. A node core does not know is the root.
#[sqlx::test(migrations = false)]
async fn a_page_outside_an_authorization_takes_the_parameter(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    let node = s.sales_node();
    for path in ["forgot-password", "magic-link/continue", "claim", "verify-email"] {
        let page = s.plain_page(&format!("/{SLUG}/{path}?kn_org_node={node}")).await;
        assert_eq!(page.status, 200, "{path}: {}", page.body);
        assert!(page.body.contains(&titled(SALES_BRAND)), "{path}: {}", page.body);
        assert!(page.body.contains(&format!("kn_org_node={node}")), "{path}: the action");
        assert_eq!(s.last_node(), Some(node), "{path}");
        let page = s.plain_page(&format!("/{SLUG}/{path}")).await;
        assert!(page.body.contains(&titled(ROOT_BRAND)), "{path}: {}", page.body);
        assert!(!page.body.contains("kn_org_node"), "{path}");
        assert_eq!(s.last_node(), None, "{path}");
        // Core answers the root for a node it does not hold: no parameter goes back.
        let unknown = Uuid::now_v7();
        let page = s.plain_page(&format!("/{SLUG}/{path}?kn_org_node={unknown}")).await;
        assert!(page.body.contains(&titled(ROOT_BRAND)), "{path}: {}", page.body);
        assert!(!page.body.contains("kn_org_node"), "{path}");
    }
    // The post's answer (an unknown address) is branded by the parameter of its action.
    let answer = s
        .form(
            &format!("/{SLUG}/forgot-password?kn_org_node={node}"),
            &Jar::default(),
            &[("email", "nobody@example.test")],
        )
        .await;
    assert_eq!(answer.status, 200, "{}", answer.body);
    assert!(answer.body.contains(&titled(SALES_BRAND)), "{}", answer.body);
}

/// R15: a value that is not one UUID other than the root is no hint: never sent to core, never
/// an error.
#[sqlx::test(migrations = false)]
async fn a_malformed_hint_is_ignored(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    let node = s.sales_node();
    let root = s.tenant.to_string();
    let twice = format!("{node}&kn_org_node={node}");
    for value in ["not-a-uuid", "", "%00", root.as_str(), twice.as_str()] {
        let page = s
            .plain_page(&format!("/{SLUG}/forgot-password?kn_org_node={value}"))
            .await;
        assert_eq!(page.status, 200, "{value}: {}", page.body);
        assert!(page.body.contains(&titled(ROOT_BRAND)), "{value}: {}", page.body);
        assert_eq!(s.last_node(), None, "{value}");
    }
    let mut jar = Jar::default();
    let answer = s.authorize_with(&mut jar, &[("kn_org_node", "not-a-uuid")]).await;
    assert_eq!(answer.status, 302, "{}", answer.body);
    let login = answer.location().strip_prefix(ISSUER_BASE).unwrap().to_owned();
    let page = s.send("GET", &login, None, &[("cookie", jar.header())], None).await;
    assert_eq!(page.status, 200, "{}", page.body);
    assert!(page.body.contains(&titled(ROOT_BRAND)), "{}", page.body);
    assert_eq!(s.last_node(), None);
}

/// R15 (b), R16: the request's hint brands the sign-in page, and nothing else: the code, the
/// grant and the tokens are bound at the root assignment, and no audit entry names the node.
#[sqlx::test(migrations = false)]
async fn the_hint_never_reaches_a_token_or_the_audit_log(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    let node = s.sales_node();
    let ada = s.user_with_password("ada@example.test", PASSWORD).await;
    let hint = node.to_string();
    let extra = [("kn_org_node", hint.as_str())];
    let mut jar = Jar::default();
    let answer = s.authorize_with(&mut jar, &extra).await;
    assert_eq!(answer.status, 302, "{}", answer.body);
    let login = answer.location().strip_prefix(ISSUER_BASE).unwrap().to_owned();
    let page = s.send("GET", &login, None, &[("cookie", jar.header())], None).await;
    assert!(page.body.contains(&titled(SALES_BRAND)), "{}", page.body);
    assert_eq!(s.last_node(), Some(node));

    let posted = s.sign_in_with(&mut jar, "ada@example.test", PASSWORD, &extra).await;
    assert_eq!(posted.status, 303, "{}", posted.body);
    let code = posted.location_query()["code"].clone();
    let answer = s.redeem(&code).await;
    assert_eq!(answer.status, 200, "{}", answer.body);
    let tokens = answer.json();
    let access = claims_of(tokens["access_token"].as_str().unwrap());
    assert_eq!(access["org_node"], json!(s.tenant));
    assert_eq!(access["org_assignment"], json!(root_assignment(s.tenant, ada.user_id)));
    for token in [&tokens["access_token"], &tokens["id_token"]] {
        let claims = claims_of(token.as_str().unwrap()).to_string();
        assert!(!claims.contains(&hint), "{claims}");
    }

    let mut admin = s.tdb.admin().await;
    let grants: Vec<Option<Uuid>> = sqlx::query_scalar("SELECT org_node_id FROM identity.grant WHERE user_id = $1")
        .bind(ada.user_id)
        .fetch_all(&mut admin)
        .await
        .unwrap();
    assert!(
        !grants.is_empty() && grants.iter().all(|n| *n == Some(s.tenant)),
        "{grants:?}"
    );
    let mut written: Vec<Vec<u8>> = Vec::new();
    for statement in [
        "SELECT payload FROM identity_audit_queue.outbox",
        "SELECT payload FROM identity.outbox",
        "SELECT convert_to(row_to_json(t)::text, 'UTF8') FROM identity.audit_pending t",
        "SELECT convert_to(row_to_json(t)::text, 'UTF8') FROM identity.audit_window t",
    ] {
        written.extend(
            sqlx::query_scalar::<_, Vec<u8>>(statement)
                .fetch_all(&mut admin)
                .await
                .unwrap(),
        );
    }
    assert!(!written.is_empty(), "the sign-in was audited");
    for row in &written {
        assert!(
            !String::from_utf8_lossy(row).contains(&hint),
            "an audit row names the hint"
        );
    }
}

/// R15: a node's external key is no hint: only the node's id is, so a key is never sent to core.
#[sqlx::test(migrations = false)]
async fn an_external_key_hint_is_ignored(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = stack(pool, connect).await;
    s.sales_node();
    for path in ["forgot-password", "claim"] {
        let page = s.plain_page(&format!("/{SLUG}/{path}?kn_org_node=sales-emea")).await;
        assert_eq!(page.status, 200, "{}", page.body);
        assert!(page.body.contains(&titled(ROOT_BRAND)), "{}", page.body);
        assert_eq!(s.last_node(), None);
    }
    let mut jar = Jar::default();
    let answer = s.authorize_with(&mut jar, &[("kn_org_node", "sales-emea")]).await;
    assert_eq!(answer.status, 302, "{}", answer.body);
    let login = answer.location().strip_prefix(ISSUER_BASE).unwrap().to_owned();
    let page = s.send("GET", &login, None, &[("cookie", jar.header())], None).await;
    assert!(page.body.contains(&titled(ROOT_BRAND)), "{}", page.body);
    assert_eq!(s.last_node(), None);
}
