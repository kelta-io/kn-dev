//! Kn-dev spec p5/05 over a migrated database and the served routes: the MFA step of the browser
//! sign-in (`I/mfa/*`), its locks and notices, the sealed storage, and `I/mfa-factors`.

#![allow(clippy::unwrap_used)]

use serde_json::{Value, json};
use sqlx::postgres::{PgConnectOptions, PgPoolOptions};
use uuid::Uuid;

use super::flow::{CHALLENGE, CONTINUE, ENROL, RECOVERY};
use super::seal::{SeedKeys, factor_aad};
use super::totp;
use crate::audit::it::named;
use crate::it::password::hidden;
use crate::it::{Answer, CLIENT, Check, Jar, PASSWORD, SLUG, Stack, stack_with};
use crate::testing::{SignInStub, seeded_sign_in};
use kn_config::Secret;

const WRONG_CODE: &str = "000000";

fn path(route: &str) -> String {
    format!("/{SLUG}{route}")
}

/// Platform values of the tests: three failures lock, 60 s doubling to a day, a notice per hour.
/// Every attempt holds its admission permit until its failure floor, so the in-flight limits are
/// raised for posts in quick succession.
fn limits() -> Vec<(&'static str, Value)> {
    let mut values = crate::audit::it::fast();
    values.extend([
        (crate::settings::ADMISSION_ADDRESS, json!(64)),
        (crate::settings::ADMISSION_TENANT, json!(64)),
        ("identity.mfa.max-failures", json!(3)),
        ("identity.mfa.lock-seconds", json!(60)),
        ("identity.mfa.lock-max-seconds", json!(86_400)),
        ("identity.mfa.lock-notice-interval-seconds", json!(3600)),
    ]);
    values
}

/// A stack whose password method has the rule `required`.
async fn mfa_stack_with(pool: PgPoolOptions, connect: PgConnectOptions, required: &str, direct: bool) -> Stack {
    let mut values = limits();
    if direct {
        values.push(("identity.direct-login.enabled", json!(true)));
    }
    let s = stack_with(pool, connect, values, direct).await;
    set_rule(&s, required);
    s
}

async fn mfa_stack(pool: PgPoolOptions, connect: PgConnectOptions) -> Stack {
    mfa_stack_with(pool, connect, "always", false).await
}

fn set_rule(s: &Stack, required: &str) {
    let mut data = seeded_sign_in();
    data["methods"][0]["mfa"] = json!({ "required": required });
    s.h.core.set_sign_in(SignInStub::Data(data));
}

/// RFC 4648 base32 without padding, decoded (the enrolment page's secret).
pub(crate) fn base32_decode(text: &str) -> Vec<u8> {
    const ALPHABET: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";
    let mut bits = 0_u32;
    let mut count = 0;
    let mut out = Vec::new();
    for c in text.bytes() {
        let value = u32::try_from(ALPHABET.iter().position(|&a| a == c).unwrap()).unwrap();
        bits = (bits << 5) | value;
        count += 5;
        if count >= 8 {
            count -= 8;
            out.push(u8::try_from((bits >> count) & 0xff).unwrap());
        }
    }
    out
}

pub(crate) fn between<'a>(html: &'a str, start: &str, end: &str) -> &'a str {
    let from = html.find(start).unwrap_or_else(|| panic!("no {start} in {html}")) + start.len();
    let to = html[from..].find(end).unwrap();
    &html[from..from + to]
}

pub(crate) fn now_step() -> i64 {
    totp::step_of(jiff::Timestamp::now().as_second())
}

/// The code of the step after now: unspent after an enrolment or a challenge at now's step, and
/// inside the default skew.
pub(crate) fn next_code(seed: &[u8]) -> String {
    totp::code_of_step(seed, now_step() + 1)
}

pub(crate) fn is_enrol_page(answer: &Answer) -> bool {
    answer.status == 200 && answer.body.contains(r#"id="mfa-secret""#)
}

pub(crate) fn is_challenge_page(answer: &Answer) -> bool {
    // The action is HTML-escaped: `/` is `&#x2f;`.
    answer.status == 200 && answer.body.contains(&path(CHALLENGE).replace('/', "&#x2f;"))
}

/// A restart: the sign-in form again, no code.
pub(crate) fn restarted(answer: &Answer) {
    assert_ne!(answer.status, 303, "{}", answer.body);
    assert!(answer.body.contains(r#"name="username""#), "{}", answer.body);
    assert!(!answer.body.contains("mfa_request"), "{}", answer.body);
}

/// A completed sign-in: the redirect with a code.
fn completed(answer: &Answer) -> String {
    assert_eq!(answer.status, 303, "{}", answer.body);
    answer.location_query()["code"].clone()
}

/// An enrolment through the pages.
struct Enrolled {
    principal: crate::core_client::Principal,
    user: Uuid,
    seed: Vec<u8>,
    codes: Vec<String>,
}

impl Stack {
    /// Signs `email` in up to its MFA page: the page and its ticket.
    async fn to_step(&self, jar: &mut Jar, email: &str) -> (Answer, String) {
        let page = self.sign_in(jar, email, PASSWORD).await;
        assert_eq!(page.status, 200, "{}", page.body);
        let ticket = hidden(&page.body, "mfa_request");
        (page, ticket)
    }

    pub(crate) async fn mfa_post(
        &self,
        jar: &mut Jar,
        route: &str,
        ticket: &str,
        field: Option<(&str, &str)>,
    ) -> Answer {
        let mut pairs = vec![("mfa_request", ticket)];
        pairs.extend(field);
        let answer = self.form(&path(route), jar, &pairs).await;
        jar.take(&answer);
        answer
    }

    /// Enrols `email` through the pages, up to the codes page (not continued): the seed, the codes
    /// and the ticket.
    async fn enrol_to_codes(&self, jar: &mut Jar, email: &str) -> (Enrolled, String) {
        let user = self.user_with_password(email, PASSWORD).await;
        let (page, ticket) = self.to_step(jar, email).await;
        assert!(is_enrol_page(&page), "{}", page.body);
        let seed = base32_decode(between(&page.body, r#"id="mfa-secret">"#, "<"));
        let code = totp::code_of_step(&seed, now_step());
        let codes_page = self.mfa_post(jar, ENROL, &ticket, Some(("code", &code))).await;
        assert_eq!(codes_page.status, 200, "{}", codes_page.body);
        let list = between(&codes_page.body, r#"<ol id="recovery-codes">"#, "</ol>");
        let codes: Vec<String> = list
            .split("<code>")
            .skip(1)
            .map(|part| part.split("</code>").next().unwrap().to_owned())
            .collect();
        assert!(!codes.is_empty(), "{}", codes_page.body);
        (
            Enrolled {
                user: user.user_id,
                principal: user,
                seed,
                codes,
            },
            ticket,
        )
    }

    /// An enrolled user (the enrolment's sign-in completed), with the rule then `rule`.
    async fn enrolled(&self, email: &str) -> Enrolled {
        let mut jar = Jar::default();
        let (enrolled, ticket) = self.enrol_to_codes(&mut jar, email).await;
        completed(&self.mfa_post(&mut jar, CONTINUE, &ticket, None).await);
        enrolled
    }

    /// A factor for `user` written as an enrolment writes one (no recovery code): its seed.
    pub(crate) async fn seed_factor(&self, user: Uuid) -> Vec<u8> {
        let seed = crate::util::random_bytes::<{ totp::SEED_BYTES }>().to_vec();
        let id = Uuid::now_v7();
        let sealed = self
            .h
            .state
            .seed_keys
            .seal(&seed, &factor_aad(self.tenant, user, id))
            .unwrap();
        let mut admin = self.admin_sql().await;
        sqlx::query(
            "INSERT INTO identity.mfa_factor (id, tenant_id, user_id, kind, seed_sealed, key_id, last_step, created_at) \
             VALUES ($1, $2, $3, 'totp', $4, $5, 0, now())",
        )
        .bind(id)
        .bind(self.tenant)
        .bind(user)
        .bind(sealed.bytes.expose())
        .bind(&sealed.key_id)
        .execute(&mut admin)
        .await
        .unwrap();
        seed
    }

    async fn admin_sql(&self) -> sqlx::PgConnection {
        self.tdb.admin().await
    }

    async fn factor_row(&self, user: Uuid) -> Option<(Uuid, i32, i32, Option<f64>, String)> {
        let mut admin = self.admin_sql().await;
        sqlx::query_as(
            "SELECT id, failed_attempts, lock_count, extract(epoch FROM locked_until - now())::float8, key_id \
             FROM identity.mfa_factor WHERE tenant_id = $1 AND user_id = $2",
        )
        .bind(self.tenant)
        .bind(user)
        .fetch_optional(&mut admin)
        .await
        .unwrap()
    }

    /// Sets the factor's counts; `until` the lock's end in seconds from now.
    async fn set_factor(&self, user: Uuid, failed: i32, count: i32, until: Option<i32>) {
        let mut admin = self.admin_sql().await;
        sqlx::query(
            "UPDATE identity.mfa_factor SET failed_attempts = $3, lock_count = $4, \
             locked_until = CASE WHEN $5::integer IS NULL THEN NULL ELSE now() + make_interval(secs => $5) END \
             WHERE tenant_id = $1 AND user_id = $2",
        )
        .bind(self.tenant)
        .bind(user)
        .bind(failed)
        .bind(count)
        .bind(until)
        .execute(&mut admin)
        .await
        .unwrap();
    }

    /// Ends the factor's lock, keeping its counts.
    async fn expire_lock(&self, user: Uuid) {
        let mut admin = self.admin_sql().await;
        sqlx::query(
            "UPDATE identity.mfa_factor SET locked_until = now() - interval '1 second' \
             WHERE tenant_id = $1 AND user_id = $2",
        )
        .bind(self.tenant)
        .bind(user)
        .execute(&mut admin)
        .await
        .unwrap();
    }

    async fn purposes(&self, user: Uuid) -> Vec<String> {
        let mut admin = self.admin_sql().await;
        sqlx::query_scalar(
            "SELECT purpose FROM identity.delivery_intent WHERE tenant_id = $1 AND user_id = $2 ORDER BY purpose",
        )
        .bind(self.tenant)
        .bind(user)
        .fetch_all(&mut admin)
        .await
        .unwrap()
    }

    async fn force_change(&self, user: Uuid) -> bool {
        self.credential(user).await.unwrap().force_change
    }

    /// `I/mfa-factors` with an assertion of these claims (beside the standard ones).
    async fn factors_api(&self, method: &str, route: &str, sub: Uuid, extra: Value) -> Answer {
        let now = jiff::Timestamp::now().as_second();
        let mut claims = json!({
            "iss": kn_service::assertion::ISSUER,
            "aud": crate::AUDIENCE,
            "iat": now,
            "exp": now + 30,
            "tid": self.tenant.to_string(),
            "sub": sub.to_string(),
            "nid": self.tenant.to_string(),
            "aid": crate::testing::root_assignment(self.tenant, sub).to_string(),
            "amr": "oidc",
            "htm": method,
            "htu": route,
        });
        for (key, value) in extra.as_object().unwrap() {
            claims[key] = value.clone();
        }
        let url = format!("http://{}{route}", self.served.addr);
        let response = self
            .http
            .request(method.parse().unwrap(), &url)
            .header("kn-assertion", self.h.signer.sign_claims(&claims))
            .header("accept", "application/vnd.api+json")
            .send()
            .await
            .unwrap();
        let status = response.status().as_u16();
        let headers = response.headers().clone();
        let body = response.text().await.unwrap();
        Answer { status, headers, body }
    }

    /// `DELETE I/mfa-factors/{factor}` by `caller`'s code-flow access token `jti`.
    async fn reset_factor(&self, caller: Uuid, jti: Uuid, factor: Uuid) -> Answer {
        let exp = jiff::Timestamp::now().as_second() + 600;
        self.factors_api(
            "DELETE",
            &format!("/{SLUG}/mfa-factors/{factor}"),
            caller,
            json!({ "cexp": exp, "cjti": jti.to_string() }),
        )
        .await
    }

    /// A `MANAGE_USERS` caller with a live grant: the caller and the access token's `jti`.
    async fn resetter(&self) -> (Uuid, Uuid) {
        let caller = self.admin_caller().await;
        let seeded = self.seed_grant(&caller, CLIENT, None).await;
        (caller.user_id, seeded.jti)
    }
}

/// R2, C2, C4: `always` makes every user without a factor enrol, whatever their profile.
#[sqlx::test(migrations = false)]
async fn always_makes_every_user_without_a_factor_enrol(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = mfa_stack(pool, connect).await;
    for email in ["ada@example.test", "bob@example.test"] {
        s.user_with_password(email, PASSWORD).await;
        let (page, _) = s.to_step(&mut Jar::default(), email).await;
        assert!(is_enrol_page(&page), "{}", page.body);
        assert!(matches!(s.check(email, PASSWORD).await, Check::Step));
    }
    // `never` asks nobody without a factor.
    set_rule(&s, "never");
    assert!(s.signs_in("ada@example.test", PASSWORD).await);
}

/// C8: wrong enrolment codes count on the ticket; at the limit the ticket is taken and no factor
/// is written.
#[sqlx::test(migrations = false)]
async fn enrol_failures_take_the_ticket(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = mfa_stack(pool, connect).await;
    let ada = s.user_with_password("ada@example.test", PASSWORD).await;
    let mut jar = Jar::default();
    let (page, ticket) = s.to_step(&mut jar, "ada@example.test").await;
    let secret = between(&page.body, r#"id="mfa-secret">"#, "<").to_owned();
    for _ in 0..2 {
        let again = s.mfa_post(&mut jar, ENROL, &ticket, Some(("code", WRONG_CODE))).await;
        assert!(is_enrol_page(&again), "{}", again.body);
        assert!(again.body.contains(&secret), "the seed is kept");
    }
    let last = s.mfa_post(&mut jar, ENROL, &ticket, Some(("code", WRONG_CODE))).await;
    assert!(!is_enrol_page(&last), "{}", last.body);
    assert!(!last.body.contains("mfa_request"));
    let seed = base32_decode(&secret);
    let after = s
        .mfa_post(
            &mut jar,
            ENROL,
            &ticket,
            Some(("code", &totp::code_of_step(&seed, now_step()))),
        )
        .await;
    assert!(!is_enrol_page(&after) && after.status != 303, "{}", after.body);
    assert!(s.factor_row(ada.user_id).await.is_none());
    let failed = named(&s, "sign-in.failed").await;
    assert_eq!(
        failed
            .iter()
            .filter(|e| e["payload"]["details"]["reason"] == "mfa-enrol-wrong")
            .count(),
        3
    );
}

/// C7, review finding 18: with no recovery code left, a recovery code is neither checked nor
/// counted.
#[sqlx::test(migrations = false)]
async fn a_recovery_code_with_none_left_is_not_counted(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = mfa_stack(pool, connect).await;
    let ada = s.enrolled("ada@example.test").await;
    let mut admin = s.admin_sql().await;
    sqlx::query("UPDATE identity.mfa_recovery_code SET used_at = now() WHERE tenant_id = $1")
        .bind(s.tenant)
        .execute(&mut admin)
        .await
        .unwrap();
    let mut jar = Jar::default();
    let (_, ticket) = s.to_step(&mut jar, "ada@example.test").await;
    let answer = s
        .mfa_post(&mut jar, RECOVERY, &ticket, Some(("recovery_code", &ada.codes[0])))
        .await;
    assert!(is_challenge_page(&answer), "{}", answer.body);
    let (_, failed, ..) = s.factor_row(ada.user).await.unwrap();
    assert_eq!(failed, 0);
    let reasons: Vec<Value> = named(&s, "sign-in.failed")
        .await
        .iter()
        .map(|e| e["payload"]["details"]["reason"].clone())
        .collect();
    assert_eq!(reasons, vec![json!("mfa-recovery-none")]);
}

/// R7: a recovery code signs in once; the second use is wrong.
#[sqlx::test(migrations = false)]
async fn a_recovery_code_signs_in_once(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = mfa_stack(pool, connect).await;
    let ada = s.enrolled("ada@example.test").await;
    for expect_ok in [true, false] {
        let mut jar = Jar::default();
        let (_, ticket) = s.to_step(&mut jar, "ada@example.test").await;
        // The shown form, in lower case and without its dash, is the same code.
        let typed = ada.codes[0].to_lowercase().replace('-', "");
        let answer = s
            .mfa_post(&mut jar, RECOVERY, &ticket, Some(("recovery_code", &typed)))
            .await;
        assert_eq!(answer.status == 303, expect_ok, "{}", answer.body);
    }
    let succeeded = named(&s, "sign-in.succeeded").await;
    let last = &succeeded.last().unwrap()["payload"]["details"];
    assert_eq!(last["secondFactor"], "recovery-code");
    assert_eq!(last["recoveryCodesLeft"], json!(ada.codes.len() - 1));
}

/// R8, C7: a lock that ran out is cleared by the next failure, which counts from one.
#[sqlx::test(migrations = false)]
async fn a_lock_that_ran_out_counts_from_one(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = mfa_stack(pool, connect).await;
    let ada = s.enrolled("ada@example.test").await;
    s.set_factor(ada.user, 0, 1, Some(-1)).await;
    let mut jar = Jar::default();
    let (_, ticket) = s.to_step(&mut jar, "ada@example.test").await;
    let answer = s
        .mfa_post(&mut jar, CHALLENGE, &ticket, Some(("code", WRONG_CODE)))
        .await;
    assert!(is_challenge_page(&answer), "{}", answer.body);
    let (_, failed, count, until, _) = s.factor_row(ada.user).await.unwrap();
    assert_eq!((failed, count, until), (1, 1, None));
}

/// R8, C7: locks in a row double from `lock-seconds` up to `lock-max-seconds`; a locked factor
/// refuses even a right code, uncounted.
#[sqlx::test(migrations = false)]
async fn locks_in_a_row_double_up_to_the_cap(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = mfa_stack(pool, connect).await;
    let ada = s.enrolled("ada@example.test").await;
    // Locks 1 and 2 through the pages; lock 12 (60 s × 2¹¹ is past a day) after ten more counted
    // in the row.
    for (count, length) in [(1, 60.0), (2, 120.0), (12, 86_400.0)] {
        if count == 12 {
            s.set_factor(ada.user, 0, 11, Some(-1)).await;
        }
        let mut jar = Jar::default();
        let (_, ticket) = s.to_step(&mut jar, "ada@example.test").await;
        for _ in 0..3 {
            let answer = s
                .mfa_post(&mut jar, CHALLENGE, &ticket, Some(("code", WRONG_CODE)))
                .await;
            assert!(is_challenge_page(&answer), "{}", answer.body);
        }
        let (_, failed, lock_count, until, _) = s.factor_row(ada.user).await.unwrap();
        assert_eq!((failed, lock_count), (0, count));
        let until = until.unwrap();
        assert!((until - length).abs() < 10.0, "lock {count}: {until} s, not {length} s");
        // Locked: the right code is refused and not counted.
        let refused = s
            .mfa_post(&mut jar, CHALLENGE, &ticket, Some(("code", &next_code(&ada.seed))))
            .await;
        assert!(is_challenge_page(&refused), "{}", refused.body);
        assert_eq!(s.factor_row(ada.user).await.unwrap().1, 0);
        s.expire_lock(ada.user).await;
    }
    let locked = named(&s, "mfa.locked").await;
    assert_eq!(locked.len(), 3);
    assert_eq!(locked[2]["payload"]["details"]["lockCount"], 12);
}

/// R8, C7: a success clears the failures and the lock count.
#[sqlx::test(migrations = false)]
async fn a_success_resets_the_lock_count(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = mfa_stack(pool, connect).await;
    let ada = s.enrolled("ada@example.test").await;
    s.set_factor(ada.user, 2, 2, None).await;
    let mut jar = Jar::default();
    let (_, ticket) = s.to_step(&mut jar, "ada@example.test").await;
    completed(
        &s.mfa_post(&mut jar, CHALLENGE, &ticket, Some(("code", &next_code(&ada.seed))))
            .await,
    );
    let (_, failed, count, until, _) = s.factor_row(ada.user).await.unwrap();
    assert_eq!((failed, count, until), (0, 0, None));
}

/// C7, review finding 3: the lock flags the password, so the next sign-in also changes it.
#[sqlx::test(migrations = false)]
async fn the_lock_flags_the_password(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = mfa_stack(pool, connect).await;
    let ada = s.enrolled("ada@example.test").await;
    assert!(!s.force_change(ada.user).await);
    let mut jar = Jar::default();
    let (_, ticket) = s.to_step(&mut jar, "ada@example.test").await;
    for _ in 0..3 {
        s.mfa_post(&mut jar, CHALLENGE, &ticket, Some(("code", WRONG_CODE)))
            .await;
    }
    assert!(s.force_change(ada.user).await);
}

/// C7, C12: one `MFA_LOCKED` notice per interval; the second lock's entry says none was staged.
#[sqlx::test(migrations = false)]
async fn the_lock_notice_is_rate_limited(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = mfa_stack(pool, connect).await;
    let ada = s.enrolled("ada@example.test").await;
    for _ in 0..2 {
        let mut jar = Jar::default();
        let (_, ticket) = s.to_step(&mut jar, "ada@example.test").await;
        for _ in 0..3 {
            s.mfa_post(&mut jar, CHALLENGE, &ticket, Some(("code", WRONG_CODE)))
                .await;
        }
        s.expire_lock(ada.user).await;
    }
    let locked: Vec<String> = s
        .purposes(ada.user)
        .await
        .into_iter()
        .filter(|p| p == "MFA_LOCKED")
        .collect();
    assert_eq!(locked.len(), 1);
    let entries = named(&s, "mfa.locked").await;
    assert_eq!(entries[0]["payload"]["details"]["noticeStaged"], true);
    assert_eq!(entries[1]["payload"]["details"]["noticeStaged"], false);
}

/// R10, C18: the session is written by the completion, not the password step; the ID token's
/// `amr` names the factor.
#[sqlx::test(migrations = false)]
async fn completion_writes_a_new_session(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = mfa_stack(pool, connect).await;
    let ada = s.enrolled("ada@example.test").await;
    let mut jar = Jar::default();
    let (_, ticket) = s.to_step(&mut jar, "ada@example.test").await;
    assert!(jar.session().is_none(), "no session at the password step");
    let code = completed(
        &s.mfa_post(&mut jar, CHALLENGE, &ticket, Some(("code", &next_code(&ada.seed))))
            .await,
    );
    assert!(jar.session().is_some());
    let key = s.session_key_of(ada.user, &jar);
    assert!(s.has_session(&key).await);
    let tokens = s.redeem(&code).await;
    assert_eq!(tokens.status, 200, "{}", tokens.body);
    let id_token = tokens.json()["id_token"].as_str().unwrap().to_owned();
    let payload = id_token.split('.').nth(1).unwrap();
    let claims: Value = serde_json::from_slice(&crate::util::b64url_decode(payload).unwrap()).unwrap();
    assert_eq!(claims["amr"], json!(["pwd", "otp", "mfa"]));
}

/// R12, C5: the seed is sealed, bound to its tenant, user and factor: a row copied to another
/// user does not open, and the stored bytes hold no seed.
#[sqlx::test(migrations = false)]
async fn the_seed_is_sealed_and_bound(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = mfa_stack(pool, connect).await;
    let ada = s.enrolled("ada@example.test").await;
    let bob = s.user_with_password("bob@example.test", PASSWORD).await;
    let mut admin = s.admin_sql().await;
    let (id, sealed, key_id): (Uuid, Vec<u8>, String) =
        sqlx::query_as("SELECT id, seed_sealed, key_id FROM identity.mfa_factor WHERE tenant_id = $1 AND user_id = $2")
            .bind(s.tenant)
            .bind(ada.user)
            .fetch_one(&mut admin)
            .await
            .unwrap();
    assert!(!sealed.windows(ada.seed.len()).any(|w| w == ada.seed.as_slice()));
    let keys = &s.h.state.seed_keys;
    let opened = keys
        .open(&sealed, &key_id, &factor_aad(s.tenant, ada.user, id))
        .unwrap();
    assert_eq!(opened.seed.expose(), &ada.seed);
    assert!(
        keys.open(&sealed, &key_id, &factor_aad(s.tenant, bob.user_id, id))
            .is_err()
    );
    assert!(
        keys.open(&sealed, &key_id, &factor_aad(Uuid::now_v7(), ada.user, id))
            .is_err()
    );
    // Copied to bob, the row takes only a recovery code: the TOTP form is not offered.
    let copy = Uuid::now_v7();
    sqlx::query(
        "INSERT INTO identity.mfa_factor (id, tenant_id, user_id, kind, seed_sealed, key_id, last_step, created_at) \
         SELECT $3, tenant_id, $2, kind, seed_sealed, key_id, 0, now() FROM identity.mfa_factor \
         WHERE tenant_id = $1 AND user_id = $4",
    )
    .bind(s.tenant)
    .bind(bob.user_id)
    .bind(copy)
    .bind(ada.user)
    .execute(&mut admin)
    .await
    .unwrap();
    let mut jar = Jar::default();
    let (page, ticket) = s.to_step(&mut jar, "bob@example.test").await;
    assert!(!page.body.contains(r#"name="code""#), "{}", page.body);
    let answer = s
        .mfa_post(&mut jar, CHALLENGE, &ticket, Some(("code", &next_code(&ada.seed))))
        .await;
    assert_ne!(answer.status, 303, "{}", answer.body);
}

/// R12, C5: recovery codes are stored only as HMACs of their normalized form.
#[sqlx::test(migrations = false)]
async fn recovery_codes_are_only_hmacs(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = mfa_stack(pool, connect).await;
    let ada = s.enrolled("ada@example.test").await;
    let mut admin = s.admin_sql().await;
    let mut stored: Vec<Vec<u8>> =
        sqlx::query_scalar("SELECT code_hash FROM identity.mfa_recovery_code WHERE tenant_id = $1 ORDER BY code_hash")
            .bind(s.tenant)
            .fetch_all(&mut admin)
            .await
            .unwrap();
    let mut expected: Vec<Vec<u8>> = ada
        .codes
        .iter()
        .map(|code| {
            let normalized = super::recovery::normalize(code).unwrap();
            super::recovery::hash(&s.h.state.hash_key, &normalized)
                .expose()
                .to_vec()
        })
        .collect();
    stored.sort();
    expected.sort();
    assert_eq!(stored, expected);
    let dump: String = sqlx::query_scalar(
        "SELECT coalesce(string_agg(r::text, ','), '') FROM identity.mfa_recovery_code r WHERE tenant_id = $1",
    )
    .bind(s.tenant)
    .fetch_one(&mut admin)
    .await
    .unwrap();
    for code in &ada.codes {
        assert!(!dump.contains(code.as_str()));
        assert!(!dump.contains(&super::recovery::normalize(code).unwrap()));
    }
}

/// R12, C5: a seed sealed under the previous key opens, and the success rewraps it under the
/// current key.
#[sqlx::test(migrations = false)]
async fn a_previous_key_seed_opens_and_is_rewrapped(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = mfa_stack(pool, connect).await;
    let ada = s.enrolled("ada@example.test").await;
    let (id, ..) = s.factor_row(ada.user).await.unwrap();
    let previous = SeedKeys::new(&Secret::new(crate::testing::PREVIOUS_KEY), &[]).unwrap();
    let sealed = previous.seal(&ada.seed, &factor_aad(s.tenant, ada.user, id)).unwrap();
    let mut admin = s.admin_sql().await;
    sqlx::query("UPDATE identity.mfa_factor SET seed_sealed = $3, key_id = $4 WHERE tenant_id = $1 AND user_id = $2")
        .bind(s.tenant)
        .bind(ada.user)
        .bind(sealed.bytes.expose())
        .bind(&sealed.key_id)
        .execute(&mut admin)
        .await
        .unwrap();
    assert_ne!(sealed.key_id, s.h.state.seed_keys.current_id());
    let mut jar = Jar::default();
    let (_, ticket) = s.to_step(&mut jar, "ada@example.test").await;
    completed(
        &s.mfa_post(&mut jar, CHALLENGE, &ticket, Some(("code", &next_code(&ada.seed))))
            .await,
    );
    let (.., key_id) = s.factor_row(ada.user).await.unwrap();
    assert_eq!(key_id, s.h.state.seed_keys.current_id());
}

/// R13, C12: the enrolment stages `MFA_ENROLLED`; a reset stages `MFA_RESET`, ends the user's
/// sessions and writes `mfa.reset`.
#[sqlx::test(migrations = false)]
async fn enrolment_and_reset_stage_their_notices(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = mfa_stack(pool, connect).await;
    let ada = s.enrolled("ada@example.test").await;
    assert_eq!(s.purposes(ada.user).await, vec!["MFA_ENROLLED".to_owned()]);
    assert_eq!(named(&s, "mfa.enrolled").await.len(), 1);
    let (id, ..) = s.factor_row(ada.user).await.unwrap();
    let (caller, jti) = s.resetter().await;
    let answer = s.reset_factor(caller, jti, id).await;
    assert_eq!(answer.status, 204, "{}", answer.body);
    assert!(s.factor_row(ada.user).await.is_none());
    assert_eq!(
        s.purposes(ada.user).await,
        vec!["MFA_ENROLLED".to_owned(), "MFA_RESET".to_owned()]
    );
    assert_eq!(s.live_grants(ada.user).await, 0);
    let reset = named(&s, "mfa.reset").await;
    assert_eq!(reset.len(), 1);
    assert_eq!(reset[0]["payload"]["actor"]["userId"], json!(caller));
    assert_eq!(s.reset_factor(caller, jti, id).await.status, 404);
}

/// R14, C11: a delegated, app or service token cannot read a factor, not even its own.
#[sqlx::test(migrations = false)]
async fn delegated_app_and_service_tokens_cannot_read(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = mfa_stack(pool, connect).await;
    let ada = s.enrolled("ada@example.test").await;
    let listing = format!("/{SLUG}/mfa-factors?filter%5Buser%5D={}", ada.user);
    let own = s.factors_api("GET", &listing, ada.user, json!({})).await;
    assert_eq!(own.status, 200, "{}", own.body);
    assert_eq!(own.json()["data"].as_array().unwrap().len(), 1);
    let exp = jiff::Timestamp::now().as_second() + 600;
    for extra in [
        json!({ "amr": "delegated", "act": Uuid::now_v7().to_string() }),
        json!({ "amr": "app" }),
        json!({ "amr": "service" }),
    ] {
        let mut extra = extra;
        extra["cexp"] = json!(exp);
        let refused = s.factors_api("GET", &listing, ada.user, extra.clone()).await;
        assert!(
            matches!(refused.status, 401 | 403),
            "{extra}: {} {}",
            refused.status,
            refused.body
        );
    }
}

/// C11, spec p1/06 finding 1: a grant holder's factor is reset only by a platform admin.
#[sqlx::test(migrations = false)]
async fn a_grant_holders_factor_needs_a_platform_admin(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = mfa_stack(pool, connect).await;
    let ada = s.enrolled("ada@example.test").await;
    s.h.core
        .change_principal(s.tenant, ada.user, |p| p.platform_admin = true);
    let (id, ..) = s.factor_row(ada.user).await.unwrap();
    let (caller, jti) = s.resetter().await;
    let refused = s.reset_factor(caller, jti, id).await;
    assert_eq!(refused.status, 403, "{}", refused.body);
    assert!(s.factor_row(ada.user).await.is_some());
    s.h.core.change_principal(s.tenant, caller, |p| p.platform_admin = true);
    let answer = s.reset_factor(caller, jti, id).await;
    assert_eq!(answer.status, 204, "{}", answer.body);
}

/// C6, C11: a reset fails a ticket that was open: its next post restarts the sign-in.
#[sqlx::test(migrations = false)]
async fn a_reset_fails_an_open_ticket(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = mfa_stack(pool, connect).await;
    let ada = s.enrolled("ada@example.test").await;
    let mut jar = Jar::default();
    let (_, ticket) = s.to_step(&mut jar, "ada@example.test").await;
    let (id, ..) = s.factor_row(ada.user).await.unwrap();
    let (caller, jti) = s.resetter().await;
    assert_eq!(s.reset_factor(caller, jti, id).await.status, 204);
    restarted(
        &s.mfa_post(&mut jar, CHALLENGE, &ticket, Some(("code", &next_code(&ada.seed))))
            .await,
    );
}

/// C11: a caller whose sign-in is older than `reset-max-auth-age-seconds` must sign in again.
#[sqlx::test(migrations = false)]
async fn a_stale_session_needs_reauthentication(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = mfa_stack(pool, connect).await;
    let ada = s.enrolled("ada@example.test").await;
    let (id, ..) = s.factor_row(ada.user).await.unwrap();
    let (caller, jti) = s.resetter().await;
    let mut admin = s.admin_sql().await;
    sqlx::query(
        "UPDATE identity.\"grant\" SET auth_time = now() - interval '1 day' WHERE tenant_id = $1 AND user_id = $2",
    )
    .bind(s.tenant)
    .bind(caller)
    .execute(&mut admin)
    .await
    .unwrap();
    let answer = s.reset_factor(caller, jti, id).await;
    assert_eq!(answer.status, 403, "{}", answer.body);
    let error = &answer.json()["errors"][0];
    assert_eq!(error["code"], "REAUTHENTICATION_REQUIRED");
    assert!(error["meta"]["maxAuthAge"].as_i64().is_some());
    assert!(s.factor_row(ada.user).await.is_some());
}

/// C6: a password changed while the ticket was open restarts the sign-in.
#[sqlx::test(migrations = false)]
async fn a_password_change_meanwhile_restarts(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = mfa_stack(pool, connect).await;
    let ada = s.enrolled("ada@example.test").await;
    let mut jar = Jar::default();
    let (_, ticket) = s.to_step(&mut jar, "ada@example.test").await;
    // The password changes through the API, with a token of another sign-in.
    let bearer = s.seed_grant(&ada.principal, CLIENT, None).await.access;
    let changed = s.change(Some(&bearer), PASSWORD, "another synthetic password 31").await;
    assert_eq!(changed.status, 201, "{}", changed.body);
    restarted(
        &s.mfa_post(&mut jar, CHALLENGE, &ticket, Some(("code", &next_code(&ada.seed))))
            .await,
    );
}

/// C6: the ticket is taken once: a replayed completion restarts.
#[sqlx::test(migrations = false)]
async fn the_ticket_is_taken_once(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = mfa_stack(pool, connect).await;
    let ada = s.enrolled("ada@example.test").await;
    let mut jar = Jar::default();
    let (_, ticket) = s.to_step(&mut jar, "ada@example.test").await;
    let code = next_code(&ada.seed);
    completed(&s.mfa_post(&mut jar, CHALLENGE, &ticket, Some(("code", &code))).await);
    let again = s.mfa_post(&mut jar, CHALLENGE, &ticket, Some(("code", &code))).await;
    assert_ne!(again.status, 303, "{}", again.body);
}

/// C6: a continuation whose factor was reset meanwhile restarts.
#[sqlx::test(migrations = false)]
async fn a_continuation_after_a_reset_restarts(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = mfa_stack(pool, connect).await;
    let mut jar = Jar::default();
    let (ada, ticket) = s.enrol_to_codes(&mut jar, "ada@example.test").await;
    let (id, ..) = s.factor_row(ada.user).await.unwrap();
    let (caller, jti) = s.resetter().await;
    assert_eq!(s.reset_factor(caller, jti, id).await.status, 204);
    restarted(&s.mfa_post(&mut jar, CONTINUE, &ticket, None).await);
}

/// C6: a method no longer offered when the code is posted restarts the sign-in.
#[sqlx::test(migrations = false)]
async fn a_method_disabled_meanwhile_restarts(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = mfa_stack(pool, connect).await;
    let ada = s.enrolled("ada@example.test").await;
    let mut jar = Jar::default();
    let (_, ticket) = s.to_step(&mut jar, "ada@example.test").await;
    let mut data = seeded_sign_in();
    data["methods"][0]["mfa"] = json!({ "required": "always" });
    data["methods"][0]["userTypes"] = json!(["PORTAL"]);
    s.h.core.set_sign_in(SignInStub::Data(data));
    let answer = s
        .mfa_post(&mut jar, CHALLENGE, &ticket, Some(("code", &next_code(&ada.seed))))
        .await;
    assert_ne!(answer.status, 303, "{}", answer.body);
    assert!(!answer.body.contains("mfa_request"), "{}", answer.body);
}

/// C6 → Order: a flagged credential of an enrolled user shows the challenge first, then the
/// change form.
#[sqlx::test(migrations = false)]
async fn the_forced_change_follows_the_factor(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = mfa_stack(pool, connect).await;
    let ada = s.enrolled("ada@example.test").await;
    s.flag(ada.user).await;
    let mut jar = Jar::default();
    let (page, ticket) = s.to_step(&mut jar, "ada@example.test").await;
    assert!(is_challenge_page(&page), "{}", page.body);
    assert!(!page.body.contains("change_request"));
    let answer = s
        .mfa_post(&mut jar, CHALLENGE, &ticket, Some(("code", &next_code(&ada.seed))))
        .await;
    assert_eq!(answer.status, 200, "{}", answer.body);
    assert!(answer.body.contains("You must change your password before continuing."));
    assert!(answer.body.contains("change_request"));
    assert!(jar.session().is_none());
}

/// R11, C9: direct login of a user whose step is due answers `mfa_required`, before a flagged
/// credential's `credentials_expired`.
#[sqlx::test(migrations = false)]
async fn mfa_required_wins_over_credentials_expired(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = mfa_stack_with(pool, connect, "always", true).await;
    let ada = s.user_with_password("ada@example.test", PASSWORD).await;
    s.flag(ada.user_id).await;
    let answer = s.direct("ada@example.test", PASSWORD).await;
    assert_eq!(answer.status, 401, "{}", answer.body);
    assert_eq!(answer.json()["error"], "mfa_required");
    let failed = named(&s, "sign-in.failed").await;
    assert_eq!(failed.last().unwrap()["payload"]["details"]["reason"], "mfa-required");
}

/// R4, C8, C16: every MFA page sends the page CSP: no script, nothing framed, forms only to
/// kn-identity and the client's origin.
#[sqlx::test(migrations = false)]
async fn mfa_pages_send_the_csp(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = mfa_stack(pool, connect).await;
    s.user_with_password("ada@example.test", PASSWORD).await;
    let mut jar = Jar::default();
    let (enrol, ticket) = s.to_step(&mut jar, "ada@example.test").await;
    let seed = base32_decode(between(&enrol.body, r#"id="mfa-secret">"#, "<"));
    let codes = s
        .mfa_post(
            &mut jar,
            ENROL,
            &ticket,
            Some(("code", &totp::code_of_step(&seed, now_step()))),
        )
        .await;
    completed(&s.mfa_post(&mut jar, CONTINUE, &ticket, None).await);
    let (challenge, _) = s.to_step(&mut Jar::default(), "ada@example.test").await;
    for (name, page) in [("enrol", &enrol), ("codes", &codes), ("challenge", &challenge)] {
        assert_eq!(page.status, 200, "{name}: {}", page.body);
        let csp = page.headers["content-security-policy"].to_str().unwrap();
        for part in [
            "default-src 'none'",
            "script-src 'none'",
            "frame-ancestors 'none'",
            "base-uri 'none'",
            "form-action 'self' http://localhost:5173",
        ] {
            assert!(csp.contains(part), "{name}: {part} in {csp}");
        }
        assert!(!page.body.contains("<script"), "{name}");
    }
    // The QR code is inline SVG: no image is fetched.
    assert!(enrol.body.contains("<svg"));
}

/// C16: every MFA page and refusal is `no-store`, `nosniff` and `no-referrer`; its redirects are
/// `no-store`.
#[sqlx::test(migrations = false)]
async fn every_mfa_page_is_no_store(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = mfa_stack(pool, connect).await;
    s.user_with_password("ada@example.test", PASSWORD).await;
    let mut jar = Jar::default();
    let (enrol, ticket) = s.to_step(&mut jar, "ada@example.test").await;
    let wrong = s.mfa_post(&mut jar, ENROL, &ticket, Some(("code", WRONG_CODE))).await;
    let unknown = s
        .mfa_post(
            &mut jar,
            CHALLENGE,
            "unknown-ticket-unknown-ticket",
            Some(("code", WRONG_CODE)),
        )
        .await;
    let seed = base32_decode(between(&enrol.body, r#"id="mfa-secret">"#, "<"));
    let codes = s
        .mfa_post(
            &mut jar,
            ENROL,
            &ticket,
            Some(("code", &totp::code_of_step(&seed, now_step()))),
        )
        .await;
    let done = s.mfa_post(&mut jar, CONTINUE, &ticket, None).await;
    let mut jar = Jar::default();
    let (challenge, ticket) = s.to_step(&mut jar, "ada@example.test").await;
    let cancelled = s.mfa_post(&mut jar, super::flow::CANCEL, &ticket, None).await;
    for (name, page) in [
        ("enrol", &enrol),
        ("wrong", &wrong),
        ("unknown", &unknown),
        ("codes", &codes),
        ("challenge", &challenge),
    ] {
        let header = |name: &str| page.headers.get(name).map(|v| v.to_str().unwrap().to_owned());
        assert_eq!(header("cache-control").as_deref(), Some("no-store"), "{name}");
        assert_eq!(header("x-content-type-options").as_deref(), Some("nosniff"), "{name}");
        assert_eq!(header("referrer-policy").as_deref(), Some("no-referrer"), "{name}");
    }
    // The redirects (the completion's code, the cancel) carry no body, and are not stored either.
    for (name, redirect) in [("done", &done), ("cancelled", &cancelled)] {
        assert_eq!(redirect.status, 303, "{name}: {}", redirect.body);
        assert_eq!(redirect.headers["cache-control"], "no-store", "{name}");
    }
}

/// C16: no ticket, code, seed or recovery code of the MFA routes reaches tracing.
#[sqlx::test(migrations = false)]
async fn mfa_route_bodies_are_not_logged(pool: PgPoolOptions, connect: PgConnectOptions) {
    let (captured, _guard, _second) = crate::it::secrets::capture();
    let s = mfa_stack(pool, connect).await;
    let mut jar = Jar::default();
    let (enrolled, ticket) = s.enrol_to_codes(&mut jar, "ada@example.test").await;
    completed(&s.mfa_post(&mut jar, CONTINUE, &ticket, None).await);
    let mut jar = Jar::default();
    let (_, challenge) = s.to_step(&mut jar, "ada@example.test").await;
    s.mfa_post(
        &mut jar,
        RECOVERY,
        &challenge,
        Some(("recovery_code", "marker-recovery-0909")),
    )
    .await;
    completed(
        &s.mfa_post(
            &mut jar,
            RECOVERY,
            &challenge,
            Some(("recovery_code", &enrolled.codes[1])),
        )
        .await,
    );
    let secrets = vec![
        ticket,
        challenge,
        "marker-recovery-0909".to_owned(),
        totp::base32(&enrolled.seed),
        crate::util::b64url(&enrolled.seed),
        PASSWORD.to_owned(),
    ];
    s.served.stop().await;
    crate::it::secrets::assert_clean(&captured, &secrets);
    // The recovery codes are shorter than `assert_clean`'s floor: each is checked here, shown and
    // normalized.
    let lines = captured.0.lock().unwrap().clone();
    for code in &enrolled.codes {
        let normalized = super::recovery::normalize(code).unwrap();
        for line in &lines {
            assert!(
                !line.contains(code.as_str()) && !line.contains(&normalized),
                "a code reached tracing: {line}"
            );
        }
    }
}

/// C11 → Break-glass: the operator reset removes the factor, ends the sessions, stages the notice
/// and writes `mfa.reset` with actor `operator`; a second run finds no factor.
#[sqlx::test(migrations = false)]
async fn an_operator_reset_writes_an_operator_entry(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = mfa_stack(pool, connect).await;
    let ada = s.enrolled("ada@example.test").await;
    super::ops::operator_reset(&s.h.state, s.tenant, ada.user)
        .await
        .unwrap();
    assert!(s.factor_row(ada.user).await.is_none());
    assert_eq!(s.live_grants(ada.user).await, 0);
    assert!(s.purposes(ada.user).await.contains(&"MFA_RESET".to_owned()));
    let reset = named(&s, "mfa.reset").await;
    assert_eq!(reset.len(), 1);
    assert_eq!(reset[0]["payload"]["actor"]["type"], "operator");
    assert!(reset[0]["payload"]["actor"]["userId"].is_null());
    assert!(matches!(
        super::ops::operator_reset(&s.h.state, s.tenant, ada.user).await,
        Err(super::ops::OperatorResetError::NoFactor)
    ));
}

/// C5: the rewrap runner's work rewraps a previous key's seed, leaves a current one, and counts a
/// seed no key opens; the rewrapped seed still signs in.
#[sqlx::test(migrations = false)]
async fn the_rewrap_counts_each_factor(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = mfa_stack(pool, connect).await;
    let ada = s.enrolled("ada@example.test").await;
    let bob = s.user_with_password("bob@example.test", PASSWORD).await;
    let cy = s.user_with_password("cy@example.test", PASSWORD).await;
    s.seed_factor(bob.user_id).await;
    let cy_seed = s.seed_factor(cy.user_id).await;
    // Ada's seed under the previous key; Cy's under a key the ring does not hold.
    let mut admin = s.admin_sql().await;
    for (user, key) in [(ada.user, crate::testing::PREVIOUS_KEY), (cy.user_id, [3; 32])] {
        let (id, ..) = s.factor_row(user).await.unwrap();
        let seed = if user == ada.user {
            ada.seed.clone()
        } else {
            cy_seed.clone()
        };
        let sealed = SeedKeys::new(&Secret::new(key), &[])
            .unwrap()
            .seal(&seed, &factor_aad(s.tenant, user, id))
            .unwrap();
        sqlx::query(
            "UPDATE identity.mfa_factor SET seed_sealed = $3, key_id = $4 WHERE tenant_id = $1 AND user_id = $2",
        )
        .bind(s.tenant)
        .bind(user)
        .bind(sealed.bytes.expose())
        .bind(&sealed.key_id)
        .execute(&mut admin)
        .await
        .unwrap();
    }
    let keys = &s.h.state.seed_keys;
    let counts = super::ops::rewrap_tenant(&s.h.state.db, keys, s.tenant_id())
        .await
        .unwrap();
    assert_eq!(
        counts,
        super::ops::RewrapCounts {
            rewrapped: 1,
            current: 1,
            unreadable: 1
        }
    );
    assert_eq!(s.factor_row(ada.user).await.unwrap().4, keys.current_id());
    let again = super::ops::rewrap_tenant(&s.h.state.db, keys, s.tenant_id())
        .await
        .unwrap();
    assert_eq!((again.rewrapped, again.current, again.unreadable), (0, 2, 1));
    let mut jar = Jar::default();
    let (_, ticket) = s.to_step(&mut jar, "ada@example.test").await;
    completed(
        &s.mfa_post(&mut jar, CHALLENGE, &ticket, Some(("code", &next_code(&ada.seed))))
            .await,
    );
}
