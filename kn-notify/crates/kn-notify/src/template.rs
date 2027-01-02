//! Rendering of an already validated Core variant. The function is core's
//! ([`core_metadata::message_templates::render`]), so the preview a template's author sees is made
//! as a send is (kn-dev spec p8/45 R36). Its packaged templates are tested here.
pub use core_metadata::message_templates::render::*;

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use kn_config::Secret;
    use kn_template::Limits;
    use serde_json::json;
    fn limits() -> Limits {
        Limits {
            fuel: 10_000,
            max_bytes: 16_384,
        }
    }

    /// The sources core answers for the packaged template `key`.
    fn packaged(key: &str) -> (String, Option<String>) {
        let row = crate::package::tests::template(key);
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
        // one button; without a brand there is no image and the button is a plain link.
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
            assert!(
                !html.contains("<img") && !html.contains("display:inline-block"),
                "{key}"
            );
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
    /// Spec p5/03 C17: the self-service reset and the verification mail are their own
    /// templates, branded as the other identity mail, and the link is never in a subject.
    #[test]
    fn recovery_and_verification_templates_render_the_brand() {
        let subject = |key: &str| {
            crate::package::tests::template(key)["subject"]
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
            let row = crate::package::tests::template(key);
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
            assert!(
                !html.contains("<img") && !html.contains("display:inline-block"),
                "{key}"
            );
        }
    }
}
