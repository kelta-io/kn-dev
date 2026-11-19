#![allow(clippy::unwrap_used)]
use super::*;
use crate::settings::SameSite;

fn spec(secure: bool) -> CookieSpec {
    CookieSpec::new("kn", Uuid::nil(), secure, SameSite::Lax)
}

/// The request's step 3: trimmed, lower-cased, at most 320 characters, with an `@`.
#[test]
fn normalize_email_trims_lowers_and_bounds() {
    assert_eq!(
        normalize_email("  Pat@Example.TEST ").as_deref(),
        Some("pat@example.test")
    );
    assert_eq!(normalize_email(""), None);
    assert_eq!(normalize_email("   "), None);
    assert_eq!(normalize_email("no-at-sign"), None);
    let long = format!("{}@example.test", "a".repeat(MAX_EMAIL_CHARS));
    assert_eq!(normalize_email(&long), None);
    let edge = format!("{}@x", "a".repeat(MAX_EMAIL_CHARS - 2));
    assert!(normalize_email(&edge).is_some());
}

/// Redeem step 4: only the local part's first character and the domain show.
#[test]
fn mask_keeps_the_first_character_and_the_domain() {
    assert_eq!(mask("pat@example.test"), "p\u{2022}\u{2022}\u{2022}@example.test");
    assert_eq!(
        mask("\u{e9}lise@example.test"),
        "\u{e9}\u{2022}\u{2022}\u{2022}@example.test"
    );
}

/// The mailed URL carries the token in the fragment, never the query.
#[test]
fn url_puts_the_token_in_the_fragment() {
    let token = Secret::new("abc".to_owned());
    assert_eq!(
        url("https://auth.example.test/acme", &token).expose(),
        "https://auth.example.test/acme/magic-link/continue#abc"
    );
}

/// C8: the landing cookie is `SameSite=Strict` and host-only; `Secure` (and `__Host-`) on https.
#[test]
fn landing_cookie_attributes() {
    let secure = spec(true);
    let set = set_landing_cookie(&secure, "v", LANDING_MAX_AGE);
    assert_eq!(
        set,
        format!(
            "__Host-kn-{}-ml=v; Path=/; Max-Age=600; HttpOnly; SameSite=Strict; Secure",
            Uuid::nil()
        )
    );
    assert!(clear_landing_cookie(&secure).contains("Max-Age=0"));
    let plain = set_landing_cookie(&spec(false), "v", LANDING_MAX_AGE);
    assert!(!plain.contains("Secure") && !plain.starts_with("__Host-"), "{plain}");
}
