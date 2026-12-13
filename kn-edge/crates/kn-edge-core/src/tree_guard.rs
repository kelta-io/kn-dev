//! The interim org-tree guard (kn-dev spec p9/02 R28, C12).
//!
//! Until slice 04 tags every operation with `x-kn-tree`, every service but core ignores a
//! credential's org node. So a credential bound to an assignment whose node is not the tenant's
//! root (`nid != tid`) passes the edge only on [`NON_ROOT_ROUTES`], routes that read or change
//! only the caller; on any other edge-verified route it answers `403 ORG_NODE_NOT_ENFORCED`,
//! after the credential and its binding are verified and before the route check. Root bindings
//! are never refused. Each later slice that scopes a surface widens the list in its PR, naming
//! itself on the entry.
//!
//! It is a mechanism, not configuration (CLAUDE.md rule 1): no tenant or operator wants it
//! different, and it ends with slice 04.

use kn_routes::{Base, Method};
use kn_service::assertion::Binding;
use uuid::Uuid;

/// One route a non-root binding may call.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Entry {
    /// The base the path starts at.
    pub base: Base,
    /// The one method, or `None` for every method.
    pub method: Option<Method>,
    /// The path after the base and the slug; a `*` segment matches exactly one segment.
    pub path: &'static str,
    /// The slice that added the entry (`p9/02`).
    pub slice: &'static str,
}

impl Entry {
    const fn get(path: &'static str, slice: &'static str) -> Self {
        Self {
            base: Base::Root,
            method: Some(Method::Get),
            path,
            slice,
        }
    }

    const fn issuer(method: Option<Method>, path: &'static str, slice: &'static str) -> Self {
        Self {
            base: Base::Issuer,
            method,
            path,
            slice,
        }
    }

    /// Whether a request of `method` to `rest` (the segments after the base and the slug) under
    /// `base` is this entry's.
    pub fn matches(&self, base: Base, method: Method, rest: &[&str]) -> bool {
        if self.base != base || self.method.is_some_and(|only| only != method) {
            return false;
        }
        let mut pattern = self.path.split('/').skip(1);
        let mut segments = rest.iter();
        loop {
            match (pattern.next(), segments.next()) {
                (None, None) => return true,
                (Some("*"), Some(segment)) if !segment.is_empty() => {}
                (Some(literal), Some(segment)) if literal == *segment => {}
                _ => return false,
            }
        }
    }
}

/// The routes a non-root binding may call (kn-dev spec p9/02 R28): the shell's boot loads and
/// their safe-mode forms, the caller's own assignments, and kn-identity's per-user routes.
pub const NON_ROOT_ROUTES: &[Entry] = &[
    Entry::get("/api/me", "p9/02"),
    Entry::get("/api/me/settings", "p9/02"),
    Entry::get("/api/me/settings/*", "p9/08"),
    Entry::get("/api/ui/manifest", "p9/02"),
    Entry::get("/api/ui/messages", "p9/02"),
    Entry::get("/api/ui/safe/manifest", "p9/02"),
    Entry::get("/api/ui/safe/messages", "p9/02"),
    Entry::get("/api/me/org-assignments", "p9/02"),
    Entry::issuer(None, "/user-sign-outs", "p9/02"),
    Entry::issuer(None, "/device-sessions", "p9/02"),
    Entry::issuer(None, "/device-sessions/*", "p9/02"),
    Entry::issuer(None, "/mfa-factors", "p9/02"),
    Entry::issuer(None, "/mfa-factors/*", "p9/02"),
    Entry::issuer(None, "/federated-identities", "p9/02"),
    Entry::issuer(None, "/federated-identities/*", "p9/02"),
    Entry::issuer(None, "/app-consents", "p9/02"),
    Entry::issuer(None, "/app-consents/*", "p9/02"),
    Entry::issuer(Some(Method::Post), "/device-approvals", "p9/02"),
];

/// Whether a credential bound to `binding` in `tenant` may make this request: always at the
/// root, else only on [`NON_ROOT_ROUTES`].
pub fn admits(binding: Binding, tenant: Uuid, base: Base, method: Method, rest: &[&str]) -> bool {
    binding.is_root(tenant) || NON_ROOT_ROUTES.iter().any(|entry| entry.matches(base, method, rest))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use serde_json::Value;

    use super::*;
    use crate::pipeline::{Decision, Phase};
    use crate::testing::{self, EdgeBuilder};

    /// Each entry, by name, with the slice that added it: a change to the list changes this test.
    #[test]
    fn every_entry_names_its_slice() {
        let named: Vec<(Base, Option<Method>, &str, &str)> = NON_ROOT_ROUTES
            .iter()
            .map(|entry| (entry.base, entry.method, entry.path, entry.slice))
            .collect();
        let get = Some(Method::Get);
        assert_eq!(
            named,
            [
                (Base::Root, get, "/api/me", "p9/02"),
                (Base::Root, get, "/api/me/settings", "p9/02"),
                (Base::Root, get, "/api/me/settings/*", "p9/08"),
                (Base::Root, get, "/api/ui/manifest", "p9/02"),
                (Base::Root, get, "/api/ui/messages", "p9/02"),
                (Base::Root, get, "/api/ui/safe/manifest", "p9/02"),
                (Base::Root, get, "/api/ui/safe/messages", "p9/02"),
                (Base::Root, get, "/api/me/org-assignments", "p9/02"),
                (Base::Issuer, None, "/user-sign-outs", "p9/02"),
                (Base::Issuer, None, "/device-sessions", "p9/02"),
                (Base::Issuer, None, "/device-sessions/*", "p9/02"),
                (Base::Issuer, None, "/mfa-factors", "p9/02"),
                (Base::Issuer, None, "/mfa-factors/*", "p9/02"),
                (Base::Issuer, None, "/federated-identities", "p9/02"),
                (Base::Issuer, None, "/federated-identities/*", "p9/02"),
                (Base::Issuer, None, "/app-consents", "p9/02"),
                (Base::Issuer, None, "/app-consents/*", "p9/02"),
                (Base::Issuer, Some(Method::Post), "/device-approvals", "p9/02"),
            ]
        );
        for entry in NON_ROOT_ROUTES {
            let (phase, slice) = entry.slice.split_once('/').unwrap();
            assert!(
                phase.strip_prefix('p').is_some_and(|n| n.parse::<u8>().is_ok()) && slice.parse::<u8>().is_ok(),
                "{entry:?} names no slice"
            );
        }
    }

    /// Kn-dev spec p9/08 R10: a non-root binding reads one of its own settings by key, and
    /// nothing else under it.
    #[test]
    fn me_settings_key_is_on_the_allow_list() {
        let tenant = Uuid::now_v7();
        let bound = non_root(tenant);
        assert!(admits(
            bound,
            tenant,
            Base::Root,
            Method::Get,
            &["api", "me", "settings", "ui.brand.name"]
        ));
        assert!(!admits(
            bound,
            tenant,
            Base::Root,
            Method::Patch,
            &["api", "me", "settings", "ui.brand.name"]
        ));
        assert!(!admits(
            bound,
            tenant,
            Base::Root,
            Method::Get,
            &["api", "me", "settings", "a", "b"]
        ));
    }

    /// Kn-dev spec p9/08 R6: a non-root binding writes and reads no stored setting value (node
    /// values are written from a root binding only, until slice 07).
    #[test]
    fn setting_values_are_not_on_the_allow_list() {
        let tenant = Uuid::now_v7();
        let bound = non_root(tenant);
        for (method, rest) in [
            (Method::Get, &["api", "admin", "setting-values"][..]),
            (Method::Post, &["api", "admin", "setting-values"][..]),
            (Method::Patch, &["api", "admin", "setting-values", "x"][..]),
            (Method::Delete, &["api", "admin", "setting-values", "x"][..]),
            (Method::Get, &["api", "admin", "settings", "ui.brand.name"][..]),
            (Method::Post, &["api", "me", "setting-values"][..]),
        ] {
            assert!(!admits(bound, tenant, Base::Root, method, rest), "{method:?} {rest:?}");
        }
    }

    fn non_root(tenant: Uuid) -> Binding {
        let binding = Binding {
            node: Uuid::now_v7(),
            assignment: Uuid::now_v7(),
        };
        assert!(!binding.is_root(tenant));
        binding
    }

    /// R28: the realtime socket, module routes, kn-identity's admin routes and every other API
    /// path refuse a non-root binding; the list's own routes admit it, by method; a root binding
    /// passes everywhere.
    #[test]
    fn refuses_realtime_and_module_routes() {
        let tenant = Uuid::now_v7();
        let bound = non_root(tenant);
        let root = Binding {
            node: tenant,
            assignment: Uuid::now_v7(),
        };
        let refused: &[(Base, Method, &[&str])] = &[
            (Base::Root, Method::Get, &["ws", "realtime"]),
            (Base::Root, Method::Get, &["modules", "acc-x", "plans"]),
            (Base::Root, Method::Post, &["modules", "acc-x", "checkout-sessions"]),
            (Base::Issuer, Method::Post, &["claim-links"]),
            (Base::Issuer, Method::Post, &["user-invitations"]),
            (Base::Issuer, Method::Post, &["admin-password-resets"]),
            (Base::Issuer, Method::Post, &["account-unlocks"]),
            (Base::Issuer, Method::Get, &["device-approvals"]),
            (Base::Root, Method::Get, &["api", "users"]),
            (Base::Root, Method::Get, &["api", "me", "tokens"]),
            (Base::Root, Method::Post, &["api", "me", "tokens"]),
            (Base::Root, Method::Patch, &["api", "me"]),
            (Base::Root, Method::Post, &["api", "ui", "safe", "entries"]),
            (Base::Issuer, Method::Get, &["api", "me"]),
            (Base::Root, Method::Get, &["device-sessions"]),
            (Base::Issuer, Method::Get, &["device-sessions", "a", "b"]),
            (Base::Issuer, Method::Get, &["device-sessions", ""]),
        ];
        for (base, method, rest) in refused {
            assert!(
                !admits(bound, tenant, *base, *method, rest),
                "{base:?} {method:?} {rest:?}"
            );
            assert!(admits(root, tenant, *base, *method, rest), "root: {rest:?}");
        }
        let admitted: &[(Base, Method, &[&str])] = &[
            (Base::Root, Method::Get, &["api", "me"]),
            (Base::Root, Method::Get, &["api", "me", "settings"]),
            (Base::Root, Method::Get, &["api", "ui", "manifest"]),
            (Base::Root, Method::Get, &["api", "ui", "safe", "messages"]),
            (Base::Root, Method::Get, &["api", "me", "org-assignments"]),
            (Base::Issuer, Method::Post, &["user-sign-outs"]),
            (Base::Issuer, Method::Delete, &["device-sessions", "0190"]),
            (Base::Issuer, Method::Delete, &["mfa-factors", "f"]),
            (Base::Issuer, Method::Get, &["app-consents", "c"]),
            (Base::Issuer, Method::Post, &["device-approvals"]),
        ];
        for (base, method, rest) in admitted {
            assert!(
                admits(bound, tenant, *base, *method, rest),
                "{base:?} {method:?} {rest:?}"
            );
        }
    }

    fn reply_code(decision: Decision) -> (u16, String) {
        let Decision::Reply(reply) = decision else {
            panic!("forwarded");
        };
        let body: Value = serde_json::from_slice(&reply.body).unwrap();
        (
            reply.status.as_u16(),
            body["errors"][0]["code"].as_str().unwrap_or_default().to_owned(),
        )
    }

    /// R28 through the pipeline: a non-root token is `403 ORG_NODE_NOT_ENFORCED` on the realtime
    /// socket, a module route and a claim link, and is forwarded on `GET /api/me` with its
    /// binding; the same request at the root passes.
    #[tokio::test]
    async fn the_pipeline_refuses_a_non_root_binding_off_the_list() {
        let builder = EdgeBuilder::new();
        builder
            .core
            .set_module_routes(builder.tenant, Some(testing::module_routes()));
        let node = Uuid::now_v7();
        let assignment = builder.core.add_assignment(builder.user, node);
        let edge = builder.build_loaded().await;
        let bearer = format!("Bearer {}", builder.token_at(Binding { node, assignment }));
        let refused = [
            testing::head(
                "GET",
                "/acme/ws/realtime",
                &[
                    ("upgrade", "websocket"),
                    ("connection", "Upgrade"),
                    ("sec-websocket-version", "13"),
                    ("sec-websocket-key", "dGhlIHNhbXBsZSBub25jZQ=="),
                    ("authorization", &bearer),
                ],
            ),
            testing::head("GET", "/acme/modules/acc-x/plans", &[("authorization", &bearer)]),
            testing::head("GET", "/acme/api/users", &[("authorization", &bearer)]),
            testing::head(
                "POST",
                "/acme/claim-links",
                &[("authorization", &bearer), ("host", "auth.example.test")],
            ),
        ];
        for head in refused {
            assert_eq!(
                reply_code(edge.decide(&head, Phase::Ready).await),
                (403, "ORG_NODE_NOT_ENFORCED".to_owned()),
                "{head:?}"
            );
        }
        let me = testing::head("GET", "/acme/api/me", &[("authorization", &bearer)]);
        assert!(matches!(edge.decide(&me, Phase::Ready).await, Decision::Forward(_)));
        let users = testing::authorized(&builder, "GET", "/acme/api/users", &[]);
        assert!(matches!(edge.decide(&users, Phase::Ready).await, Decision::Forward(_)));
    }
}
