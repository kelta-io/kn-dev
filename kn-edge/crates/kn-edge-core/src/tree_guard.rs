//! The org-tree guard (kn-dev spec p9/04 R11–R13; it replaced p9/02 R28's interim list).
//!
//! A credential bound to an assignment whose node is not the tenant's root (`nid != tid`) passes
//! the edge only where the contract tags the operation `reach`, `self` or `subtree-admin`
//! (`x-kn-tree`). The table is kn-protocol's `generated/tree-operations.json`, embedded through
//! this crate's link `tree-operations.json` (R10), so the edge and core read one file at one
//! commit. The guard runs after the credential and its binding are verified and before the route
//! check, on every edge-verified route; a `root-only` entry, or no entry at all, answers
//! `403 ORG_NODE_NOT_ENFORCED`. The entry must be of the matched route's owner (the registry's
//! own field): `/api/notify/…`, a `kn-notify` route, never takes one of core's entries. A module
//! whose module ships no operations in kn-protocol has no entry, so a non-root binding is refused
//! on its routes (R12). Root bindings are never refused.

use std::sync::LazyLock;

use kn_routes::tree::{Scope, TreeTable};
use kn_routes::{Base, Method};
use kn_service::assertion::Binding;
use uuid::Uuid;

/// The embedded table, parsed once. [`table`] is asked when the edge is built, so a table this
/// build cannot read refuses to start the process.
static TREE: LazyLock<Result<TreeTable, String>> =
    LazyLock::new(|| TreeTable::parse(include_str!("../tree-operations.json")).map_err(|e| e.to_string()));

/// The parsed table, or why it does not load.
pub fn table() -> Result<&'static TreeTable, String> {
    TREE.as_ref().map_err(Clone::clone)
}

/// Whether a credential bound to `binding` in `tenant` may make this request on a route of
/// `owner`: always at the root, else only where the table's entry admits a non-root binding.
/// For a module owner the table holds no entry for at all (an out-of-tree module), the matched
/// route's own `tree` from the registry decides (kn-dev spec p9/06 R45,
/// [`TreeTable::route_scope`]): only `self` passes, and a route without `tree` is refused.
/// `rest` is the segments after the base and the slug. A table that did not load admits nothing
/// below the root (the edge does not start without it).
pub fn admits(
    binding: Binding,
    tenant: Uuid,
    owner: &str,
    base: Base,
    method: Method,
    rest: &[&str],
    route_tree: Option<Scope>,
) -> bool {
    binding.is_root(tenant)
        || table().is_ok_and(|t| {
            t.route_scope(owner, base, method, rest, route_tree)
                .is_some_and(Scope::admits_non_root)
        })
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use serde_json::Value;

    use super::*;
    use crate::pipeline::{Decision, Phase};
    use crate::testing::{self, EdgeBuilder};

    fn non_root(tenant: Uuid) -> Binding {
        let binding = Binding {
            node: Uuid::now_v7(),
            assignment: Uuid::now_v7(),
        };
        assert!(!binding.is_root(tenant));
        binding
    }

    fn root(tenant: Uuid) -> Binding {
        Binding {
            node: tenant,
            assignment: Uuid::now_v7(),
        }
    }

    fn segments(path: &str) -> Vec<&str> {
        path.trim_start_matches('/').split('/').collect()
    }

    /// A concrete path for an entry's pattern: each `{name}` becomes a value no literal names.
    fn concrete(pattern: &str) -> String {
        pattern
            .split('/')
            .map(|s| if s.starts_with('{') { "x01" } else { s })
            .collect::<Vec<_>>()
            .join("/")
    }

    /// R11: the tag decides: `reach` and `self` admit a non-root binding, `root-only` refuses it;
    /// a root binding passes on both.
    #[test]
    fn admits_by_the_contract_tag() {
        let tenant = Uuid::now_v7();
        let bound = non_root(tenant);
        let admitted: &[(&str, Base, Method, &str)] = &[
            ("core", Base::Root, Method::Get, "/api/accounts"),
            ("core", Base::Root, Method::Post, "/api/accounts"),
            ("core", Base::Root, Method::Patch, "/api/accounts/0190"),
            ("core", Base::Root, Method::Get, "/api/me"),
            ("core", Base::Root, Method::Head, "/api/ui/manifest"),
            ("core", Base::Root, Method::Post, "/api/me/tokens"),
            // Spec p9/08 R10: the caller's own setting by key is `self`.
            ("core", Base::Root, Method::Get, "/api/me/settings/ui.theme.active"),
            ("kn-identity", Base::Issuer, Method::Delete, "/device-sessions/0190"),
            ("kn-notify", Base::Root, Method::Post, "/api/notify/push-devices"),
            // Spec p9/05: the read surfaces answer within the binding's reach.
            ("core", Base::Root, Method::Get, "/api/accounts/_aggregate"),
            ("core", Base::Root, Method::Get, "/api/_search"),
            ("core", Base::Root, Method::Get, "/ws/realtime"),
            // Spec p9/07 R29: a node admin writes marked keys' node values; core decides which.
            ("core", Base::Root, Method::Post, "/api/admin/setting-values"),
            ("core", Base::Root, Method::Get, "/api/setting-choices"),
        ];
        for (owner, base, method, path) in admitted {
            assert!(
                admits(bound, tenant, owner, *base, *method, &segments(path), None),
                "{owner} {method} {path}"
            );
        }
        let refused: &[(&str, Base, Method, &str)] = &[
            ("core", Base::Root, Method::Get, "/api/credentials"),
            // Spec p9/05 R13: a collection's history stays root-only.
            ("core", Base::Root, Method::Get, "/api/accounts/_history"),
            ("core", Base::Root, Method::Post, "/api/admin/users/u1/tokens"),
            ("kn-identity", Base::Issuer, Method::Post, "/claim-links"),
            ("kn-notify", Base::Root, Method::Post, "/api/notify/email-messages"),
        ];
        for (owner, base, method, path) in refused {
            let rest = segments(path);
            assert!(
                !admits(bound, tenant, owner, *base, *method, &rest, None),
                "{owner} {method} {path}"
            );
            assert!(
                admits(root(tenant), tenant, owner, *base, *method, &rest, None),
                "root: {path}"
            );
        }
    }

    /// R11: a path with no entry, an `OPTIONS` request and a `_` segment where a parameter stands
    /// are refused.
    #[test]
    fn unmatched_is_refused() {
        let tenant = Uuid::now_v7();
        let bound = non_root(tenant);
        let refused: &[(&str, Base, Method, &str)] = &[
            ("core", Base::Root, Method::Get, "/nothing/here"),
            ("core", Base::Root, Method::Put, "/api/accounts/0190"),
            ("core", Base::Root, Method::Get, "/api/_unknown"),
            ("core", Base::Root, Method::Get, "/api/accounts/0190/orgNode/x/y"),
            ("core", Base::Issuer, Method::Get, "/api/me"),
            ("core", Base::Root, Method::Options, "/api/me"),
            ("kn-identity", Base::Issuer, Method::Options, "/device-sessions"),
            ("kn-identity", Base::Issuer, Method::Get, "/device-sessions/_all"),
            ("kn-shell", Base::Root, Method::Get, "/api/me"),
        ];
        for (owner, base, method, path) in refused {
            assert!(
                !admits(bound, tenant, owner, *base, *method, &segments(path), None),
                "{owner} {method} {path}"
            );
        }
    }

    /// R11: an entry is asked only for the matched route's owner. kn-notify's `/api/notify/x`
    /// would match core's `GET /api/{collection}/{id}` (`reach`), but it is a kn-notify route.
    #[test]
    fn owner_limits_a_match() {
        let tenant = Uuid::now_v7();
        let bound = non_root(tenant);
        let rest = segments("/api/notify/x");
        assert_eq!(
            table().unwrap().scope_of("core", Base::Root, Method::Get, &rest),
            Some(Scope::Reach)
        );
        assert!(!admits(
            bound,
            tenant,
            "kn-notify",
            Base::Root,
            Method::Get,
            &rest,
            None
        ));
        let devices = segments("/api/notify/push-devices/x");
        assert!(admits(
            bound,
            tenant,
            "kn-notify",
            Base::Root,
            Method::Delete,
            &devices,
            None
        ));
        assert!(!admits(
            bound,
            tenant,
            "core",
            Base::Root,
            Method::Delete,
            &devices,
            None
        ));
    }

    /// R11: the realtime socket and module routes answer by their own entries.
    #[test]
    fn realtime_and_module_routes_follow_their_entries() {
        let tenant = Uuid::now_v7();
        let bound = non_root(tenant);
        let t = table().unwrap();
        let cases: &[(&str, &str)] = &[
            ("core", "/ws/realtime"),
            ("module:kn-files", "/modules/kn-files/attachments/x01"),
            ("module:kn-mcp", "/modules/kn-mcp"),
            ("module:kn-observability", "/modules/kn-observability/logs"),
        ];
        for (owner, path) in cases {
            let rest = segments(path);
            let scope = t.scope_of(owner, Base::Root, Method::Get, &rest).unwrap();
            assert_eq!(
                admits(bound, tenant, owner, Base::Root, Method::Get, &rest, None),
                scope.admits_non_root(),
                "{owner} {path}"
            );
        }
    }

    /// R11: core's routes are registry owner `core`, and the table's core entries are asked with it.
    #[test]
    fn core_routes_use_the_owner_core() {
        let file: kn_routes::RoutesFile =
            serde_json::from_str(include_str!("../../../../kn-core/metadata/system/routes.json")).unwrap();
        assert_eq!(file.owner, "core");
        let t = table().unwrap();
        assert!(t.entries().filter(|e| e.owner == "core").count() > 150);
        assert!(
            t.entries().all(|e| e.owner != "kn-core"),
            "the registry's name, never the service's"
        );
    }

    /// R12: a module with no operations in kn-protocol has no entry: every route of it is refused
    /// to a non-root binding.
    #[test]
    fn a_module_without_entries_is_refused() {
        let tenant = Uuid::now_v7();
        let bound = non_root(tenant);
        for (method, path) in [
            (Method::Get, "/modules/acc-x/plans"),
            (Method::Post, "/modules/acc-x/checkout-sessions"),
        ] {
            assert!(
                !admits(bound, tenant, "module:acc-x", Base::Root, method, &segments(path), None),
                "{path}"
            );
        }
    }

    /// R13: every route the former lists admitted (p9/02 R28's 17, p9/03 R34's five, p9/08 R10's
    /// one) is admitted by a `reach` or `self` entry, on a concrete path. An any-method entry is
    /// tried with `GET`, `POST` and `DELETE`: each the table holds is admitted, and one at least.
    #[test]
    fn every_former_entry_is_admitted() {
        let tenant = Uuid::now_v7();
        let bound = non_root(tenant);
        let t = table().unwrap();
        let any = [Method::Get, Method::Post, Method::Delete];
        let former: &[(&str, Base, &[Method], &str)] = &[
            ("core", Base::Root, &[Method::Get], "/api/me"),
            ("core", Base::Root, &[Method::Get], "/api/me/settings"),
            ("core", Base::Root, &[Method::Get], "/api/ui/manifest"),
            ("core", Base::Root, &[Method::Get], "/api/ui/messages"),
            ("core", Base::Root, &[Method::Get], "/api/ui/safe/manifest"),
            ("core", Base::Root, &[Method::Get], "/api/ui/safe/messages"),
            ("core", Base::Root, &[Method::Get], "/api/me/org-assignments"),
            ("kn-identity", Base::Issuer, &any, "/user-sign-outs"),
            ("kn-identity", Base::Issuer, &any, "/device-sessions"),
            ("kn-identity", Base::Issuer, &any, "/device-sessions/x01"),
            ("kn-identity", Base::Issuer, &any, "/mfa-factors"),
            ("kn-identity", Base::Issuer, &any, "/mfa-factors/x01"),
            ("kn-identity", Base::Issuer, &any, "/federated-identities"),
            ("kn-identity", Base::Issuer, &any, "/federated-identities/x01"),
            ("kn-identity", Base::Issuer, &any, "/app-consents"),
            ("kn-identity", Base::Issuer, &any, "/app-consents/x01"),
            ("kn-identity", Base::Issuer, &[Method::Post], "/device-approvals"),
            ("core", Base::Root, &[Method::Get], "/api/accounts"),
            ("core", Base::Root, &[Method::Post], "/api/accounts"),
            ("core", Base::Root, &[Method::Get], "/api/accounts/x01"),
            ("core", Base::Root, &[Method::Patch], "/api/accounts/x01"),
            ("core", Base::Root, &[Method::Delete], "/api/accounts/x01"),
            ("core", Base::Root, &[Method::Get], "/api/me/settings/x01"),
        ];
        assert_eq!(former.len(), 17 + 5 + 1);
        for (owner, base, methods, path) in former {
            let rest = segments(path);
            let held: Vec<_> = methods
                .iter()
                .filter(|m| t.scope_of(owner, *base, **m, &rest).is_some())
                .collect();
            assert!(!held.is_empty(), "{owner} {path}: no entry");
            for method in held {
                assert!(
                    admits(bound, tenant, owner, *base, *method, &rest, None),
                    "{owner} {method} {path}"
                );
            }
        }
    }

    /// R13: every `root-only` entry of the real table is refused off the root on a concrete path,
    /// and admitted at the root.
    #[test]
    fn every_root_only_entry_is_refused() {
        let tenant = Uuid::now_v7();
        let bound = non_root(tenant);
        let mut seen = 0;
        for entry in table()
            .unwrap()
            .entries()
            .filter(|e| e.tenant && e.tree.scope == Scope::RootOnly)
        {
            let path = concrete(&entry.pattern);
            let rest = segments(&path);
            assert!(
                !admits(bound, tenant, &entry.owner, entry.base, entry.method, &rest, None),
                "{} {} {path}",
                entry.owner,
                entry.method
            );
            assert!(admits(
                root(tenant),
                tenant,
                &entry.owner,
                entry.base,
                entry.method,
                &rest,
                None
            ));
            seen += 1;
        }
        // A floor, not a count: it only shows the filter is not empty. Each slice that opens
        // operations (p9/05–p9/07) lowers the number of `root-only` entries.
        assert!(seen > 100, "{seen}");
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

    /// R11 through the pipeline: a non-root token is `403 ORG_NODE_NOT_ENFORCED` on a module
    /// route, a collection's `_history` and a claim link (each `root-only` or without an entry),
    /// and is forwarded on `GET /api/me` (`self`), on a record route and on the realtime socket
    /// (`reach`, kn-dev spec p9/05) with its binding; the same request at the root passes.
    #[tokio::test]
    async fn the_pipeline_refuses_a_non_root_binding_by_tag() {
        let builder = EdgeBuilder::new();
        builder
            .core
            .set_module_routes(builder.tenant, Some(testing::module_routes()));
        let node = Uuid::now_v7();
        let assignment = builder.core.add_assignment(builder.user, node);
        let edge = builder.build_loaded().await;
        let bearer = format!("Bearer {}", builder.token_at(Binding { node, assignment }));
        let refused = [
            testing::head("GET", "/acme/modules/acc-x/plans", &[("authorization", &bearer)]),
            testing::head("GET", "/acme/api/users/_history", &[("authorization", &bearer)]),
            testing::head("GET", "/acme/api/credentials", &[("authorization", &bearer)]),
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
        let socket = testing::head(
            "GET",
            "/acme/ws/realtime",
            &[
                ("upgrade", "websocket"),
                ("connection", "Upgrade"),
                ("sec-websocket-version", "13"),
                ("sec-websocket-key", "dGhlIHNhbXBsZSBub25jZQ=="),
                ("authorization", &bearer),
            ],
        );
        assert!(matches!(edge.decide(&socket, Phase::Ready).await, Decision::Forward(_)));
        let me = testing::head("GET", "/acme/api/me", &[("authorization", &bearer)]);
        assert!(matches!(edge.decide(&me, Phase::Ready).await, Decision::Forward(_)));
        let records = testing::head("GET", "/acme/api/accounts/0190", &[("authorization", &bearer)]);
        assert!(matches!(
            edge.decide(&records, Phase::Ready).await,
            Decision::Forward(_)
        ));
        let users = testing::authorized(&builder, "GET", "/acme/api/users", &[]);
        assert!(matches!(edge.decide(&users, Phase::Ready).await, Decision::Forward(_)));
    }

    /// Kn-dev spec p9/10 R4: the domains collection is root-only. No `org-node-domains` or
    /// `org-node-domain-checks` operation admits a binding below the root. The checks are
    /// `readOnly` and declare no `PATCH` or `DELETE`: those reach the generic record entry, and
    /// core refuses them (read-only, `treeScope: root`).
    #[test]
    fn domains_are_not_on_the_allow_list() {
        let tenant = Uuid::now_v7();
        let bound = non_root(tenant);
        let every = [Method::Get, Method::Head, Method::Post, Method::Patch, Method::Delete];
        for (path, methods) in [
            ("/api/org-node-domains", &every[..]),
            ("/api/org-node-domains/0190", &every[..]),
            ("/api/org-node-domain-checks", &every[..3]),
            ("/api/org-node-domain-checks/0190", &every[..2]),
        ] {
            for &method in methods {
                assert!(
                    !admits(bound, tenant, "core", Base::Root, method, &segments(path), None),
                    "{method:?} {path}"
                );
            }
            // The root binding passes to the route check.
            assert!(admits(
                root(tenant),
                tenant,
                "core",
                Base::Root,
                Method::Get,
                &segments(path),
                None
            ));
        }
    }

    /// Kn-dev spec p9/06 R45: an out-of-tree module's route (no entry for its owner) is decided
    /// by its own `tree` from the registry: `self` passes below the root, `reach` and `root-only`
    /// do not; an in-tree module's own `tree` is never read.
    #[test]
    fn module_route_scope_from_the_registry() {
        let tenant = Uuid::now_v7();
        let bound = non_root(tenant);
        let rest = segments("/modules/acc-x/mine");
        let at = |tree| admits(bound, tenant, "module:acc-x", Base::Root, Method::Get, &rest, tree);
        assert!(at(Some(Scope::Own)));
        assert!(!at(Some(Scope::Reach)), "reach needs the owner in the table");
        assert!(!at(Some(Scope::RootOnly)));
        assert!(admits(
            root(tenant),
            tenant,
            "module:acc-x",
            Base::Root,
            Method::Get,
            &rest,
            Some(Scope::RootOnly)
        ));
        // An in-tree module: the table decides, whatever the route says.
        let entry = table()
            .unwrap()
            .entries()
            .find(|e| e.owner.starts_with("module:") && e.tenant && e.tree.scope == Scope::RootOnly)
            .cloned();
        if let Some(entry) = entry {
            let path = concrete(&entry.pattern);
            assert!(!admits(
                bound,
                tenant,
                &entry.owner,
                entry.base,
                entry.method,
                &segments(&path),
                Some(Scope::Own)
            ));
        }
    }

    /// Kn-dev spec p9/06 R45: an out-of-tree module's route without `tree` is refused below the
    /// root, through the pipeline (`403 ORG_NODE_NOT_ENFORCED`); its `self` route is forwarded.
    #[tokio::test]
    async fn no_tree_is_refused() {
        let tenant = Uuid::now_v7();
        assert!(!admits(
            non_root(tenant),
            tenant,
            "module:acc-x",
            Base::Root,
            Method::Get,
            &segments("/modules/acc-x/plans"),
            None
        ));
        let builder = EdgeBuilder::new();
        let file = kn_routes::module::check_value(&serde_json::json!({
            "formatVersion": 1,
            "routes": [
                {"key": "plans", "path": "/plans", "methods": ["GET"], "auth": "required", "permission": "API_ACCESS"},
                {"key": "mine", "path": "/mine", "methods": ["GET"], "auth": "required",
                 "permission": "API_ACCESS", "actsFor": "caller", "tree": "self"},
            ]
        }))
        .unwrap();
        let routes = serde_json::to_value(kn_routes::module::compile("acc-x", &file)).unwrap();
        builder.core.set_module_routes(builder.tenant, Some(routes));
        let node = Uuid::now_v7();
        let assignment = builder.core.add_assignment(builder.user, node);
        let edge = builder.build_loaded().await;
        let bearer = format!("Bearer {}", builder.token_at(Binding { node, assignment }));
        let plans = testing::head("GET", "/acme/modules/acc-x/plans", &[("authorization", &bearer)]);
        assert_eq!(
            reply_code(edge.decide(&plans, Phase::Ready).await),
            (403, "ORG_NODE_NOT_ENFORCED".to_owned())
        );
        let mine = testing::head("GET", "/acme/modules/acc-x/mine", &[("authorization", &bearer)]);
        assert!(matches!(edge.decide(&mine, Phase::Ready).await, Decision::Forward(_)));
    }
}
