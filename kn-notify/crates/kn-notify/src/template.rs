//! Rendering of an already validated Core variant; no mail context enters Debug output.
use kn_config::Secret;
use kn_template::{Limits, Part};
use serde_json::{Value, json};

/// Sources returned by Core's authenticated, bounded, dispatch-time validated template read.
pub struct Sources<'a> {
    /// Subject template.
    pub subject: &'a str,
    /// HTML template.
    pub html: &'a str,
    /// Optional plain-text template.
    pub text: Option<&'a str>,
}

/// Caller-bounded variables plus reserved context read from Core/the validated recipient.
pub struct Context<'a> {
    /// Committed tenant display name; never fabricated from a slug.
    pub tenant_name: &'a str,
    /// Committed tenant slug.
    pub tenant_slug: &'a str,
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
        json!({"name":context.tenant_name,"slug":context.tenant_slug}),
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
        let variables = json!({});
        let context = || Context {
            tenant_name: "Acme",
            tenant_slug: "acme",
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
}
