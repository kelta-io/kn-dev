//! The `provides` contributor (kn-dev spec p4/07 C2; spec p4/03 C10): the ports a version serves.
//!
//! - **Plan.** Each provided port is a consent capability `{kind: "port", port, version,
//!   operations: [op…], runtime}`. The manifest's own rules (the namespace, `unique`, `portSelf`,
//!   `baseUrlRequired`) ran at fetch ([`crate::manifest`]); a requirer's check (C3) and a
//!   provider's `MODULE_PORT_IN_USE` (C5) are [`crate::plan::requires`] and
//!   [`crate::plan::in_use`]. Spec p4/03 C25's widening already lists a new provided operation.
//! - **Apply.** Nothing: the broker reads the installed version's manifest per call (C10), so no
//!   port table exists and nothing is cached (rule 3). The install is the registration.

use futures::future::BoxFuture;
use kn_db::TenantTx;
use kn_outbox::PendingReceipt;
use serde_json::{Value, json};

use super::{Contributor, Lifecycle, Planned, Target};

/// The manifest list it serves.
pub const LIST: &str = "provides";

/// The `provides` contributor.
#[derive(Clone, Copy, Debug)]
pub struct Provides;

/// The consent capability of one `provides` entry (C2): its operations in manifest order, and the
/// runtime they run on (an operation's own, `http` by default; a version's operations share one
/// runtime, since only the seed may declare `native`).
pub fn capability(entry: &Value) -> Option<Value> {
    let port = entry.get("port")?.as_str()?;
    let version = entry.get("version")?.as_u64()?;
    let operations = entry.get("operations").and_then(Value::as_array);
    let ops: Vec<&str> = operations
        .into_iter()
        .flatten()
        .filter_map(|o| o.get("op").and_then(Value::as_str))
        .collect();
    let runtime = operations
        .and_then(|o| o.first())
        .and_then(|o| o.get("runtime"))
        .and_then(Value::as_str)
        .unwrap_or("http");
    Some(json!({
        "kind": "port",
        "port": port,
        "version": version,
        "operations": ops,
        "runtime": runtime,
    }))
}

impl Contributor for Provides {
    fn list(&self) -> &'static str {
        LIST
    }

    fn plan(&self, manifest: &Value, _lifecycle: Lifecycle) -> Planned {
        Planned {
            capabilities: manifest
                .get(LIST)
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(capability)
                .collect(),
            ..Planned::default()
        }
    }

    fn apply<'a>(
        &'a self,
        _tx: &'a mut TenantTx<'_>,
        _target: Target<'a>,
        _lifecycle: Lifecycle,
    ) -> BoxFuture<'a, Result<Vec<PendingReceipt>, String>> {
        Box::pin(async { Ok(Vec::new()) })
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;
    use crate::contributors;

    fn manifest() -> Value {
        json!({
            "id": "acc-mail",
            "provides": [
                {"port": "acc-mail.send", "version": 2, "description": "Sends one templated mail.",
                 "operations": [{"op": "send"}, {"op": "status", "timeoutMs": 2000}]},
                {"port": "acc-mail.lists", "version": 1, "operations": [{"op": "sync", "runtime": "http"}]},
            ],
        })
    }

    #[test]
    fn each_provided_port_is_a_consent_capability() {
        for lifecycle in [Lifecycle::Install, Lifecycle::Upgrade, Lifecycle::Enable] {
            let planned = Provides.plan(&manifest(), lifecycle);
            assert!(planned.blockers.is_empty());
            assert!(planned.warnings.is_empty());
            assert_eq!(
                planned.capabilities,
                [
                    json!({"kind": "port", "port": "acc-mail.send", "version": 2,
                        "operations": ["send", "status"], "runtime": "http"}),
                    json!({"kind": "port", "port": "acc-mail.lists", "version": 1,
                        "operations": ["sync"], "runtime": "http"}),
                ]
            );
        }
        let native = json!({"provides": [{"port": "kn-notify.send", "version": 1,
            "operations": [{"op": "send", "runtime": "native"}]}]});
        assert_eq!(
            Provides.plan(&native, Lifecycle::Install).capabilities[0]["runtime"],
            "native"
        );
        assert!(Provides.plan(&json!({}), Lifecycle::Install).capabilities.is_empty());
    }

    #[test]
    fn provides_is_no_longer_unsupported() {
        assert!(contributors::unsupported(&manifest()).is_empty());
        assert!(!contributors::UNSUPPORTED.iter().any(|(list, _)| *list == LIST));
        assert!(contributors::contributors().iter().any(|c| c.list() == LIST));
    }

    #[test]
    fn the_plan_of_every_contributor_lists_the_ports() {
        let planned = contributors::plan(&contributors::contributors(), &manifest(), Lifecycle::Install);
        let ports: Vec<&str> = planned
            .capabilities
            .iter()
            .filter(|c| c["kind"] == "port")
            .filter_map(|c| c["port"].as_str())
            .collect();
        assert_eq!(ports, ["acc-mail.send", "acc-mail.lists"]);
    }
}
