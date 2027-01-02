//! Rendering of a validated template variant: what kn-notify sends and what the preview shows are
//! made here, by one function (kn-dev spec p8/45 R36). **Security path.** No mail context enters
//! `Debug` output or an error.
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

impl Error {
    /// The part that failed, as `meta.part` of `TEMPLATE_RENDER_FAILED` names it; what fails before
    /// any part is the subject's, the first.
    pub fn part(&self) -> &'static str {
        match self {
            Self::Part { part: Part::Html, .. } => "html",
            Self::Part { part: Part::Text, .. } => "text",
            _ => "subject",
        }
    }
}

fn part(source: &str, part: Part, context: &Value, fuel: u64, remaining: &mut usize) -> Result<Secret<String>, Error> {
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
pub fn render(sources: Sources<'_>, context: Context<'_>, limits: Limits) -> Result<Rendered, Error> {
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
    variables.insert("recipient".into(), json!({"email":context.recipient.expose()}));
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
    let html = part(sources.html, Part::Html, &variables, limits.fuel, &mut remaining)?;
    let text = sources
        .text
        .map(|source| part(source, Part::Text, &variables, limits.fuel, &mut remaining))
        .transpose()?;
    Ok(Rendered { subject, html, text })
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
pub fn render_channel_part(source: &str, context: &PartContext<'_>, limits: Limits) -> Result<Secret<String>, Error> {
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
        let variables = json!({"firstName":"<Ada & Co>","actionUrl":"https://example.com/#secret-link"});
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
        assert_eq!(rendered.text.as_ref().unwrap().expose(), "<Ada & Co> ada@example.com");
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
        assert_eq!(rendered.text.unwrap().expose(), "https://app.example.com/acme");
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
        for bad in ["", long.as_str(), "a\u{202E}b", "a\u{200B}b", "a\nb", "a\u{0007}"] {
            assert_eq!(Brand::checked(None, None).named(Some(bad)).name, None, "{bad:?}");
        }
        assert_eq!(
            Brand::checked(None, None)
                .named(Some(&"n".repeat(100)))
                .name
                .map(|name| name.len()),
            Some(100)
        );
    }

    /// Kn-dev spec p8/45 R36: what the preview shows of an unsaved template is, byte for byte, what
    /// a send makes of the sources core answers for it once saved.
    #[test]
    fn the_preview_is_the_send() {
        let registry = crate::testing::registry_with(&[], Vec::new());
        let variables = json!({"type": "object", "properties": {
            "firstName": {"type": "string"}, "link": {"type": "string", "format": "uri"}}});
        for template in [
            json!({"subject": "Hi {{ firstName }}", "variables": variables, "body": {"blocks": [
                {"type": "logo"},
                {"type": "paragraph", "content": [{"type": "text", "text": "{{ Dear }} "},
                    {"type": "variable", "name": "firstName", "fallback": "you"}]},
                {"type": "button", "label": "Open", "href": {"variable": "link"}}]}}),
            json!({"subject": "Hi", "variables": variables, "html": "<p>{{ firstName }}</p>", "text": "{{ link }}"}),
            json!({"subject": "Hi", "variables": variables, "html": "<p>{{ recipient.email }}</p>"}),
        ] {
            let template = template.as_object().unwrap();
            let parts = super::super::draft(&registry, template).unwrap();
            let values = Value::Object(super::super::samples::values(
                &template["variables"],
                &Default::default(),
            ));
            let brand = Brand::checked(Some("https://cdn.example.com/logo.png"), Some("#1a2b3c"));
            let recipient = Secret::new(super::super::samples::RECIPIENT.to_owned());
            let drawn = |subject: &str, html: &str, text: Option<&str>| {
                let mail = render(
                    Sources { subject, html, text },
                    Context {
                        tenant_name: "Example",
                        tenant_slug: "example",
                        tenant_brand: &brand,
                        tenant_app_url: "https://app.example.com/example",
                        recipient: &recipient,
                        variables: &values,
                    },
                    limits(),
                )
                .unwrap();
                (
                    mail.subject.expose().clone(),
                    mail.html.expose().clone(),
                    mail.text.map(|text| text.expose().clone()),
                )
            };
            // What the internal read answers (`read`): a body's sources, else the written ones.
            let sent = match template.get("body") {
                Some(body) => {
                    let made = super::super::body::compile(body, &template["variables"]).unwrap();
                    (made.html, Some(made.text))
                }
                None => (
                    template["html"].as_str().unwrap().to_owned(),
                    template.get("text").and_then(Value::as_str).map(str::to_owned),
                ),
            };
            let preview = drawn(&parts.subject, &parts.html, parts.text.as_deref());
            assert_eq!(
                preview,
                drawn(template["subject"].as_str().unwrap(), &sent.0, sent.1.as_deref())
            );
            assert!(!preview.1.is_empty());
        }
    }
}
