//! Rendering of an already validated Core variant; no mail context enters Debug output.
use kn_config::Secret;
use kn_template::{Limits, Part};
use serde_json::{Value, json};
use url::Url;

/// Sources returned by Core's authenticated, bounded, dispatch-time validated template read.
pub struct Sources<'a> {
    /// Subject template.
    pub subject: &'a str,
    /// HTML template.
    pub html: &'a str,
    /// Optional plain-text template.
    pub text: Option<&'a str>,
}

/// The tenant's brand for its mail (kn-dev spec p5/02 C17), `tenant.brand` in the render context.
///
/// Core already checks both values, but the color lands in a CSS context, where HTML escaping
/// protects nothing: [`Brand::checked`] re-checks each and drops a failing one to `None`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Brand {
    /// The serialized WHATWG URL of an `https` logo with no userinfo.
    pub logo_url: Option<String>,
    /// A lowercase `#rrggbb` color.
    pub primary_color: Option<String>,
    /// The effective `ui.brand.name` at the message's node (kn-dev spec p9/08 R18):
    /// `tenant.brand.name`, beside `tenant.name` (the tenant's own name, unchanged).
    pub name: Option<String>,
}

/// The longest logo URL core sends (`message-template-variants.v1`'s `maxLength`).
const LOGO_URL_MAX: usize = 2048;
/// The longest brand name (`ui.brand.name`, kn-dev spec p9/08 §2).
const NAME_MAX: usize = 100;

/// A Unicode format character (`\p{Cf}`): bidi overrides and isolates, zero-width characters,
/// the soft hyphen, tags. `ui.brand.name` has none (kn-dev spec p9/08 §2).
fn format_char(c: char) -> bool {
    matches!(
        u32::from(c),
        0x00AD
            | 0x0600..=0x0605
            | 0x061C
            | 0x06DD
            | 0x070F
            | 0x0890..=0x0891
            | 0x08E2
            | 0x180E
            | 0x200B..=0x200F
            | 0x202A..=0x202E
            | 0x2060..=0x2064
            | 0x2066..=0x206F
            | 0xFEFF
            | 0xFFF9..=0xFFFB
            | 0x110BD
            | 0x110CD
            | 0x13430..=0x1343F
            | 0x1BCA0..=0x1BCA3
            | 0x1D173..=0x1D17A
            | 0xE0001
            | 0xE0020..=0xE007F
    )
}

impl Brand {
    /// Keeps a logo URL that parses as an `https` URL with a host and no userinfo (written in
    /// its serialized form) and a color that matches `^#[0-9a-f]{6}$`; anything else is `None`.
    pub fn checked(logo_url: Option<&str>, primary_color: Option<&str>) -> Self {
        let logo_url = logo_url
            .filter(|raw| raw.len() <= LOGO_URL_MAX)
            .and_then(|raw| Url::parse(raw).ok())
            .filter(|url| {
                url.scheme() == "https"
                    && url.host_str().is_some_and(|host| !host.is_empty())
                    && url.username().is_empty()
                    && url.password().is_none()
            })
            .map(String::from)
            .filter(|url| url.len() <= LOGO_URL_MAX);
        let primary_color = primary_color
            .filter(|color| {
                let bytes = color.as_bytes();
                bytes.len() == 7
                    && bytes[0] == b'#'
                    && bytes[1..]
                        .iter()
                        .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(byte))
            })
            .map(str::to_owned);
        Self {
            logo_url,
            primary_color,
            name: None,
        }
    }

    /// The brand with `name` (kn-dev spec p9/08 R18), re-checked as `ui.brand.name` is written:
    /// 1–100 characters, no control or format character. Anything else is `None`.
    pub fn named(self, name: Option<&str>) -> Self {
        let name = name
            .filter(|name| {
                (1..=NAME_MAX).contains(&name.chars().count())
                    && !name.chars().any(|c| c.is_control() || format_char(c))
            })
            .map(str::to_owned);
        Self { name, ..self }
    }
}

/// `tenant.appUrl` (kn-dev spec p6/07 C16): `{ui_base_url, else public_base_url}/{slug}`, each
/// base trimmed and without a trailing `/`; empty when both are blank, so a template can link into
/// the tenant's app without knowing the platform's address.
pub fn app_url(ui_base_url: Option<&str>, public_base_url: Option<&str>, slug: &str) -> String {
    let base = [ui_base_url, public_base_url]
        .into_iter()
        .flatten()
        .map(|base| base.trim().trim_end_matches('/'))
        .find(|base| !base.is_empty());
    match base {
        Some(base) if !slug.is_empty() => format!("{base}/{slug}"),
        _ => String::new(),
    }
}

/// Caller-bounded variables plus reserved context read from Core/the validated recipient.
pub struct Context<'a> {
    /// Committed tenant display name; never fabricated from a slug.
    pub tenant_name: &'a str,
    /// Committed tenant slug.
    pub tenant_slug: &'a str,
    /// The tenant's checked brand.
    pub tenant_brand: &'a Brand,
    /// `tenant.appUrl` (kn-dev spec p6/07 C16): [`app_url`] of the platform's UI and public base
    /// URLs and the slug, empty when both are blank.
    pub tenant_app_url: &'a str,
    /// The validated single addr-spec.
    pub recipient: &'a Secret<String>,
    /// Already schema/byte validated caller variables.
    pub variables: &'a Value,
}

/// Rendered mail retained only in tenant storage/the SMTP adapter, never serialized as a log.
#[derive(Debug)]
pub struct Rendered {
    /// Authorized log readers may see the subject explicitly.
    pub subject: Secret<String>,
    /// Stored until SENT/FAILED, then cleared.
    pub html: Secret<String>,
    /// Stored until SENT/FAILED, then cleared.
    pub text: Option<Secret<String>>,
}

/// Render refusal without input data.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum Error {
    /// Variables must be an object.
    #[error("Variables must be an object")]
    Variables,
    /// The caller cannot replace tenant/recipient context.
    #[error("Reserved render context cannot be overridden")]
    Reserved,
    /// Limits must remain enabled.
    #[error("Render limits must be positive")]
    Limits,
    /// The failed part is safe to return as TEMPLATE_RENDER_FAILED meta.part.
    #[error("Template render failed in {part:?}")]
    Part {
        /// Part name only.
        part: Part,
        /// Categorized failure; no source/context.
        reason: kn_template::Error,
    },
}

fn part(
    source: &str,
    part: Part,
    context: &Value,
    fuel: u64,
    remaining: &mut usize,
) -> Result<Secret<String>, Error> {
    // An exhausted total budget can still admit an empty part. One temporary byte keeps the
    // shared renderer's positive-limit invariant, then the exact remaining budget is checked.
    let result = kn_template::render(
        source,
        part,
        context,
        Limits {
            fuel,
            max_bytes: (*remaining).max(1),
        },
    )
    .map_err(|reason| Error::Part { part, reason })?;
    let size = result.expose().len();
    if size > *remaining {
        return Err(Error::Part {
            part,
            reason: kn_template::Error::Output,
        });
    }
    *remaining -= size;
    Ok(result)
}

/// Renders all parts under one aggregate output budget. MIME encoding is checked separately
/// against the same message byte setting before SMTP.
pub fn render(
    sources: Sources<'_>,
    context: Context<'_>,
    limits: Limits,
) -> Result<Rendered, Error> {
    if limits.fuel == 0 || limits.max_bytes == 0 {
        return Err(Error::Limits);
    }
    let Some(mut variables) = context.variables.as_object().cloned() else {
        return Err(Error::Variables);
    };
    if variables.contains_key("tenant") || variables.contains_key("recipient") {
        return Err(Error::Reserved);
    }
    variables.insert(
        "tenant".into(),
        json!({
            "name": context.tenant_name,
            "slug": context.tenant_slug,
            "appUrl": context.tenant_app_url,
            "brand": {
                "logoUrl": context.tenant_brand.logo_url,
                "primaryColor": context.tenant_brand.primary_color,
                "name": context.tenant_brand.name,
            },
        }),
    );
    variables.insert(
        "recipient".into(),
        json!({"email":context.recipient.expose()}),
    );
    let variables = Value::Object(variables);
    let mut remaining = limits.max_bytes;
    // The protocol's rendered subject cap is 998 Unicode characters. Bound UTF-8 output
    // before allocating it, then check the precise character count (at most four bytes each).
    let mut subject_budget = remaining.min(998 * 4);
    let subject = part(
        sources.subject,
        Part::Subject,
        &variables,
        limits.fuel,
        &mut subject_budget,
    )?;
    if subject.expose().chars().count() > 998 {
        return Err(Error::Part {
            part: Part::Subject,
            reason: kn_template::Error::Output,
        });
    }
    remaining -= subject.expose().len();
    let html = part(
        sources.html,
        Part::Html,
        &variables,
        limits.fuel,
        &mut remaining,
    )?;
    let text = sources
        .text
        .map(|source| part(source, Part::Text, &variables, limits.fuel, &mut remaining))
        .transpose()?;
    Ok(Rendered {
        subject,
        html,
        text,
    })
}

/// The context of a channel part: caller variables plus `tenant` (with its brand) and an empty
/// `recipient` (kn-dev spec p10/13 R10, R12: a text, a push, an inbox row or a chat line carries
/// no address, and a channel with no logo uses `tenant.brand.name` only).
pub struct PartContext<'a> {
    /// Committed tenant display name.
    pub tenant_name: &'a str,
    /// Committed tenant slug.
    pub tenant_slug: &'a str,
    /// The tenant's checked brand.
    pub tenant_brand: &'a Brand,
    /// `tenant.appUrl`.
    pub tenant_app_url: &'a str,
    /// Already schema/byte validated caller variables.
    pub variables: &'a Value,
}

/// Renders one channel part (`sms` `text`, `push` `title`, ...) as text: no HTML escaping, within
/// `max_bytes` and `fuel`. The failed part is the caller's to name (R25).
pub fn render_channel_part(
    source: &str,
    context: &PartContext<'_>,
    limits: Limits,
) -> Result<Secret<String>, Error> {
    if limits.fuel == 0 || limits.max_bytes == 0 {
        return Err(Error::Limits);
    }
    let Some(mut variables) = context.variables.as_object().cloned() else {
        return Err(Error::Variables);
    };
    if variables.contains_key("tenant") || variables.contains_key("recipient") {
        return Err(Error::Reserved);
    }
    variables.insert(
        "tenant".into(),
        json!({
            "name": context.tenant_name,
            "slug": context.tenant_slug,
            "appUrl": context.tenant_app_url,
            "brand": {"name": context.tenant_brand.name, "logoUrl": null, "primaryColor": null},
        }),
    );
    variables.insert("recipient".into(), json!({}));
    let mut remaining = limits.max_bytes;
    part(
        source,
        Part::Text,
        &Value::Object(variables),
        limits.fuel,
        &mut remaining,
    )
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    fn limits() -> Limits {
        Limits {
            fuel: 10_000,
            max_bytes: 4096,
        }
    }
    #[test]
    fn reserved_context_and_html_escaping_are_applied_without_exposing_debug_data() {
        let recipient = Secret::new("ada@example.com".to_owned());
        let brand = Brand::default();
        let variables =
            json!({"firstName":"<Ada & Co>","actionUrl":"https://example.com/#secret-link"});
        let rendered = render(
            Sources {
                subject: "{{ tenant.name }} notice",
                html: "{{ firstName }} {{ actionUrl }}",
                text: Some("{{ firstName }} {{ recipient.email }}"),
            },
            Context {
                tenant_name: "Acme",
                tenant_slug: "acme",
                tenant_brand: &brand,
                tenant_app_url: "",
                recipient: &recipient,
                variables: &variables,
            },
            limits(),
        )
        .unwrap();
        assert_eq!(rendered.subject.expose(), "Acme notice");
        assert!(rendered.html.expose().contains("&lt;Ada &amp; Co&gt;"));
        assert_eq!(
            rendered.text.as_ref().unwrap().expose(),
            "<Ada & Co> ada@example.com"
        );
        let debug = format!("{rendered:?}");
        assert!(!debug.contains("secret-link") && !debug.contains("ada@example.com"));
        for variables in [json!({"tenant":{}}), json!({"recipient":{}})] {
            assert!(matches!(
                render(
                    Sources {
                        subject: "x",
                        html: "x",
                        text: None
                    },
                    Context {
                        tenant_name: "Acme",
                        tenant_slug: "acme",
                        tenant_brand: &brand,
                        tenant_app_url: "",
                        recipient: &recipient,
                        variables: &variables
                    },
                    limits()
                ),
                Err(Error::Reserved)
            ));
        }
    }
    #[test]
    fn aggregate_utf8_budget_and_header_injection_are_rejected() {
        let recipient = Secret::new("ada@example.com".to_owned());
        let brand = Brand::default();
        let variables = json!({});
        let context = || Context {
            tenant_name: "Acme",
            tenant_slug: "acme",
            tenant_brand: &brand,
            tenant_app_url: "",
            recipient: &recipient,
            variables: &variables,
        };
        let failure = render(
            Sources {
                subject: "Hello",
                html: "世界",
                text: None,
            },
            context(),
            Limits {
                max_bytes: 10,
                ..limits()
            },
        )
        .unwrap_err();
        assert_eq!(
            failure,
            Error::Part {
                part: Part::Html,
                reason: kn_template::Error::Output
            }
        );
        assert!(
            render(
                Sources {
                    subject: "Hello",
                    html: "世界",
                    text: None
                },
                context(),
                Limits {
                    max_bytes: 11,
                    ..limits()
                }
            )
            .is_ok()
        );
        assert_eq!(
            render(
                Sources {
                    subject: "Hello\r\nBcc: attacker",
                    html: "x",
                    text: None
                },
                context(),
                limits()
            )
            .unwrap_err(),
            Error::Part {
                part: Part::Subject,
                reason: kn_template::Error::SubjectLineBreak
            }
        );
    }
    #[test]
    fn rendered_subject_obeys_the_protocol_character_cap_before_queueing() {
        let recipient = Secret::new("ada@example.com".to_owned());
        let brand = Brand::default();
        for (text, valid) in [
            ("a".repeat(998), true),
            ("a".repeat(999), false),
            ("😀".repeat(998), true),
            ("😀".repeat(999), false),
        ] {
            let variables = json!({"value": text});
            let result = render(
                Sources {
                    subject: "{{ value }}",
                    html: "x",
                    text: None,
                },
                Context {
                    tenant_name: "Acme",
                    tenant_slug: "acme",
                    tenant_brand: &brand,
                    tenant_app_url: "",
                    recipient: &recipient,
                    variables: &variables,
                },
                limits(),
            );
            assert_eq!(result.is_ok(), valid);
            if !valid {
                assert!(matches!(
                    result,
                    Err(Error::Part {
                        part: Part::Subject,
                        reason: kn_template::Error::Output
                    })
                ));
            }
        }
    }

    fn packaged(key: &str) -> (String, Option<String>) {
        let seeds: Value =
            serde_json::from_str(crate::package::file("records/message-templates.json")).unwrap();
        let row = seeds["records"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["key"] == key)
            .unwrap();
        (
            row["html"].as_str().unwrap().to_owned(),
            row["text"].as_str().map(str::to_owned),
        )
    }
    fn identity_mail(key: &str, brand: &Brand) -> Rendered {
        let recipient = Secret::new("ada@example.com".to_owned());
        let variables = json!({
            "actionUrl": "https://acme.example.com/claim#token",
            "expiresAt": "2030-01-01T00:00:00Z",
            "changedAt": "2030-01-01T00:00:00Z",
            "unlockAt": "2030-01-01T00:00:00Z",
            "unlockedAt": "2030-01-01T00:00:00Z",
            "email": "ada@example.com",
            "lockedUntil": "2030-01-01T00:00:00Z",
            "nodeName": "Northwind",
            "signInUrl": "https://acme.example.com/sign-in",
            "openedAt": "2030-01-01T00:00:00Z",
            "until": "2030-01-01T01:00:00Z",
            "mode": "read-only",
        });
        let (html, text) = packaged(key);
        render(
            Sources {
                subject: "{{ tenant.name }}",
                html: &html,
                text: text.as_deref(),
            },
            Context {
                tenant_name: "Acme & Co",
                tenant_slug: "acme",
                tenant_brand: brand,
                tenant_app_url: "",
                recipient: &recipient,
                variables: &variables,
            },
            limits(),
        )
        .unwrap()
    }
    const IDENTITY: [&str; 15] = [
        "user.invite",
        "user.password_reset",
        "user.password_changed",
        "user.account_locked",
        "user.account_unlocked",
        "user.password_recovery",
        "user.email_verification",
        "user.magic_link",
        "user.portal_invite",
        "user.portal_signup",
        "user.mfa_enrolled",
        "user.mfa_reset",
        "user.mfa_locked",
        "user.access_granted",
        "user.impersonation_notice",
    ];
    /// kn-dev spec p6/07 C16: the UI base URL first, else the public one, then the slug.
    #[test]
    fn tenant_app_url_from_ui_base_url_else_public() {
        assert_eq!(
            app_url(
                Some("https://app.example.com/"),
                Some("https://api.example.com"),
                "acme"
            ),
            "https://app.example.com/acme"
        );
        assert_eq!(
            app_url(Some("  "), Some("https://api.example.com/base/"), "acme"),
            "https://api.example.com/base/acme"
        );
        assert_eq!(
            app_url(None, Some("http://localhost:8080"), "acme"),
            "http://localhost:8080/acme"
        );
        let recipient = Secret::new("ada@example.com".to_owned());
        let rendered = render(
            Sources {
                subject: "x",
                html: "{{ tenant.appUrl }}/m/kn-support",
                text: Some("{{ tenant.appUrl }}"),
            },
            Context {
                tenant_name: "Acme",
                tenant_slug: "acme",
                tenant_brand: &Brand::default(),
                tenant_app_url: "https://app.example.com/acme",
                recipient: &recipient,
                variables: &json!({}),
            },
            limits(),
        )
        .unwrap();
        // HTML escaping writes `/` as `&#x2f;`, which an attribute decodes back.
        assert_eq!(
            rendered.html.expose(),
            "https:&#x2f;&#x2f;app.example.com&#x2f;acme/m/kn-support"
        );
        assert_eq!(
            rendered.text.unwrap().expose(),
            "https://app.example.com/acme"
        );
    }

    /// C16: both settings blank (or no slug) is an empty `tenant.appUrl`, never a relative link.
    #[test]
    fn app_url_empty_when_unset() {
        assert_eq!(app_url(None, None, "acme"), "");
        assert_eq!(app_url(Some(""), Some(" / "), "acme"), "");
        assert_eq!(app_url(Some("https://app.example.com"), None, ""), "");
    }

    /// C16: `tenant` stays reserved, so a caller cannot set its own `appUrl`.
    #[test]
    fn app_url_is_reserved() {
        let recipient = Secret::new("ada@example.com".to_owned());
        let result = render(
            Sources {
                subject: "x",
                html: "{{ tenant.appUrl }}",
                text: None,
            },
            Context {
                tenant_name: "Acme",
                tenant_slug: "acme",
                tenant_brand: &Brand::default(),
                tenant_app_url: "https://app.example.com/acme",
                recipient: &recipient,
                variables: &json!({"tenant": {"appUrl": "https://evil.example"}}),
            },
            limits(),
        );
        assert_eq!(result.unwrap_err(), Error::Reserved);
    }

    #[test]
    fn tenant_brand_is_in_the_context() {
        let recipient = Secret::new("ada@example.com".to_owned());
        let variables = json!({});
        let brand = Brand::checked(Some("https://cdn.example.com/logo.png"), Some("#1a2b3c"));
        let rendered = render(
            Sources {
                subject: "x",
                html: "{{ tenant.brand.logoUrl is none }}|{{ tenant.brand.primaryColor }}",
                text: Some("{{ tenant.brand.logoUrl }}"),
            },
            Context {
                tenant_name: "Acme",
                tenant_slug: "acme",
                tenant_brand: &brand,
                tenant_app_url: "",
                recipient: &recipient,
                variables: &variables,
            },
            limits(),
        )
        .unwrap();
        assert_eq!(rendered.html.expose(), "False|#1a2b3c");
        assert_eq!(
            rendered.text.unwrap().expose(),
            "https://cdn.example.com/logo.png"
        );
        // The packaged identity templates show the logo with the tenant's name and color the
        // one button; without a brand they render as before: no image, no style.
        for key in IDENTITY {
            let branded = identity_mail(key, &brand);
            let html = branded.html.expose();
            assert!(
                html.contains(
                    // HTML escaping writes `/` as `&#x2f;`, which an attribute decodes back.
                    r#"<img src="https:&#x2f;&#x2f;cdn.example.com&#x2f;logo.png" alt="Acme &amp; Co" height="48">"#
                ),
                "{key}"
            );
            let button = matches!(
                key,
                "user.invite"
                    | "user.password_reset"
                    | "user.password_recovery"
                    | "user.email_verification"
                    | "user.magic_link"
                    | "user.portal_invite"
                    | "user.portal_signup"
            );
            assert_eq!(html.contains("background-color:#1a2b3c"), button, "{key}");
            let plain = identity_mail(key, &Brand::default());
            let html = plain.html.expose();
            assert!(!html.contains("<img") && !html.contains("style="), "{key}");
            assert_eq!(
                html.contains(r#"<a href="https:&#x2f;&#x2f;acme.example.com&#x2f;claim#token">"#),
                button,
                "{key}"
            );
            assert_eq!(branded.text.unwrap().expose(), plain.text.unwrap().expose());
        }
    }
    /// Kn-dev spec p10/14 R52: the notice says what the staff user could do, in both modes, and
    /// names no actor and no reason (it is given neither).
    #[test]
    fn impersonation_notice_states_the_mode() {
        let (html, text) = packaged("user.impersonation_notice");
        let recipient = Secret::new("ada@example.com".to_owned());
        for (mode, said, other) in [
            ("read-only", "view only", "view and change"),
            ("read-write", "view and change", "view only"),
        ] {
            let variables = json!({
                "openedAt": "2030-01-01T00:00:00Z",
                "until": "2030-01-01T01:00:00Z",
                "mode": mode,
            });
            let rendered = render(
                Sources {
                    subject: "x",
                    html: &html,
                    text: text.as_deref(),
                },
                Context {
                    tenant_name: "Acme",
                    tenant_slug: "acme",
                    tenant_brand: &Brand::default(),
                    tenant_app_url: "",
                    recipient: &recipient,
                    variables: &variables,
                },
                limits(),
            )
            .unwrap();
            let body = rendered.text.unwrap();
            let body = body.expose();
            assert!(
                body.contains(said) && !body.contains(other),
                "{mode}: {body}"
            );
            assert!(body.contains("2030-01-01T00:00:00Z") && body.contains("2030-01-01T01:00:00Z"));
        }
    }
    /// Kn-dev spec p9/08 R18: the brand's name at the message's node is `tenant.brand.name`,
    /// escaped like any value, beside `tenant.name` (the tenant's own name, unchanged). A name
    /// that fails `ui.brand.name`'s rules (empty, over 100 characters, a control or format
    /// character) is dropped to `null`; without one the context has `null`.
    #[test]
    fn brand_name_is_in_the_context() {
        let recipient = Secret::new("ada@example.com".to_owned());
        let variables = json!({});
        let render_with = |brand: &Brand| {
            render(
                Sources {
                    subject: "{{ tenant.brand.name or tenant.name }}",
                    html: "{{ tenant.name }}|{{ tenant.brand.name }}",
                    text: Some("{{ tenant.brand.name is none }}"),
                },
                Context {
                    tenant_name: "Acme",
                    tenant_slug: "acme",
                    tenant_brand: brand,
                    tenant_app_url: "",
                    recipient: &recipient,
                    variables: &variables,
                },
                limits(),
            )
            .unwrap()
        };
        let named = Brand::checked(None, None).named(Some("North <West>"));
        assert_eq!(named.name.as_deref(), Some("North <West>"));
        let rendered = render_with(&named);
        assert_eq!(rendered.subject.expose(), "North <West>");
        assert_eq!(rendered.html.expose(), "Acme|North &lt;West&gt;");
        assert_eq!(rendered.text.unwrap().expose(), "False");
        let unnamed = render_with(&Brand::checked(None, None).named(None));
        assert_eq!(unnamed.subject.expose(), "Acme");
        assert_eq!(unnamed.text.unwrap().expose(), "True");
        let long = "n".repeat(101);
        for bad in [
            "",
            long.as_str(),
            "a\u{202E}b",
            "a\u{200B}b",
            "a\nb",
            "a\u{0007}",
        ] {
            assert_eq!(
                Brand::checked(None, None).named(Some(bad)).name,
                None,
                "{bad:?}"
            );
        }
        assert_eq!(
            Brand::checked(None, None)
                .named(Some(&"n".repeat(100)))
                .name
                .map(|name| name.len()),
            Some(100)
        );
    }
    /// Spec p5/03 C17: the self-service reset and the verification mail are their own
    /// templates, branded as the other identity mail, and the link is never in a subject.
    #[test]
    fn recovery_and_verification_templates_render_the_brand() {
        let seeds: Value =
            serde_json::from_str(crate::package::file("records/message-templates.json")).unwrap();
        let subject = |key: &str| {
            seeds["records"]
                .as_array()
                .unwrap()
                .iter()
                .find(|row| row["key"] == key)
                .unwrap()["subject"]
                .as_str()
                .unwrap()
                .to_owned()
        };
        let brand = Brand::checked(Some("https://cdn.example.com/logo.png"), Some("#1a2b3c"));
        let recipient = Secret::new("ada@example.com".to_owned());
        let variables = json!({
            "firstName": "Ada",
            "email": "ada@example.com",
            "actionUrl": "https://acme.example.com/auth/acme/claim#token",
            "expiresAt": "2030-01-01T00:00:00Z",
        });
        for (key, want_subject, button, lines) in [
            (
                "user.password_recovery",
                "Reset your Acme & Co password",
                "Reset password",
                &["If you did not ask for this, ignore this mail. Your password has not changed."]
                    [..],
            ),
            (
                "user.email_verification",
                "Verify your email for Acme & Co",
                "Verify my email",
                &["ada@example.com"][..],
            ),
        ] {
            let source = subject(key);
            assert!(!source.contains("actionUrl"), "{key}");
            let (html, text) = packaged(key);
            let rendered = render(
                Sources {
                    subject: &source,
                    html: &html,
                    text: text.as_deref(),
                },
                Context {
                    tenant_name: "Acme & Co",
                    tenant_slug: "acme",
                    tenant_brand: &brand,
                    tenant_app_url: "",
                    recipient: &recipient,
                    variables: &variables,
                },
                limits(),
            )
            .unwrap();
            let subject = rendered.subject.expose();
            assert!(
                !subject.contains("token") && !subject.contains("claim"),
                "{key}"
            );
            assert_eq!(subject, want_subject, "{key}");
            let html = rendered.html.expose();
            assert!(html.contains("Hi Ada,"), "{key}");
            assert!(
                html.contains(
                    r#"<img src="https:&#x2f;&#x2f;cdn.example.com&#x2f;logo.png" alt="Acme &amp; Co" height="48">"#
                ),
                "{key}"
            );
            assert!(html.contains("background-color:#1a2b3c"), "{key}");
            assert!(html.contains(&format!(">{button}</a>")), "{key}");
            assert!(html.contains("Expires: 2030-01-01T00:00:00Z"), "{key}");
            let text = rendered.text.unwrap();
            let text = text.expose();
            assert!(
                text.contains("https://acme.example.com/auth/acme/claim#token"),
                "{key}"
            );
            for line in lines {
                assert!(html.contains(line) && text.contains(line), "{key}: {line}");
            }
        }
    }

    /// The portal's sign-in mails (kn-dev spec p5/10 C19) render the brand, the link and its
    /// expiry, and their subjects name the tenant but never carry the token.
    #[test]
    fn portal_templates_render_the_brand() {
        let seeds: Value =
            serde_json::from_str(crate::package::file("records/message-templates.json")).unwrap();
        let recipient = Secret::new("ada@example.com".to_owned());
        let brand = Brand::checked(Some("https://cdn.example.com/logo.png"), Some("#1a2b3c"));
        let variables = json!({
            "firstName": "Ada",
            "actionUrl": "https://acme.example.com/portal/sign-in#token-0123456789",
            "expiresAt": "2030-01-01T00:15:00Z",
        });
        for (key, subject) in [
            ("user.magic_link", "Your sign-in link for Acme & Co"),
            ("user.portal_invite", "You have been invited to Acme & Co"),
            ("user.portal_signup", "Confirm your email for Acme & Co"),
        ] {
            let row = seeds["records"]
                .as_array()
                .unwrap()
                .iter()
                .find(|row| row["key"] == key)
                .unwrap();
            assert!(
                !row["subject"].as_str().unwrap().contains("actionUrl"),
                "{key}"
            );
            assert_eq!(
                row["variables"]["properties"]["actionUrl"]["x-kn-secret"], true,
                "{key}"
            );
            let rendered = render(
                Sources {
                    subject: row["subject"].as_str().unwrap(),
                    html: row["html"].as_str().unwrap(),
                    text: row["text"].as_str(),
                },
                Context {
                    tenant_name: "Acme & Co",
                    tenant_slug: "acme",
                    tenant_brand: &brand,
                    tenant_app_url: "",
                    recipient: &recipient,
                    variables: &variables,
                },
                limits(),
            )
            .unwrap();
            assert_eq!(rendered.subject.expose(), subject, "{key}");
            assert!(!rendered.subject.expose().contains("token"), "{key}");
            let html = rendered.html.expose();
            assert!(
                html.contains(
                    r#"<img src="https:&#x2f;&#x2f;cdn.example.com&#x2f;logo.png" alt="Acme &amp; Co" height="48">"#
                ),
                "{key}"
            );
            assert!(html.contains("background-color:#1a2b3c"), "{key}");
            assert!(html.contains("Acme &amp; Co"), "{key}");
            assert!(
                html.contains(
                    "https:&#x2f;&#x2f;acme.example.com&#x2f;portal&#x2f;sign-in#token-0123456789"
                ),
                "{key}"
            );
            assert!(html.contains("2030-01-01T00:15:00Z"), "{key}");
            let text = rendered.text.unwrap();
            let text = text.expose();
            if key == "user.portal_signup" {
                // Spec p5/11 finding 7: the signup mail carries no name, whatever is passed.
                assert!(!html.contains("Ada") && !text.contains("Ada"), "{key}");
            } else {
                assert!(html.contains("Hi Ada,"), "{key}");
            }
            assert!(text.contains("Acme & Co"), "{key}");
            assert!(
                text.contains("https://acme.example.com/portal/sign-in#token-0123456789"),
                "{key}"
            );
            assert!(text.contains("2030-01-01T00:15:00Z"), "{key}");
        }
    }
    #[test]
    fn an_invalid_brand_value_is_dropped() {
        for logo in [
            "http://cdn.example.com/logo.png",
            "https://user:pass@cdn.example.com/logo.png",
            "https://user@cdn.example.com/logo.png",
            "javascript:alert(1)",
            "data:image/png;base64,AAAA",
            "//cdn.example.com/logo.png",
            "not a url",
            "",
        ] {
            assert_eq!(Brand::checked(Some(logo), None), Brand::default(), "{logo}");
        }
        let long = format!("https://cdn.example.com/{}", "a".repeat(2048));
        assert_eq!(Brand::checked(Some(&long), None), Brand::default());
        // The serialized URL is written, never the raw string.
        assert_eq!(
            Brand::checked(Some("HTTPS://CDN.Example.com/a b.png"), None).logo_url,
            Some("https://cdn.example.com/a%20b.png".to_owned())
        );
        for color in [
            "#1A2B3C",
            "#1a2b3",
            "#1a2b3c4",
            "1a2b3c4",
            "red",
            "#1a2b3g",
            "#1a2b3c;background:url(x)",
            "#1a2b3c\n",
            "",
        ] {
            assert_eq!(
                Brand::checked(None, Some(color)),
                Brand::default(),
                "{color}"
            );
        }
        // A dropped value renders as no brand at all.
        let brand = Brand::checked(Some("http://cdn.example.com/x.png"), Some("red;x"));
        for key in IDENTITY {
            let html = identity_mail(key, &brand).html.expose().to_owned();
            assert!(!html.contains("<img") && !html.contains("style="), "{key}");
        }
    }
}
