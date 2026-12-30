//! The routes contributor (kn-dev spec p4/06 C5): a version's `module-routes.json` made the
//! install's rows of `tenant_module_route`.
//!
//! - **Plan.** The file is checked again with kn-routes' `check` (C4). Each `required` route's
//!   permission must resolve in the tenant's catalog or the package's own permission rows, else
//!   the blocker `PERMISSION_UNKNOWN` at its pointer into the file. Each route is a consent
//!   capability (Annex B), and a `public` route and an `API_ACCESS` route carry a disclosure; a
//!   route's `requestHeaders` are listed in it (kn-dev spec p5/14 C4). A route that declares
//!   `principal` says so, and its disclosure adds the module's own access (kn-dev spec p5/01 C23).
//! - **Apply.** Install and upgrade replace the install's rows with the version's derived routes
//!   (`kn_routes::module::compile`), then run `check_set` on the tenant's whole set in the same
//!   transaction. Uninstall deletes them. Enable, disable and a notice settle write nothing: the
//!   served set is the rows of `active` installs ([`crate::routes::served`]).

use futures::future::BoxFuture;
use kn_db::TenantTx;
use kn_outbox::PendingReceipt;
use kn_routes::module::{self, Access, ModuleRoute};
use serde_json::{Value, json};

use super::{Contributor, Lifecycle, PackageInput, Planned, Target};
use crate::installs::Finding;
use crate::package::{self, MODULE_ROUTES, TreeFile};

/// What an admin consents to with a `public` route.
pub const PUBLIC_DISCLOSURE: &str = "Anyone can call this route without signing in. The module answers it with \
     its own grants, and receives each caller's address and request headers.";

/// What an admin consents to with a route every API user may call.
pub const API_ACCESS_DISCLOSURE: &str =
    "Every user who can use the API can call this route. The module answers it with its own grants.";

/// What an admin consents to with an acting route (kn-dev spec p5/01 C3).
pub const ACTS_FOR_DISCLOSURE: &str = "This route acts for each signed-in caller: the module uses the caller's own \
     access, limited to the delegated grants above. It never gets more than the caller has.";

/// What a route that declares `principal` adds to its disclosure (kn-dev spec p5/01 C23; review
/// finding 3: portal users named).
pub const PRINCIPAL_DISCLOSURE: &str = "On this route the module also uses its own access (the grants above) while \
     it serves each signed-in caller, portal users included. The platform does not limit that access to the caller: \
     the module promises to use it only for its own records, scoped to the caller and the caller's node, and to act \
     on the caller's data with the caller's access.";

/// What an acting route that is an OAuth protected resource adds to its disclosure (kn-dev spec
/// p8/07 C1).
pub const OAUTH_RESOURCE_DISCLOSURE: &str = "People can connect agents to this route by signing in with OAuth, \
     without a token. Anyone can see that this workspace offers it.";

/// What a route opened below the root adds to its disclosure (kn-dev spec p9/06 R46).
pub const BELOW_ROOT_DISCLOSURE: &str =
    "This module serves its own data on this route to people bound below the root, scoped by the module.";

/// The permission every API caller holds.
const API_ACCESS: &str = "API_ACCESS";

/// The routes contributor.
#[derive(Clone, Copy, Debug)]
pub struct Routes;

/// The consent capability of one route (Annex B).
pub fn capability(module_id: &str, route: &ModuleRoute) -> Value {
    let mut entry = json!({
        "kind": "route",
        "key": route.key,
        "path": route.public_path(module_id),
        "methods": route.methods,
        "routeKind": route.kind,
        "auth": route.auth(),
        "permission": route.permission(),
    });
    let disclosure = match &route.access {
        // Kn-dev spec p5/01 C3: an acting route answers with the caller's access, not the module's.
        Access::Required { .. } if route.acts_for => {
            entry["actsFor"] = json!("caller");
            Some(ACTS_FOR_DISCLOSURE)
        }
        Access::Public => Some(PUBLIC_DISCLOSURE),
        Access::Required { permission } if permission == API_ACCESS => Some(API_ACCESS_DISCLOSURE),
        Access::Required { .. } => None,
    };
    // Kn-dev spec p5/01 C23: a principal route says so, and its disclosure adds the module's own
    // access and its promise.
    let disclosure = match disclosure {
        Some(disclosure) if route.principal => {
            entry["principal"] = json!(true);
            Some(format!("{disclosure} {PRINCIPAL_DISCLOSURE}"))
        }
        other => other.map(str::to_owned),
    };
    // Kn-dev spec p8/07 C1: a resource route says so, and its disclosure adds what that opens.
    let disclosure = match disclosure {
        Some(disclosure) if route.oauth_resource => {
            entry["oauthResource"] = json!(true);
            Some(format!("{disclosure} {OAUTH_RESOURCE_DISCLOSURE}"))
        }
        other => other,
    };
    // Kn-dev spec p9/06 R46: a route opened below the root says so (`tree`), and its disclosure
    // adds the module's promise.
    let disclosure = match route.tree {
        Some(tree @ (kn_routes::tree::Scope::Own | kn_routes::tree::Scope::Reach)) => {
            entry["tree"] = json!(tree);
            Some(match disclosure {
                Some(disclosure) => format!("{disclosure} {BELOW_ROOT_DISCLOSURE}"),
                None => BELOW_ROOT_DISCLOSURE.to_owned(),
            })
        }
        _ => disclosure,
    };
    if let Some(disclosure) = disclosure {
        entry["disclosure"] = json!(disclosure);
    }
    // Kn-dev spec p4/12 C19: the hosts a redirect answer may send the caller's browser to.
    if let Some(answer) = &route.answer {
        entry["answer"] = crate::routes::answer_json(answer);
    }
    // Kn-dev spec p5/14 C4: the caller's headers the module receives beside the allowlist.
    if !route.request_headers.is_empty() {
        entry["requestHeaders"] = json!(route.request_headers);
    }
    entry
}

fn at_file(finding: Finding) -> Finding {
    finding.with_meta(json!({"file": MODULE_ROUTES}))
}

impl Contributor for Routes {
    fn list(&self) -> &'static str {
        MODULE_ROUTES
    }

    fn plan(&self, _: &Value, _: Lifecycle) -> Planned {
        Planned::default()
    }

    fn apply<'a>(
        &'a self,
        tx: &'a mut TenantTx<'_>,
        target: Target<'a>,
        lifecycle: Lifecycle,
    ) -> BoxFuture<'a, Result<Vec<PendingReceipt>, String>> {
        Box::pin(async move {
            // Uninstall deletes the rows first, with the bindings. Enable and disable write
            // nothing: the served set follows the install's `status`.
            if lifecycle == Lifecycle::Uninstall {
                crate::routes::delete(tx, target.install_id)
                    .await
                    .map_err(|e| e.to_string())?;
            }
            Ok(Vec::new())
        })
    }

    fn plan_package(&self, input: &PackageInput<'_>) -> Planned {
        let mut out = Planned::default();
        let file = match package::module_routes(input.files) {
            Ok(Some(file)) => file,
            Ok(None) => return out,
            Err(problem) => {
                let mut meta = json!({"file": MODULE_ROUTES, "problem": problem.code()});
                if let Some(pointer) = problem.pointer() {
                    meta["pointer"] = json!(pointer);
                }
                if let Some(constraint) = problem.constraint() {
                    meta["constraint"] = json!(constraint);
                }
                out.blockers
                    .push(Finding::new("INVALID_PACKAGE", problem.detail()).with_meta(meta));
                return out;
            }
        };
        for (n, route) in file.routes.iter().enumerate() {
            if let Some(permission) = route.permission()
                && !input.permissions.contains(permission)
            {
                out.blockers.push(at_file(Finding::at(
                    "PERMISSION_UNKNOWN",
                    format!("No permission named {permission}"),
                    &format!("/routes/{n}/permission"),
                )));
            }
            out.capabilities.push(capability(input.module_id, route));
        }
        out
    }

    fn apply_package<'a>(
        &'a self,
        tx: &'a mut TenantTx<'_>,
        target: Target<'a>,
        files: &'a [TreeFile],
    ) -> BoxFuture<'a, Result<Vec<PendingReceipt>, String>> {
        Box::pin(async move {
            let file = package::module_routes(files)
                .map_err(|problem| problem.detail())?
                .unwrap_or_default();
            let routes = module::compile(target.module_id, &file);
            let answers = file
                .routes
                .iter()
                .filter_map(|route| Some((route.key.clone(), crate::routes::answer_json(route.answer.as_ref()?))))
                .collect();
            let request_headers = file
                .routes
                .iter()
                .filter(|route| !route.request_headers.is_empty())
                .map(|route| (route.key.clone(), route.request_headers.clone()))
                .collect();
            let principals = file
                .routes
                .iter()
                .filter(|route| route.principal)
                .map(|route| route.key.clone())
                .collect();
            let titles = file
                .routes
                .iter()
                .filter_map(|route| Some((route.key.clone(), route.title.clone()?)))
                .collect();
            crate::routes::replace(
                tx,
                target.install_id,
                target.module_id,
                &routes,
                &answers,
                &request_headers,
                &principals,
                &titles,
            )
            .await
            .map_err(|e| e.to_string())?;
            crate::routes::check_set(tx).await?;
            Ok(Vec::new())
        })
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;
    use crate::contributors;

    fn file(routes: Value) -> Vec<TreeFile> {
        vec![
            TreeFile {
                path: "package.json".into(),
                content: "{}".into(),
            },
            TreeFile {
                path: MODULE_ROUTES.into(),
                content: json!({"formatVersion": 1, "routes": routes}).to_string(),
            },
        ]
    }

    fn annex_a() -> Value {
        json!([
            {"key": "plans", "path": "/plans", "methods": ["GET"], "auth": "required", "permission": "API_ACCESS"},
            {"key": "checkout-sessions", "path": "/checkout-sessions", "methods": ["POST"], "auth": "required",
             "permission": "ACC_BILLING__CHECKOUT", "timeoutMs": 15000, "maxBodyBytes": 8192},
            {"key": "live", "path": "/live", "methods": ["GET"], "auth": "required", "permission": "API_ACCESS",
             "kind": "ws"},
            {"key": "stripe-webhook", "path": "/webhooks/stripe", "methods": ["POST"], "auth": "public",
             "maxBodyBytes": 524288},
        ])
    }

    fn permissions(names: &[&str]) -> BTreeSet<String> {
        names.iter().map(|n| (*n).to_owned()).collect()
    }

    fn planned(files: &[TreeFile], names: &[&str]) -> Planned {
        let permissions = permissions(names);
        contributors::plan_package(
            &contributors::contributors(),
            &PackageInput {
                module_id: "acc-billing",
                files,
                permissions: &permissions,
            },
        )
    }

    /// C5: a `required` route's permission resolves in the tenant's catalog or the package's own
    /// rows, else `PERMISSION_UNKNOWN` at its pointer into `module-routes.json`.
    #[test]
    fn unknown_permission_is_a_blocker() {
        let files = file(annex_a());
        let found = planned(&files, &["API_ACCESS"]);
        assert_eq!(found.blockers.len(), 1, "{:?}", found.blockers);
        let blocker = &found.blockers[0];
        assert_eq!(blocker.code, "PERMISSION_UNKNOWN");
        assert_eq!(blocker.pointer.as_deref(), Some("/routes/1/permission"));
        assert_eq!(blocker.meta, Some(json!({"file": "module-routes.json"})));
        // The package's own permission row resolves it; a public route names none.
        let found = planned(&files, &["API_ACCESS", "ACC_BILLING__CHECKOUT"]);
        assert!(found.blockers.is_empty(), "{:?}", found.blockers);
        // A stored file that no longer checks is a blocker at the file, with its pointer.
        let bad = file(json!([{"key": "x", "path": "/x", "methods": ["GET"], "auth": "required"}]));
        let found = planned(&bad, &["API_ACCESS"]);
        assert_eq!(found.blockers.len(), 1);
        assert_eq!(found.blockers[0].code, "INVALID_PACKAGE");
        let meta = found.blockers[0].meta.clone().unwrap();
        assert_eq!(meta["file"], "module-routes.json");
        assert_eq!(meta["problem"], "ROUTES");
        assert!(meta["pointer"].as_str().unwrap().starts_with("/routes/0"), "{meta}");
        assert!(found.capabilities.is_empty());
    }

    /// Kn-dev spec p8/07 C1: a resource route's capability says `oauthResource: true` and its
    /// disclosure adds the OAuth text; an acting route without the flag has neither.
    #[test]
    fn a_resource_route_discloses_oauth() {
        let route = |flag: bool| {
            let mut entry = json!({"key": "mcp", "path": "/", "methods": ["POST"], "auth": "required",
                "permission": "API_ACCESS", "kind": "sse", "actsFor": "caller"});
            if flag {
                entry["oauthResource"] = json!(true);
            }
            let file = kn_routes::module::check_value(&json!({"formatVersion": 1, "routes": [entry]})).unwrap();
            capability("kn-mcp", &file.routes[0])
        };
        let flagged = route(true);
        assert_eq!(flagged["oauthResource"], true);
        assert_eq!(
            flagged["disclosure"],
            format!("{ACTS_FOR_DISCLOSURE} {OAUTH_RESOURCE_DISCLOSURE}")
        );
        let plain = route(false);
        assert!(plain.get("oauthResource").is_none());
        assert_eq!(plain["disclosure"], ACTS_FOR_DISCLOSURE);
    }

    /// Kn-dev spec p9/06 R46: a route opened below the root lists its `tree` and adds the
    /// module's promise to its disclosure; a `root-only` route and one without `tree` do not.
    #[test]
    fn below_root_route_is_disclosed() {
        let route = |tree: Option<&str>| {
            let mut entry = json!({"key": "mine", "path": "/mine", "methods": ["GET"], "auth": "required",
                "permission": "ACC__USE", "actsFor": "caller"});
            if let Some(tree) = tree {
                entry["tree"] = json!(tree);
            }
            let file = kn_routes::module::check_value(&json!({"formatVersion": 1, "routes": [entry]})).unwrap();
            capability("acc-x", &file.routes[0])
        };
        for tree in ["self", "reach"] {
            let opened = route(Some(tree));
            assert_eq!(opened["tree"], tree);
            assert_eq!(
                opened["disclosure"],
                format!("{ACTS_FOR_DISCLOSURE} {BELOW_ROOT_DISCLOSURE}")
            );
        }
        for closed in [route(None), route(Some("root-only"))] {
            assert!(closed.get("tree").is_none());
            assert_eq!(closed["disclosure"], ACTS_FOR_DISCLOSURE);
        }
        // A route with no other disclosure carries this one alone.
        let file = kn_routes::module::check_value(&json!({"formatVersion": 1, "routes": [
            {"key": "mine", "path": "/mine", "methods": ["GET"], "auth": "required", "permission": "ACC__USE",
             "tree": "self"}]}))
        .unwrap();
        assert_eq!(
            capability("acc-x", &file.routes[0])["disclosure"],
            BELOW_ROOT_DISCLOSURE
        );
    }

    /// Kn-dev spec p5/01 C3: an acting route's capability says `actsFor: "caller"` and carries the
    /// acting disclosure in place of the `API_ACCESS` one.
    #[test]
    fn an_acting_route_discloses_that_it_acts_for_callers() {
        let files = file(json!([
            {"key": "mcp", "path": "/mcp", "methods": ["POST"], "auth": "required", "permission": "API_ACCESS",
             "actsFor": "caller"},
            {"key": "own", "path": "/own", "methods": ["GET"], "auth": "required", "permission": "API_ACCESS"},
        ]));
        let found = planned(&files, &["API_ACCESS"]);
        assert!(found.blockers.is_empty(), "{:?}", found.blockers);
        assert_eq!(found.capabilities[0]["actsFor"], "caller");
        assert_eq!(found.capabilities[0]["disclosure"], ACTS_FOR_DISCLOSURE);
        assert!(found.capabilities[1].get("actsFor").is_none());
        assert_eq!(found.capabilities[1]["disclosure"], API_ACCESS_DISCLOSURE);
    }

    /// Kn-dev spec p5/01 C23: a principal route says so, and its disclosure names the module's own
    /// access and portal users; an acting route without it does not.
    #[test]
    fn a_principal_route_discloses_the_modules_own_access() {
        let files = file(json!([
            {"key": "checkout", "path": "/checkout", "methods": ["POST"], "auth": "required",
             "permission": "API_ACCESS", "actsFor": "caller"},
            {"key": "pay", "path": "/pay", "methods": ["POST"], "auth": "required",
             "permission": "ACC__PAY", "actsFor": "caller", "principal": true},
        ]));
        let found = planned(&files, &["API_ACCESS", "ACC__PAY"]);
        assert!(found.blockers.is_empty(), "{:?}", found.blockers);
        assert!(found.capabilities[0].get("principal").is_none());
        assert_eq!(found.capabilities[0]["disclosure"], ACTS_FOR_DISCLOSURE);
        assert_eq!(found.capabilities[1]["principal"], true);
        assert_eq!(
            found.capabilities[1]["disclosure"],
            format!("{ACTS_FOR_DISCLOSURE} {PRINCIPAL_DISCLOSURE}")
        );
        assert!(PRINCIPAL_DISCLOSURE.contains("portal users"));
    }

    /// C5, Annex B: each route is a consent capability with its public path; a `public` route and
    /// an `API_ACCESS` route say what the admin consents to.
    #[test]
    fn consent_entries_and_disclosures() {
        let files = file(annex_a());
        let found = planned(&files, &["API_ACCESS", "ACC_BILLING__CHECKOUT"]);
        assert_eq!(
            found.capabilities,
            vec![
                json!({"kind": "route", "key": "plans", "path": "/modules/acc-billing/plans", "methods": ["GET"],
                    "routeKind": "http", "auth": "required", "permission": "API_ACCESS",
                    "disclosure": API_ACCESS_DISCLOSURE}),
                json!({"kind": "route", "key": "checkout-sessions", "path": "/modules/acc-billing/checkout-sessions",
                    "methods": ["POST"], "routeKind": "http", "auth": "required",
                    "permission": "ACC_BILLING__CHECKOUT"}),
                json!({"kind": "route", "key": "live", "path": "/modules/acc-billing/live", "methods": ["GET"],
                    "routeKind": "ws", "auth": "required", "permission": "API_ACCESS",
                    "disclosure": API_ACCESS_DISCLOSURE}),
                json!({"kind": "route", "key": "stripe-webhook", "path": "/modules/acc-billing/webhooks/stripe",
                    "methods": ["POST"], "routeKind": "http", "auth": "public", "permission": null,
                    "disclosure": PUBLIC_DISCLOSURE}),
            ]
        );
        assert_eq!(
            PUBLIC_DISCLOSURE,
            "Anyone can call this route without signing in. The module answers it with its own grants, and \
             receives each caller's address and request headers."
        );
        // The root path is the prefix itself.
        let root = file(json!([{"key": "root", "path": "/", "methods": ["GET"], "auth": "public"}]));
        assert_eq!(planned(&root, &[]).capabilities[0]["path"], "/modules/acc-billing");
        // A package without the file contributes nothing.
        assert_eq!(planned(&files[..1], &[]), Planned::default());
    }

    /// C5 (spec p4/03 C10, amended): the package's routes are no longer the blocker
    /// `MODULE_CAPABILITY_UNSUPPORTED`; the contributor serves `module-routes.json`, and the plan's
    /// package items leave the file to it.
    #[test]
    fn module_capability_unsupported_is_lifted_for_routes() {
        let built: Vec<&str> = contributors::contributors().iter().map(|c| c.list()).collect();
        assert!(built.contains(&"module-routes.json"));
        let files = file(annex_a());
        let found = planned(&files, &["API_ACCESS", "ACC_BILLING__CHECKOUT"]);
        assert!(found.blockers.iter().all(|b| b.code != "MODULE_CAPABILITY_UNSUPPORTED"));
        let types = crate::plan::core_types();
        let items = crate::plan::items(&files, "acc-billing", &types);
        assert!(
            items
                .blockers
                .iter()
                .all(|b| b.code != "MODULE_CAPABILITY_UNSUPPORTED" && b.code != "PACKAGE_TYPE_NOT_ALLOWED"),
            "{:?}",
            items.blockers
        );
        // The edge's routes file is never a module's: refused at fetch (C2), and a version stored
        // before that rule cannot install it.
        let edge = vec![TreeFile {
            path: "routes.json".into(),
            content: "{}".into(),
        }];
        let items = crate::plan::items(&edge, "acc-billing", &types);
        assert_eq!(items.blockers.len(), 1);
        assert_eq!(items.blockers[0].code, "PACKAGE_TYPE_NOT_ALLOWED");
    }
}
