//! spike-f-harness: `gen` writes the Keycloak realm + SP config; `run` drives every check
//! and writes out/results.json.

mod browser;
mod setup;
mod mock;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use browser::{Browser, Form, Page, form};
use setup::RunEnv;
use serde::Serialize;
use serde_json::Value;
use std::future::Future;
use std::path::PathBuf;
use std::time::Instant;

#[derive(Serialize)]
struct CheckResult {
    id: &'static str,
    group: &'static str,
    name: &'static str,
    outcome: &'static str,
    ms: u128,
    detail: String,
}

struct Ctx {
    results: Vec<CheckResult>,
}

type R = Result<String, String>;

impl Ctx {
    async fn check<F: Future<Output = R>>(&mut self, id: &'static str, group: &'static str, name: &'static str, f: F) {
        let t = Instant::now();
        let r = f.await;
        let (outcome, detail) = match r {
            Ok(d) => ("PASS", d),
            Err(d) => ("FAIL", d),
        };
        println!("{outcome:4}  {id:28} {name}\n      {}", detail.replace('\n', " "));
        self.results.push(CheckResult { id, group, name, outcome, ms: t.elapsed().as_millis(), detail });
    }
}

fn snippet(s: &str) -> String {
    s.chars().take(300).collect::<String>().replace('\n', " ")
}

fn decode(f: &Form) -> String {
    f.get("SAMLResponse")
        .and_then(|v| STANDARD.decode(v).ok())
        .map(|b| String::from_utf8_lossy(&b).to_string())
        .unwrap_or_default()
}

/// What the IdP sent: signature placement, encryption algorithms, NameID format.
fn describe(xml: &str) -> String {
    let sigs = xml.matches("SignatureValue>").count() / 2;
    let enc: Vec<&str> = xml
        .match_indices("EncryptionMethod Algorithm=\"")
        .filter_map(|(i, m)| xml[i + m.len()..].split('"').next())
        .collect();
    let fmt = xml
        .split("NameID Format=\"")
        .nth(1)
        .and_then(|s| s.split('"').next())
        .unwrap_or("-");
    format!("signatures={sigs} encrypted={} enc_algs={enc:?} nameid_format={fmt}", xml.contains("EncryptedAssertion"))
}

async fn kc_login_if_needed(b: &Browser, env: &RunEnv, p: Page, user: &str) -> Result<Page, String> {
    if let Some(mut f) = form(&p, Some("kc-form-login")) {
        f.set("username", user);
        f.set("password", &env.user_password);
        let r = b.post(&f).await?;
        return b.follow(r, |_| false).await;
    }
    Ok(p)
}

fn saml_form(p: &Page) -> Result<Form, String> {
    form(p, None)
        .filter(|f| f.get("SAMLResponse").is_some())
        .ok_or_else(|| format!("no SAMLResponse form (status {} at {}): {}", p.status, p.url, snippet(&p.body)))
}

/// SP-initiated: returns the IdP's POST form to the ACS, not yet submitted.
async fn sp_initiated(env: &RunEnv, b: &Browser, key: &str, user: &str, binding: &str, return_to: &str) -> Result<Form, String> {
    let url = format!(
        "{}/saml2/authenticate/{}?binding={binding}&return_to={}",
        env.sp_base,
        env.reg(key),
        url::form_urlencoded::byte_serialize(return_to.as_bytes()).collect::<String>()
    );
    let mut p = b.get(&url).await?;
    if binding == "post" {
        let f = form(&p, None).filter(|f| f.get("SAMLRequest").is_some()).ok_or("SP did not render a POST form")?;
        let req = STANDARD.decode(f.get("SAMLRequest").unwrap_or("")).map_err(|e| e.to_string())?;
        if !String::from_utf8_lossy(&req).contains("SignatureValue") {
            return Err("POST AuthnRequest is not signed".into());
        }
        p = b.post(&f).await?;
    } else {
        let loc = p.location.clone().ok_or(format!("SP did not redirect: {} {}", p.status, snippet(&p.body)))?;
        if !(loc.contains("Signature=") && loc.contains("SigAlg=")) {
            return Err("redirect AuthnRequest is not signed".into());
        }
    }
    let p = b.follow(p, |_| false).await?;
    let p = kc_login_if_needed(b, env, p, user).await?;
    saml_form(&p)
}

async fn idp_initiated(env: &RunEnv, b: &Browser, name: &str, user: &str, relay: Option<&str>) -> Result<Form, String> {
    let mut url = format!("{}/protocol/saml/clients/{name}", env.kc_realm());
    if let Some(r) = relay {
        url.push_str(&format!("?RelayState={}", url::form_urlencoded::byte_serialize(r.as_bytes()).collect::<String>()));
    }
    let p = b.get_follow(&url).await?;
    let p = kc_login_if_needed(b, env, p, user).await?;
    saml_form(&p)
}

async fn whoami(env: &RunEnv, b: &Browser) -> Option<Value> {
    let p = b.get(&format!("{}/__spike/whoami", env.sp_base)).await.ok()?;
    (p.status == 200).then(|| serde_json::from_str(&p.body).ok()).flatten()
}

fn error_code(p: &Page) -> String {
    serde_json::from_str::<Value>(&p.body)
        .ok()
        .and_then(|v| v["errors"][0]["code"].as_str().map(String::from))
        .unwrap_or_else(|| format!("status {} body {}", p.status, snippet(&p.body)))
}

fn expect_redirect(p: &Page, to: &str) -> Result<(), String> {
    if p.status == 303 || p.status == 302 || p.status == 307 {
        if p.location.as_deref() == Some(to) {
            return Ok(());
        }
        return Err(format!("redirected to {:?}, want {to}", p.location));
    }
    Err(format!("ACS refused: {}", error_code(p)))
}

fn expect_reject(p: &Page, code: &str) -> R {
    if p.status == 401 && error_code(p) == code {
        return Ok(format!("rejected with {code}"));
    }
    Err(format!("want 401 {code}, got {} {}", p.status, error_code(p)))
}

/// Full SP-initiated login that must succeed; returns (whoami, IdP response description).
async fn login_ok(env: &RunEnv, b: &Browser, key: &str, binding: &str, return_to: &str) -> Result<(Value, String), String> {
    let f = sp_initiated(env, b, key, "alice", binding, return_to).await?;
    let d = describe(&decode(&f));
    let p = b.post(&f).await?;
    expect_redirect(&p, return_to).map_err(|e| format!("{e}; idp sent {d}"))?;
    let w = whoami(env, b).await.ok_or("no session after ACS")?;
    Ok((w, d))
}

fn user_summary(w: &Value) -> String {
    format!(
        "name_id={} format={} email={} first={} last={} groups={} session_index={}",
        w["name_id"],
        w["name_id_format"],
        w["user"]["email"],
        w["user"]["first_name"],
        w["user"]["last_name"],
        w["user"]["groups"],
        !w["session_index"].is_null()
    )
}

fn expect_alice(w: &Value) -> Result<(), String> {
    let groups: Vec<&str> = w["user"]["groups"].as_array().into_iter().flatten().filter_map(|g| g.as_str()).collect();
    let ok = w["user"]["email"] == "alice@example.test"
        && w["user"]["first_name"] == "Alice"
        && w["user"]["last_name"] == "Example"
        && groups.contains(&"engineering")
        && groups.contains(&"admins");
    if ok { Ok(()) } else { Err(format!("attribute mapping wrong: {}", user_summary(w))) }
}

async fn admin_token(env: &RunEnv) -> Result<String, String> {
    let c = reqwest::Client::new();
    let r: Value = c
        .post(format!("{}/realms/master/protocol/openid-connect/token", env.kc_base))
        .form(&[("grant_type", "password"), ("client_id", "admin-cli"), ("username", &env.kc_admin_user), ("password", &env.kc_admin_password)])
        .send()
        .await
        .map_err(|e| e.to_string())?
        .json()
        .await
        .map_err(|e| e.to_string())?;
    r["access_token"].as_str().map(String::from).ok_or(format!("no admin token: {r}"))
}

async fn set_key_priority(env: &RunEnv, name: &str, priority: u32) -> Result<(), String> {
    let tok = admin_token(env).await?;
    let c = reqwest::Client::new();
    let base = format!("{}/admin/realms/{}/components", env.kc_base, setup::REALM);
    let list: Vec<Value> = c
        .get(format!("{base}?type=org.keycloak.keys.KeyProvider"))
        .bearer_auth(&tok)
        .send()
        .await
        .map_err(|e| e.to_string())?
        .json()
        .await
        .map_err(|e| e.to_string())?;
    let mut comp = list.into_iter().find(|c| c["name"] == name).ok_or(format!("no key {name}"))?;
    comp["config"]["priority"] = serde_json::json!([priority.to_string()]);
    let id = comp["id"].as_str().ok_or("no id")?.to_string();
    let r = c.put(format!("{base}/{id}")).bearer_auth(&tok).json(&comp).send().await.map_err(|e| e.to_string())?;
    if !r.status().is_success() {
        return Err(format!("PUT component: {}", r.status()));
    }
    Ok(())
}

fn pem_body(path: PathBuf) -> String {
    std::fs::read_to_string(path).unwrap_or_default().lines().filter(|l| !l.starts_with("-----")).collect()
}

async fn mock_post(env: &RunEnv, m: &mock::Mock) -> Result<Page, String> {
    let b = Browser::new();
    let resp = mock::response_b64(env, m)?;
    let f = Form {
        action: url::Url::parse(&env.acs("mock")).map_err(|e| e.to_string())?,
        fields: vec![("SAMLResponse".into(), resp)],
    };
    b.post(&f).await
}

async fn run(env: RunEnv) {
    let mut c = Ctx { results: Vec::new() };
    let e = &env;
    const F: &str = "flows";
    const V: &str = "validation";

    // ---- SP-initiated -------------------------------------------------------------------
    c.check("sp_init_redirect", F, "SP-initiated, signed AuthnRequest, HTTP-Redirect; attributes mapped", async {
        let b = Browser::new();
        let (w, d) = login_ok(e, &b, "main", "redirect", "/app/deep/link?x=1").await?;
        expect_alice(&w)?;
        Ok(format!("{}; idp sent {d}", user_summary(&w)))
    })
    .await;
    c.check("sp_init_post", F, "SP-initiated, signed AuthnRequest, HTTP-POST", async {
        let b = Browser::new();
        let (w, d) = login_ok(e, &b, "main", "post", "/app/post").await?;
        expect_alice(&w)?;
        Ok(format!("{}; idp sent {d}", user_summary(&w)))
    })
    .await;
    c.check("relay_state_round_trip", F, "RelayState comes back unchanged; a changed RelayState is refused", async {
        let b = Browser::new();
        let mut f = sp_initiated(e, &b, "main", "alice", "redirect", "/app/rt").await?;
        let sent = f.get("RelayState").unwrap_or("").to_string();
        if sent.len() < 20 {
            return Err(format!("RelayState not echoed by IdP: {sent:?}"));
        }
        f.set("RelayState", "changed-by-test");
        let p = b.post(&f).await?;
        expect_reject(&p, "saml_relay_state_mismatch").map(|d| format!("IdP echoed a {}-char RelayState; {d}", sent.len()))
    })
    .await;
    c.check("in_response_to_browser_bound", F, "InResponseTo must match a request this browser started", async {
        let a = Browser::new();
        let _ = a.get(&format!("{}/saml2/authenticate/{}", e.sp_base, e.reg("main"))).await?;
        let bb = Browser::new();
        let f = sp_initiated(e, &bb, "main", "bob", "redirect", "/app/b").await?;
        let p = a.post(&f).await?;
        let first = expect_reject(&p, "saml_in_response_to_invalid").or_else(|_| expect_reject(&p, "saml_no_matching_request"))?;
        let p2 = bb.post(&f).await?;
        expect_redirect(&p2, "/app/b")?;
        Ok(format!("other browser: {first}; own browser: accepted"))
    })
    .await;
    c.check("sp_init_replay", F, "posting the same SP-initiated response twice is refused", async {
        let b = Browser::new();
        let f = sp_initiated(e, &b, "main", "alice", "redirect", "/app/r").await?;
        expect_redirect(&b.post(&f).await?, "/app/r")?;
        let p = b.post(&f).await?;
        if p.status == 401 { Ok(format!("second post rejected with {}", error_code(&p))) } else { Err(format!("second post: {}", p.status)) }
    })
    .await;

    // ---- IdP-initiated ------------------------------------------------------------------
    c.check("idp_init_allowed", F, "IdP-initiated SSO accepted when the provider allows it; RelayState path honoured", async {
        let b = Browser::new();
        let f = idp_initiated(e, &b, "kn-main", "alice", None).await?;
        let d = describe(&decode(&f));
        let p = b.post(&f).await?;
        expect_redirect(&p, "/")?;
        let w = whoami(e, &b).await.ok_or("no session")?;
        expect_alice(&w)?;
        let replay = b.post(&f).await?;
        let r = expect_reject(&replay, "saml_replay")?;
        let f2 = idp_initiated(e, &b, "kn-main", "alice", Some("/app/from-idp")).await?;
        expect_redirect(&b.post(&f2).await?, "/app/from-idp")?;
        let f3 = idp_initiated(e, &b, "kn-main", "alice", Some("https://evil.example.test/x")).await?;
        expect_redirect(&b.post(&f3).await?, "/")?;
        Ok(format!("{}; idp sent {d}; replay {r}; RelayState=/app/from-idp honoured; absolute RelayState ignored", user_summary(&w)))
    })
    .await;
    c.check("idp_init_disallowed", F, "IdP-initiated SSO refused when the provider does not allow it", async {
        let b = Browser::new();
        let f = idp_initiated(e, &b, "kn-noidp", "alice", None).await?;
        expect_reject(&b.post(&f).await?, "saml_unsolicited_not_allowed")
    })
    .await;

    // ---- SLO ----------------------------------------------------------------------------
    c.check("slo_sp_initiated", F, "SP-initiated SLO (signed LogoutRequest, Redirect) ends SP and IdP sessions", async {
        let b = Browser::new();
        login_ok(e, &b, "main", "redirect", "/app/s").await?;
        let done = format!("{}/done", e.sp_base);
        let p = b
            .get_follow(&format!(
                "{}/logout/saml2/initiate?post_logout_redirect_uri={}",
                e.sp_base,
                url::form_urlencoded::byte_serialize(done.as_bytes()).collect::<String>()
            ))
            .await?;
        if p.url.as_str() != done {
            return Err(format!("ended at {} ({}): {}", p.url, p.status, snippet(&p.body)));
        }
        if whoami(e, &b).await.is_some() {
            return Err("SP session still alive".into());
        }
        let again = b.get_follow(&format!("{}/protocol/saml/clients/kn-main", e.kc_realm())).await?;
        if form(&again, Some("kc-form-login")).is_none() {
            return Err("Keycloak session still alive (no login form)".into());
        }
        let hops = b.hops.lock().expect("lock").iter().filter(|h| h.contains("/logout") || h.contains("protocol/saml")).cloned().collect::<Vec<_>>();
        Ok(format!("hops {hops:?}"))
    })
    .await;
    c.check("slo_idp_initiated", F, "IdP-initiated SLO (Keycloak front-channel LogoutRequest) ends the SP session", async {
        let b = Browser::new();
        login_ok(e, &b, "main", "redirect", "/app/i").await?;
        b.hops.lock().expect("lock").clear();
        let p = b.get_follow(&format!("{}/protocol/openid-connect/logout", e.kc_realm())).await?;
        let p = match form(&p, None) {
            Some(f) if p.url.as_str().contains("logout") => b.follow(b.post(&f).await?, |_| false).await?,
            _ => p,
        };
        let hops = b.hops.lock().expect("lock").clone();
        let sp_slo = hops.iter().any(|h| h.contains("/logout/saml2/slo/"));
        if !sp_slo {
            return Err(format!("Keycloak never called the SP SLO endpoint; hops {hops:?}; last {} {}", p.status, snippet(&p.body)));
        }
        if whoami(e, &b).await.is_some() {
            return Err("SP session still alive".into());
        }
        if p.status >= 400 {
            return Err(format!("Keycloak ended with {}: {}", p.status, snippet(&p.body)));
        }
        Ok(format!("hops {hops:?}; final {} {}", p.status, p.url))
    })
    .await;

    // ---- Signature placement, encryption, NameID formats, metadata import -------------------
    for (id, key, name) in [
        ("signed_assertion_only", "aonly", "assertion signed, response unsigned"),
        ("signed_response_only", "ronly", "response signed, assertion unsigned"),
        ("encrypted_supported_algs", "enc", "encrypted assertion (aes128-gcm + rsa-oaep-mgf1p), response + assertion signed"),
        ("encrypted_keycloak_defaults", "encdef", "encrypted assertion with Keycloak's default algorithms"),
        ("encrypted_assertion_signed_only", "encaonly", "encrypted assertion, only the (inner) assertion signed"),
        ("metadata_import_xml", "xml", "IdP imported from a metadata XML file"),
    ] {
        c.check(id, F, name, async move {
            let b = Browser::new();
            let (w, d) = login_ok(e, &b, key, "redirect", "/app/k").await?;
            expect_alice(&w)?;
            Ok(format!("encrypted_assertion={}; idp sent {d}", w["encrypted_assertion"]))
        })
        .await;
    }
    for (id, key, fmt, name) in [
        ("nameid_email", "main", setup::NAMEID_EMAIL, "NameID emailAddress"),
        ("nameid_persistent", "persistent", setup::NAMEID_PERSISTENT, "NameID persistent"),
        ("nameid_unspecified", "unspec", setup::NAMEID_UNSPECIFIED, "NameID unspecified"),
    ] {
        c.check(id, F, name, async move {
            let b = Browser::new();
            let (w, _) = login_ok(e, &b, key, "redirect", "/app/n").await?;
            if w["name_id_format"] != fmt {
                return Err(format!("format {}", w["name_id_format"]));
            }
            Ok(format!("name_id={} email={}", w["name_id"], w["user"]["email"]))
        })
        .await;
    }
    c.check("metadata_import_url", F, "IdP imported from its metadata URL (all signing certs)", async {
        let p = Browser::new().get(&format!("{}/__spike/providers", e.sp_base)).await?;
        let v: Value = serde_json::from_str(&p.body).map_err(|e| e.to_string())?;
        let main = v.as_array().into_iter().flatten().find(|x| x["reg"] == e.reg("main")).ok_or("main missing")?;
        let n = main["signing_certs"].as_u64().unwrap_or(0);
        if n < 2 || !main["source"].as_str().unwrap_or("").starts_with("metadata-url") {
            return Err(format!("{main}"));
        }
        Ok(format!("source={} signing_certs={n} sso_redirect={} slo_redirect={}", main["source"], main["sso_redirect"], main["slo_redirect"]))
    })
    .await;
    c.check("sp_metadata_export", F, "SP metadata export; Keycloak's importer reads it back", async {
        let b = Browser::new();
        let reg = e.reg("main");
        let p = b.get(&format!("{}/saml2/metadata/{reg}", e.sp_base)).await?;
        let p2 = b.get(&format!("{}/saml2/service-provider-metadata/{reg}", e.sp_base)).await?;
        if p.status != 200 || p.body != p2.body {
            return Err("metadata not served on both paths".into());
        }
        let xml = p.body.clone();
        for needle in [
            format!("entityID=\"{}\"", e.entity("main")),
            "AuthnRequestsSigned=\"true\"".into(),
            "use=\"signing\"".into(),
            "use=\"encryption\"".into(),
            format!("Location=\"{}\"", e.acs("main")),
        ] {
            if !xml.contains(&needle) {
                return Err(format!("metadata lacks {needle}: {}", snippet(&xml)));
            }
        }
        let tok = admin_token(e).await?;
        let rep: Value = reqwest::Client::new()
            .post(format!("{}/admin/realms/{}/client-description-converter", e.kc_base, setup::REALM))
            .bearer_auth(tok)
            .header("content-type", "application/xml")
            .body(xml)
            .send()
            .await
            .map_err(|e| e.to_string())?
            .json()
            .await
            .map_err(|e| e.to_string())?;
        let a = &rep["attributes"];
        let sign_ok = a["saml.signing.certificate"].as_str() == Some(&pem_body(e.tmp.join("keys/sp-sign.crt.pem")));
        let enc_ok = a["saml.encryption.certificate"].as_str() == Some(&pem_body(e.tmp.join("keys/sp-enc.crt.pem")));
        let acs_ok = a["saml_assertion_consumer_url_post"].as_str() == Some(&e.acs("main"));
        if rep["clientId"] != e.entity("main") || !sign_ok || !acs_ok {
            return Err(format!("Keycloak import: clientId={} sign_cert={sign_ok} enc_cert={enc_ok} acs={acs_ok}", rep["clientId"]));
        }
        Ok(format!(
            "Keycloak import: clientId ok, ACS ok, signing cert ok, encryption cert {}, client signature required={}, SLO redirect={}",
            if enc_ok { "ok" } else { "missing" },
            a["saml.client.signature"],
            a["saml_single_logout_service_url_redirect"]
        ))
    })
    .await;

    // ---- Rollover ---------------------------------------------------------------------
    c.check("idp_cert_rollover", F, "IdP signing-key rollover: two trusted certs keep working; a pin to the old cert alone fails", async {
        set_key_priority(e, "kn-key-b", 300).await?;
        let out: Result<String, String> = async {
            let b_cert = pem_body(e.tmp.join("keys/kc-b.crt.pem"));
            let b1 = Browser::new();
            let f = sp_initiated(e, &b1, "main", "alice", "redirect", "/app/ro").await?;
            let signed_with_b = decode(&f).contains(&b_cert[..60]);
            expect_redirect(&b1.post(&f).await?, "/app/ro").map_err(|x| format!("metadata provider after rollover: {x}"))?;
            let b2 = Browser::new();
            login_ok(e, &b2, "noidp", "redirect", "/app/ro").await.map_err(|x| format!("inline A+B after rollover: {x}"))?;
            let b3 = Browser::new();
            let f = sp_initiated(e, &b3, "pinned", "alice", "redirect", "/app/ro").await?;
            let rej = expect_reject(&b3.post(&f).await?, "saml_signature_invalid").map_err(|x| format!("pin to A only: {x}"))?;
            Ok(format!("signed with key B={signed_with_b}; metadata(A+B) ok; inline(A+B) ok; inline(A only) {rej}"))
        }
        .await;
        set_key_priority(e, "kn-key-b", 100).await?;
        let out = out?;
        let b4 = Browser::new();
        login_ok(e, &b4, "pinned", "redirect", "/app/ro").await.map_err(|x| format!("pin to A after restore: {x}"))?;
        Ok(format!("{out}; after restore inline(A only) ok again"))
    })
    .await;

    // ---- Validation checks against a mock IdP -------------------------------------------
    let base = || mock::Mock::baseline(e);
    c.check("mock_baseline", V, "mock IdP baseline response accepted", async {
        expect_redirect(&mock_post(e, &base()).await?, "/").map(|_| "accepted".to_string())
    })
    .await;
    c.check("clock_skew_within", V, "NotBefore 60 s ahead, skew 120 s: accepted", async {
        let m = mock::Mock { not_before_offset: 60, ..base() };
        expect_redirect(&mock_post(e, &m).await?, "/").map(|_| "accepted".to_string())
    })
    .await;
    c.check("clock_skew_beyond", V, "NotBefore 300 s ahead, skew 120 s: refused", async {
        let m = mock::Mock { not_before_offset: 300, ..base() };
        expect_reject(&mock_post(e, &m).await?, "saml_not_yet_valid")
    })
    .await;
    c.check("not_on_or_after_within_skew", V, "NotOnOrAfter 60 s past, skew 120 s: accepted", async {
        let m = mock::Mock { not_on_or_after_offset: -60, ..base() };
        expect_redirect(&mock_post(e, &m).await?, "/").map(|_| "accepted".to_string())
    })
    .await;
    c.check("not_on_or_after_expired", V, "NotOnOrAfter 300 s past: refused", async {
        let m = mock::Mock { not_on_or_after_offset: -300, ..base() };
        expect_reject(&mock_post(e, &m).await?, "saml_expired")
    })
    .await;
    c.check("issue_instant_too_old", V, "IssueInstant 200 s old (max 90 s): refused", async {
        let m = mock::Mock { issue_offset: -200, ..base() };
        expect_reject(&mock_post(e, &m).await?, "saml_issue_instant_too_old")
    })
    .await;
    c.check("issue_instant_future", V, "IssueInstant 1 h in the future: refused", async {
        let m = mock::Mock { issue_offset: 3600, ..base() };
        let p = mock_post(e, &m).await?;
        if p.status == 401 { Ok(format!("rejected with {}", error_code(&p))) } else { Err(format!("accepted ({})", p.status)) }
    })
    .await;
    c.check("audience_mismatch", V, "Audience for another SP: refused", async {
        let m = mock::Mock { audience: "urn:example:another-sp".into(), ..base() };
        expect_reject(&mock_post(e, &m).await?, "saml_audience_mismatch")
    })
    .await;
    c.check("recipient_mismatch", V, "SubjectConfirmationData Recipient for another ACS: refused", async {
        let m = mock::Mock { recipient: format!("{}/login/saml2/sso/other", e.sp_base), ..base() };
        expect_reject(&mock_post(e, &m).await?, "saml_recipient_mismatch")
    })
    .await;
    c.check("destination_mismatch", V, "Response Destination for another ACS: refused", async {
        let m = mock::Mock { destination: format!("{}/login/saml2/sso/other", e.sp_base), ..base() };
        expect_reject(&mock_post(e, &m).await?, "saml_destination_mismatch")
    })
    .await;
    c.check("issuer_mismatch", V, "Issuer is not the configured IdP: refused", async {
        let m = mock::Mock { issuer: "urn:example:another-idp".into(), ..base() };
        expect_reject(&mock_post(e, &m).await?, "saml_issuer_mismatch")
    })
    .await;
    c.check("unsigned_response", V, "response with no signature at all: refused", async {
        let m = mock::Mock { sign: false, ..base() };
        expect_reject(&mock_post(e, &m).await?, "saml_signature_invalid")
    })
    .await;

    let pass = c.results.iter().filter(|r| r.outcome == "PASS").count();
    println!("\n{pass}/{} checks passed", c.results.len());
    let out = serde_json::json!({"generated_at": chrono::Utc::now().to_rfc3339(), "results": c.results});
    std::fs::write(env.out.join("results.json"), serde_json::to_vec_pretty(&out).expect("json")).expect("write results");
}

#[tokio::main]
async fn main() {
    let args: Vec<String> = std::env::args().collect();
    let envf = |k: &str| std::env::var(k).unwrap_or_else(|_| panic!("{k} not set"));
    let env = RunEnv {
        sp_base: format!("http://127.0.0.1:{}", envf("SP_PORT")),
        kc_base: format!("http://127.0.0.1:{}", envf("KC_PORT")),
        kc_admin_user: "admin".into(),
        kc_admin_password: envf("KC_ADMIN_PASSWORD"),
        user_password: envf("KN_USER_PASSWORD"),
        tmp: PathBuf::from(envf("SPIKE_TMP")),
        out: PathBuf::from(envf("SPIKE_OUT")),
    };
    match args.get(1).map(String::as_str) {
        Some("gen") => setup::generate(&env, &format!("127.0.0.1:{}", envf("SP_PORT"))),
        Some("run") => run(env).await,
        // Debug aid: print one signed mock response (base64-decoded) to stdout.
        Some("mock-dump") => {
            let b64 = mock::response_b64(&env, &mock::Mock::baseline(&env)).expect("mock");
            println!("{}", String::from_utf8(STANDARD.decode(b64).expect("b64")).expect("utf8"));
        }
        _ => eprintln!("usage: spike-f-harness gen|run"),
    }
}
