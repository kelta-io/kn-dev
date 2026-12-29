//! The parts a channel renders from one template variant (kn-dev spec p10/13 R9-R12).
//!
//! `email` keeps the top-level `subject`, `html` and `text` of spec p2/07 and is rendered by
//! [`crate::template::render`]. Every other channel renders the part sources of the variant's
//! `channels.<channel>` object, one `kn-template` text render per part, under
//! `notify.channel.part.max-bytes` (the `sms` part under `notify.sms.max-chars` too). A title or a
//! route with a CR or LF is refused (R10); `text` and `body` may hold line breaks. `push` with no
//! `channels.push` falls back to the email `subject` (title) and `text` (body) as spec p8/02 R53
//! defines (R11); no other channel falls back, and a channel the variant has no parts for is
//! `SKIPPED` `NO_TEMPLATE_PART`.

use std::collections::BTreeMap;

use kn_template::Limits;
use serde_json::Value;

use super::{Channel, IN_APP, PUSH, SMS};
use crate::template::{self, PartContext};

/// The most characters of a rendered `sms` part when no setting says otherwise (R9).
pub const DEFAULT_SMS_MAX_CHARS: usize = 1600;

/// Part sources of one channel: part name to source, as authored.
pub type Sources = BTreeMap<String, String>;

/// Why a channel could not be rendered. The part name is safe to answer; no source or value is.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum Error {
    /// A part failed to render (`TEMPLATE_RENDER_FAILED`, `meta.part`).
    #[error("Part {part:?} of channel {channel:?} could not be rendered")]
    Part {
        /// The channel.
        channel: String,
        /// The part.
        part: String,
    },
    /// A title or route holds a line break, or the `sms` part is over its cap (R10, R9).
    #[error("Part {part:?} of channel {channel:?} is not allowed here")]
    Refused {
        /// The channel.
        channel: String,
        /// The part.
        part: String,
    },
}

/// The sources `channel` renders from `variant_channels` and the email parts (R9, R11): `None`
/// when the variant has no parts for it (`NO_TEMPLATE_PART`).
pub fn sources_of(
    channel: &Channel,
    variant_channels: Option<&Value>,
    email_subject: &str,
    email_text: Option<&str>,
) -> Option<Sources> {
    let own = variant_channels
        .and_then(|channels| channels.get(&channel.key))
        .and_then(Value::as_object);
    let mut found = Sources::new();
    if let Some(own) = own {
        for part in &channel.parts {
            if let Some(source) = own.get(part).and_then(Value::as_str) {
                found.insert(part.clone(), source.to_owned());
            }
        }
    } else if channel.key == PUSH {
        // R11: a template with no `channels.push` sends the subject and the text part.
        let text = email_text?;
        found.insert("title".into(), email_subject.to_owned());
        found.insert("body".into(), text.to_owned());
    }
    // Every part of the catalog row is required except `route` (R1) and `webPath` (kn-dev spec
    // p6/14 R14).
    let complete = channel
        .parts
        .iter()
        .all(|part| matches!(part.as_str(), "route" | WEB_PATH) || found.contains_key(part));
    (complete && !found.is_empty()).then_some(found)
}

/// The optional part of `push` that names where a tap goes in the tenant's own web app (kn-dev
/// spec p6/14 R14).
pub const WEB_PATH: &str = "webPath";

/// A rendered `webPath`, or `/` when it is missing, empty or no path of the app: a bad path never
/// stops a message.
pub fn web_path(rendered: Option<&str>) -> String {
    rendered
        .map(str::trim)
        .filter(|path| crate::push::web_push::is_path(path))
        .unwrap_or("/")
        .to_owned()
}

/// Renders `sources` for `channel`: part name to text.
pub fn render(
    channel: &str,
    sources: &Sources,
    context: &PartContext<'_>,
    limits: Limits,
    sms_max_chars: usize,
) -> Result<BTreeMap<String, String>, Error> {
    let mut out = BTreeMap::new();
    for (part, source) in sources {
        if part == WEB_PATH {
            let rendered = template::render_channel_part(source, context, limits).ok();
            out.insert(
                part.clone(),
                web_path(rendered.as_ref().map(|text| text.expose().as_str())),
            );
            continue;
        }
        let fail = || Error::Part {
            channel: channel.to_owned(),
            part: part.clone(),
        };
        let text = template::render_channel_part(source, context, limits).map_err(|_| fail())?;
        let text = text.expose().clone();
        let single_line = matches!(part.as_str(), "title" | "route");
        let refused = (single_line && text.contains(['\r', '\n']))
            || (channel == SMS && part == "text" && text.chars().count() > sms_max_chars);
        if refused {
            return Err(Error::Refused {
                channel: channel.to_owned(),
                part: part.clone(),
            });
        }
        out.insert(part.clone(), text);
    }
    Ok(out)
}

/// The path a push's browsers open: its rendered `webPath` part, else `/`.
pub fn web_path_of(parts: &BTreeMap<String, String>) -> String {
    web_path(parts.get(WEB_PATH).map(String::as_str))
}

/// Whether a channel has a route part to render (`in-app`'s optional one, R9).
pub fn has_route(channel: &str) -> bool {
    channel == IN_APP
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::super::{Addressing, Channel};
    use super::*;
    use crate::template::Brand;
    use serde_json::json;

    fn channel(key: &str, parts: &[&str]) -> Channel {
        Channel {
            key: key.into(),
            addressing: Addressing::User,
            parts: parts.iter().map(|p| (*p).to_owned()).collect(),
            quiet_hours: false,
            default_enabled: true,
        }
    }

    fn limits() -> Limits {
        Limits {
            fuel: 10_000,
            max_bytes: 4096,
        }
    }

    /// R11: push falls back to the email subject and text; no other channel does.
    #[test]
    fn push_falls_back_and_others_do_not() {
        let push = channel("push", &["title", "body"]);
        let sms = channel("sms", &["text"]);
        let found = sources_of(&push, None, "Hi", Some("Body")).unwrap();
        assert_eq!(found["title"], "Hi");
        assert_eq!(found["body"], "Body");
        assert!(sources_of(&push, None, "Hi", None).is_none());
        assert!(sources_of(&sms, None, "Hi", Some("Body")).is_none());
        // R9, R11: an explicit `channels.push` wins, and a missing required part is no template.
        let channels = json!({"push": {"title": "T", "body": "B"}, "sms": {}});
        assert_eq!(
            sources_of(&push, Some(&channels), "Hi", Some("x")).unwrap()["title"],
            "T"
        );
        assert!(sources_of(&sms, Some(&channels), "Hi", Some("x")).is_none());
    }

    /// Kn-dev spec p6/14 R14: a path of the app is kept; anything else opens the app's root, and
    /// the title and body still go.
    #[test]
    fn a_bad_web_path_becomes_root() {
        let push = channel("push", &["title", "body", "webPath"]);
        let brand = Brand::default();
        let variables = json!({"id": "42", "evil": "//evil.test", "none": ""});
        let context = PartContext {
            tenant_name: "Acme",
            tenant_slug: "acme",
            tenant_brand: &brand,
            tenant_app_url: "",
            variables: &variables,
        };
        let sent = |web_path: Option<&str>| {
            let mut own = json!({"title": "T", "body": "B"});
            if let Some(source) = web_path {
                own["webPath"] = json!(source);
            }
            let channels = json!({ "push": own });
            let sources = sources_of(&push, Some(&channels), "", None).unwrap();
            let parts = render("push", &sources, &context, limits(), 10).unwrap();
            assert_eq!(
                (parts["title"].as_str(), parts["body"].as_str()),
                ("T", "B")
            );
            web_path_of(&parts)
        };
        assert_eq!(sent(Some("/items/{{ id }}")), "/items/42");
        for bad in [
            None,
            Some(""),
            Some("{{ none }}"),
            Some("{{ evil }}"),
            Some("https://evil.test/"),
            Some("items/42"),
            Some("/items/../42"),
            Some("/items?id=42"),
            Some("/items#42"),
            Some("/a%2fb"),
            Some("/a\nb"),
            Some("{{ "),
        ] {
            assert_eq!(sent(bad), "/", "{bad:?}");
        }
    }

    /// R12: a channel with no logo uses the brand name only.
    #[test]
    fn sms_has_brand_name_and_no_logo() {
        let brand = Brand {
            logo_url: Some("https://example.com/logo.png".into()),
            primary_color: Some("#112233".into()),
            name: Some("Acme".into()),
        };
        let variables = json!({});
        let context = PartContext {
            tenant_name: "Acme Inc",
            tenant_slug: "acme",
            tenant_brand: &brand,
            tenant_app_url: "",
            variables: &variables,
        };
        let sources = Sources::from([(
            "text".to_owned(),
            "{{ tenant.brand.name }} {% if tenant.brand.logoUrl %}LOGO{% endif %}".to_owned(),
        )]);
        let rendered = render("sms", &sources, &context, limits(), 1600).unwrap();
        assert_eq!(rendered["text"].trim(), "Acme");
    }

    /// R10: a title with a line break is refused; a body may hold one; the sms cap holds.
    #[test]
    fn titles_are_one_line_and_sms_is_capped() {
        let brand = Brand::default();
        let variables = json!({"x": "a\nb"});
        let context = PartContext {
            tenant_name: "Acme",
            tenant_slug: "acme",
            tenant_brand: &brand,
            tenant_app_url: "",
            variables: &variables,
        };
        let title = Sources::from([
            ("title".to_owned(), "{{ x }}".to_owned()),
            ("body".to_owned(), "{{ x }}".to_owned()),
        ]);
        assert!(matches!(
            render("push", &title, &context, limits(), 10),
            Err(Error::Refused { .. })
        ));
        let body = Sources::from([("body".to_owned(), "{{ x }}".to_owned())]);
        assert_eq!(
            render("push", &body, &context, limits(), 10).unwrap()["body"],
            "a\nb"
        );
        let sms = Sources::from([("text".to_owned(), "0123456789ab".to_owned())]);
        assert!(matches!(
            render("sms", &sms, &context, limits(), 10),
            Err(Error::Refused { .. })
        ));
        // A syntax error is a part failure, naming the part and not its source.
        let bad = Sources::from([("text".to_owned(), "{{ ".to_owned())]);
        assert_eq!(
            render("chat", &bad, &context, limits(), 10),
            Err(Error::Part {
                channel: "chat".into(),
                part: "text".into()
            })
        );
    }
}
