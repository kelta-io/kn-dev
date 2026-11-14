//! Contributors (kn-dev spec p4/03 C10): core code that turns one manifest list into tenant
//! state. Each is wired by hand in [`contributors`], an ordered list (rule 6), with a plan hook
//! (blockers, warnings, consent entries) and an apply hook that runs in the apply's transaction
//! for install, upgrade, enable, disable and uninstall.
//!
//! Spec p4/04's `actions` and `jobs` ([`actions`], [`jobs`]) are plan checks over the manifest
//! and the package's rows; their apply writes nothing, because the rows are the package's, so
//! the install API calls their `plan` functions beside this list. Until a list's contributor lands, [`unsupported`] makes the
//! list the blocker `MODULE_CAPABILITY_UNSUPPORTED` at its pointer, so an install never claims a
//! capability nothing runs. The slice that adds a contributor removes its list from
//! [`UNSUPPORTED`] in the same PR.
//!
//! A capability a version declares in its package, not its manifest, has the package hooks
//! ([`Contributor::plan_package`], [`Contributor::apply_package`]): they read the version's tree
//! files. The routes contributor ([`routes`], spec p4/06 C5) is the first: it serves
//! `module-routes.json`.
//!
//! Spec p4/07's `provides` contributor ([`provides`]) lists the ports in the consent and writes
//! nothing; packaged `message-templates` rows are checked by [`templates`] beside the list.
//!
//! Spec p4/05's subscriptions contributor ([`subscriptions`]) writes the install's subscription
//! rows; its plan checks, and those of a package's own `event-types` rows ([`event_types`]), read
//! the tenant's catalog and the consent, so the install API calls them beside this list too.
//!
//! Spec p4/11's wasm contributor ([`wasm`]) writes the install's `module_wasm_binding` rows and
//! bumps the definition version of every collection they bind; its plan checks read the tenant's
//! collections and the consent, so the install API calls them beside this list as well.

pub mod actions;
pub mod credentials;
pub mod event_types;
pub mod jobs;
pub mod permissions;
pub mod provides;
pub mod routes;
pub mod subscriptions;
pub mod templates;
pub mod ui;
pub mod wasm;

use std::collections::BTreeSet;

use futures::future::BoxFuture;
use kn_db::TenantTx;
use kn_outbox::PendingReceipt;
use serde_json::Value;

use crate::installs::Finding;
use crate::package::TreeFile;

/// When an apply hook runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lifecycle {
    /// A first install.
    Install,
    /// A move to another version.
    Upgrade,
    /// An admin enabled the install.
    Enable,
    /// An admin disabled it, or a notice failed it.
    Disable,
    /// The removal.
    Uninstall,
}

/// What a contributor's plan hook adds to the plan.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Planned {
    /// Blockers.
    pub blockers: Vec<Finding>,
    /// Warnings.
    pub warnings: Vec<Finding>,
    /// `consent.capabilities` entries.
    pub capabilities: Vec<Value>,
}

/// The install an apply hook writes for.
#[derive(Clone, Copy, Debug)]
pub struct Target<'a> {
    /// The install's id.
    pub install_id: uuid::Uuid,
    /// The module.
    pub module_id: &'a str,
    /// The version the install runs after the change.
    pub version: &'a str,
    /// Its manifest.
    pub manifest: &'a Value,
    /// Whether the install runs its bindings after the change (C21's `active` or `pending`).
    pub runs: bool,
}

/// What a package hook reads of the version a plan is for.
#[derive(Clone, Copy, Debug)]
pub struct PackageInput<'a> {
    /// The module.
    pub module_id: &'a str,
    /// The version's tree files.
    pub files: &'a [TreeFile],
    /// The permission names that resolve: the tenant's catalog with the package's own rows.
    pub permissions: &'a BTreeSet<String>,
}

/// A contributor: one manifest list made tenant state (C10).
pub trait Contributor: Send + Sync {
    /// The manifest list it serves (`hooks`, `actions`).
    fn list(&self) -> &'static str;

    /// The plan's blockers, warnings and consent entries for `manifest`.
    fn plan(&self, manifest: &Value, lifecycle: Lifecycle) -> Planned;

    /// Writes the install's state for `lifecycle` in the apply's or the change's transaction.
    fn apply<'a>(
        &'a self,
        tx: &'a mut TenantTx<'_>,
        target: Target<'a>,
        lifecycle: Lifecycle,
    ) -> BoxFuture<'a, Result<Vec<PendingReceipt>, String>>;

    /// The plan's blockers, warnings and consent entries for what the version's package declares
    /// (an install or an upgrade). Nothing, unless the contributor serves a package file.
    fn plan_package(&self, _input: &PackageInput<'_>) -> Planned {
        Planned::default()
    }

    /// Writes what the version's package declares, in the apply's transaction, for an install or
    /// an upgrade, after [`Contributor::apply`]. Nothing, unless the contributor serves a package
    /// file.
    fn apply_package<'a>(
        &'a self,
        _tx: &'a mut TenantTx<'_>,
        _target: Target<'a>,
        _files: &'a [TreeFile],
    ) -> BoxFuture<'a, Result<Vec<PendingReceipt>, String>> {
        Box::pin(async { Ok(Vec::new()) })
    }
}

/// The manifest lists no contributor serves yet, each with the slice that builds it.
pub const UNSUPPORTED: [(&str, &str); 0] = [];

/// The contributors, in the order their hooks run: the subscriptions contributor (spec p4/05 C4),
/// the `provides` contributor (spec p4/07 C2; its apply writes nothing), the wasm bindings (spec
/// p4/11: `hooks`, `validators` and their `wasmComponents`), then the routes contributor, which
/// comes after the wasm bindings (spec p4/06 C5).
pub fn contributors() -> Vec<Box<dyn Contributor>> {
    vec![
        Box::new(subscriptions::Subscriptions),
        Box::new(provides::Provides),
        Box::new(wasm::Wasm),
        Box::new(routes::Routes),
        Box::new(crate::entitlements::Entitlements),
    ]
}

/// A present manifest list without a contributor, as the blocker at its pointer.
pub fn unsupported(manifest: &Value) -> Vec<Finding> {
    UNSUPPORTED
        .iter()
        .filter(|(list, _)| match manifest.get(*list) {
            None | Some(Value::Null) => false,
            Some(Value::Array(items)) => !items.is_empty(),
            Some(_) => true,
        })
        .map(|(list, slice)| {
            Finding::at(
                "MODULE_CAPABILITY_UNSUPPORTED",
                format!("This platform does not run a module's {list} yet (slice {slice})"),
                &format!("/{list}"),
            )
        })
        .collect()
}

/// Every contributor's plan hook, in order.
pub fn plan(contributors: &[Box<dyn Contributor>], manifest: &Value, lifecycle: Lifecycle) -> Planned {
    let mut out = Planned::default();
    for contributor in contributors {
        let planned = contributor.plan(manifest, lifecycle);
        out.blockers.extend(planned.blockers);
        out.warnings.extend(planned.warnings);
        out.capabilities.extend(planned.capabilities);
    }
    out
}

/// Every contributor's package plan hook, in order.
pub fn plan_package(contributors: &[Box<dyn Contributor>], input: &PackageInput<'_>) -> Planned {
    let mut out = Planned::default();
    for contributor in contributors {
        let planned = contributor.plan_package(input);
        out.blockers.extend(planned.blockers);
        out.warnings.extend(planned.warnings);
        out.capabilities.extend(planned.capabilities);
    }
    out
}

/// Every contributor's package apply hook, in order; the first failure stops the rest.
///
/// # Errors
/// The first hook's refusal.
pub async fn apply_package(
    contributors: &[Box<dyn Contributor>],
    tx: &mut TenantTx<'_>,
    target: Target<'_>,
    files: &[TreeFile],
) -> Result<Vec<PendingReceipt>, String> {
    let mut pending = Vec::new();
    for contributor in contributors {
        pending.extend(contributor.apply_package(tx, target, files).await?);
    }
    Ok(pending)
}

/// Every contributor's apply hook, in order; the first failure stops the rest.
///
/// # Errors
/// The first hook's refusal.
pub async fn apply(
    contributors: &[Box<dyn Contributor>],
    tx: &mut TenantTx<'_>,
    target: Target<'_>,
    lifecycle: Lifecycle,
) -> Result<Vec<PendingReceipt>, String> {
    let mut pending = Vec::new();
    for contributor in contributors {
        pending.extend(contributor.apply(tx, target, lifecycle).await?);
    }
    Ok(pending)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn unsupported_lists_are_blockers_naming_the_list() {
        let manifest = json!({
            "subscriptions": [{"key": "orders"}],
            "provides": [],
            "ui": {"manifest": {"url": "https://modules.example.com/ui.json"}},
            "hooks": [{"key": "before"}],
            "validators": null,
            "egress": {"hosts": ["api.example.com:443"]},
            "credentials": [{"key": "relay", "type": "smtp-login"}],
        });
        let found = unsupported(&manifest);
        let pointers: Vec<&str> = found.iter().filter_map(|f| f.pointer.as_deref()).collect();
        // Kn-dev spec p4/05 lifted `subscriptions`, p4/07 `provides`, p4/08 `ui` (its
        // contributor's checks) and p4/11 `hooks`, `validators` and `wasmComponents`.
        assert_eq!(pointers, Vec::<&str>::new());
        assert!(found.iter().all(|f| f.code == "MODULE_CAPABILITY_UNSUPPORTED"));
    }

    #[test]
    fn egress_and_credentials_are_consent_items() {
        let manifest = json!({
            "egress": {"hosts": ["api.example.com:443"]},
            "credentials": [{"key": "relay", "type": "smtp-login"}],
            "requires": [{"port": "acc-mail.send", "version": 1}],
            "permissions": {"system": [], "objects": [], "fields": []},
        });
        assert!(unsupported(&manifest).is_empty());
        assert!(
            !UNSUPPORTED
                .iter()
                .any(|(list, _)| ["egress", "credentials", "requires"].contains(list))
        );
        // Kn-dev spec p4/04 lifted `actions` and `jobs`: their plan checks run beside the list.
        let served = json!({"actions": [{"key": "sync"}], "jobs": [{"key": "nightly"}]});
        assert!(unsupported(&served).is_empty());
    }

    struct Recorder(&'static str, std::sync::Arc<std::sync::Mutex<Vec<&'static str>>>);

    impl Contributor for Recorder {
        fn list(&self) -> &'static str {
            self.0
        }

        fn plan(&self, _: &Value, _: Lifecycle) -> Planned {
            self.1.lock().unwrap().push(self.0);
            Planned {
                warnings: vec![Finding::new("NOTE", self.0)],
                ..Planned::default()
            }
        }

        fn apply<'a>(
            &'a self,
            _: &'a mut TenantTx<'_>,
            _: Target<'a>,
            _: Lifecycle,
        ) -> BoxFuture<'a, Result<Vec<PendingReceipt>, String>> {
            Box::pin(async { Ok(Vec::new()) })
        }
    }

    #[test]
    fn contributors_run_in_order_for_each_operation() {
        let built: Vec<&str> = contributors().iter().map(|c| c.list()).collect();
        assert_eq!(
            built,
            [
                "subscriptions",
                "provides",
                "hooks",
                "module-routes.json",
                "permissions"
            ],
            "spec p4/05's subscriptions, p4/07's provides, p4/11's wasm bindings, p4/06's routes and \
             p4/13's entitlements writer contributors"
        );
        let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let list: Vec<Box<dyn Contributor>> = vec![
            Box::new(Recorder("hooks", seen.clone())),
            Box::new(Recorder("validators", seen.clone())),
        ];
        for lifecycle in [
            Lifecycle::Install,
            Lifecycle::Upgrade,
            Lifecycle::Enable,
            Lifecycle::Disable,
            Lifecycle::Uninstall,
        ] {
            let planned = plan(&list, &json!({}), lifecycle);
            let details: Vec<&str> = planned.warnings.iter().map(|w| w.detail.as_str()).collect();
            assert_eq!(details, ["hooks", "validators"]);
        }
        assert_eq!(seen.lock().unwrap().len(), 10);
    }
}
