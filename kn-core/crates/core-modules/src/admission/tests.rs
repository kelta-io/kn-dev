#![allow(clippy::unwrap_used)]

use serde_json::json;
use uuid::Uuid;

use super::*;
use crate::manifest::Tier;
use crate::store::{Origin, Partition};

const BASE: &str = "https://modules.example.com/example/api";

pub(crate) fn install(status: &str, base_url: Option<&str>) -> Install {
    Install {
        id: Uuid::now_v7(),
        module_id: "acc-example".to_owned(),
        tenant_version_id: Some(Uuid::now_v7()),
        registry_version_id: None,
        name: "Example".to_owned(),
        version: "1.0.0".to_owned(),
        source: "tenant".to_owned(),
        origin: "fetched".to_owned(),
        url: None,
        base_url: base_url.map(str::to_owned),
        enabled: status != "disabled",
        principal_id: Uuid::now_v7(),
        grants: json!({}),
        delegated_grants: None,
        delegation_profile_id: None,
        acknowledged_version: Some("1.0.0".to_owned()),
        last_error: None,
        notice_sequence: 1,
        delivered_sequence: 1,
        status: status.to_owned(),
        last_apply_id: None,
        settings: json!({"region": "us"}),
        setting_defaults: json!({"region": "eu", "batch.size": 50}),
    }
}

pub(crate) fn version(base_url: Option<&str>) -> Version {
    Version {
        id: Uuid::now_v7(),
        partition: Partition::Tenant,
        module_id: "acc-example".to_owned(),
        version: "1.0.0".to_owned(),
        tier: Tier::Tenant,
        origin: Origin::Fetched,
        url: None,
        base_url: base_url.map(str::to_owned),
        name: "Example".to_owned(),
        description: None,
        author: None,
        manifest: Some(json!({"id": "acc-example"})),
        manifest_sha256: "0".repeat(64),
        package_sha256: "0".repeat(64),
        ui_sha256: None,
        bytes: 0,
        files: Vec::new(),
        withdrawn: false,
        created_at: jiff::Timestamp::UNIX_EPOCH,
    }
}

fn open() -> Health {
    Health {
        state: "open".to_owned(),
        consecutive_failures: 5,
        opened_at: Some(1_000_000),
        retry_at: Some(31_000_000),
        open_seconds: Some(30),
        probe_id: Some(Uuid::now_v7()),
        last_failure: Some(json!({"code": "TIMEOUT", "at": "1970-01-01T00:00:01.000000Z"})),
    }
}

fn call(status: &str, health: Option<Health>, consented: Option<&str>, served: Option<&str>) -> InstallCall {
    let install = install(status, consented);
    let settings = module_settings::resolve(&install.setting_defaults, &install.settings);
    InstallCall {
        install,
        health,
        version: version(served),
        settings,
    }
}

/// Spec p4/04 C27: not active first, then the breaker, then the consented destination.
#[test]
fn order_of_refusals() {
    assert_eq!(admit(&call("active", None, Some(BASE), Some(BASE))), Ok(()));
    for status in ["pending", "failed", "disabled"] {
        // Every later check would refuse too: the first one answers.
        let refused = admit(&call(
            status,
            Some(open()),
            Some(BASE),
            Some("https://other.example.com"),
        ));
        assert_eq!(refused, Err(Refusal::NotActive), "{status}");
    }
    let refused = admit(&call(
        "active",
        Some(open()),
        Some(BASE),
        Some("https://other.example.com"),
    ));
    assert_eq!(
        refused,
        Err(Refusal::Degraded {
            retry_at: jiff::Timestamp::from_microsecond(31_000_000).ok()
        })
    );
    let refused = admit(&call("active", None, Some(BASE), Some("https://other.example.com")));
    assert_eq!(refused, Err(Refusal::NotConsented));
    assert_eq!(admit(&call("active", None, None, None)), Err(Refusal::NotConsented));
}

/// A closed breaker with failures still admits: only an open one refuses.
#[test]
fn a_closed_breaker_with_failures_admits() {
    let mut row = open();
    row.state = "closed".to_owned();
    row.consecutive_failures = 4;
    let call = call("active", Some(row), Some(BASE), Some(BASE));
    assert_eq!(admit(&call), Ok(()));
    assert!(call.had_failures(), "the success after it resets the row");
    assert!(!super::call_without_health().had_failures());
}

#[test]
fn the_call_carries_the_resolved_settings() {
    let call = call("active", None, Some(BASE), Some(BASE));
    assert_eq!(call.settings, json!({"region": "us", "batch.size": 50}));
    assert_eq!(call.manifest()["id"], json!("acc-example"));
}

/// Spec p4/04 C27: a lifecycle notice and a health probe never go through admission. The notice
/// handler and the monitor's probe build their requests themselves; this pins the kinds.
#[test]
fn notices_and_probes_skip_admission() {
    use crate::call::CallKind;
    let admitted = [
        CallKind::Action,
        CallKind::ScheduleRun,
        CallKind::EventDelivery,
        CallKind::Provides,
        CallKind::Route,
        CallKind::RouteSocket,
    ];
    for kind in CallKind::ALL {
        let skips = matches!(
            kind,
            CallKind::Health
                | CallKind::Installed
                | CallKind::Enabled
                | CallKind::Upgraded
                | CallKind::Disabled
                | CallKind::Uninstalled
        );
        assert_eq!(skips, !admitted.contains(&kind), "{kind:?}");
        assert_eq!(skips, !super::admitted(kind), "{kind:?}");
    }
}

#[test]
fn refusals_have_codes_and_causes() {
    assert_eq!(Refusal::NotActive.code(), "MODULE_NOT_ACTIVE");
    assert_eq!(Refusal::Degraded { retry_at: None }.code(), "MODULE_UNAVAILABLE");
    assert!(Refusal::NotConsented.cause().contains("consented"));
}
