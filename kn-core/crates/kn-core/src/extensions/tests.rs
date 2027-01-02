//! Unit tests of the module-binding runtime (kn-dev spec p4/11 §6). The cases that need a
//! database, a sandbox call or an install are `authz_it::module_installs::wasm`.

#![allow(clippy::unwrap_used)]

use std::time::{Duration, Instant};

use core_metadata::actor::{Actor, Amr, PlatformWriter};
use core_metadata::extensions::{ModuleRef, Refusal};
use core_metadata::history::ChangeSource;
use core_metadata::store::Record;
use core_modules::wasm_settings;
use core_wasm::{CallerKind, Level, Limits, LogLine, Requested, Settings, Share, caps};
use kn_db::TenantId;
use serde_json::{Value, json};
use uuid::Uuid;

use super::telemetry::{LogRate, Subject, backtrace, call_labels, emit_guest_lines, escaped};
use super::{input, reason, runs_bindings};

fn record(value: Value) -> Record {
    value.as_object().unwrap().clone()
}

/// C16, R13: every purpose and every source, each with its answer. A new purpose does not compile
/// in `PlatformWriter::runs_bindings` until it is classified, and fails here until it is listed.
#[test]
fn runs_bindings_classifies_every_purpose_and_source() {
    let tenant = TenantId::generate();
    let user = Actor::User {
        tenant_id: tenant,
        user_id: Uuid::now_v7(),
        via: None,
        credential: Default::default(),
    };
    let admin = Actor::PlatformAdmin {
        user_id: Uuid::now_v7(),
        home_tenant_id: tenant,
    };
    let guest = Actor::Guest { tenant_id: tenant };
    for actor in [&user, &admin, &guest] {
        for (source, runs) in [
            (ChangeSource::Api, true),
            (ChangeSource::Workflow, true),
            (ChangeSource::Approval, true),
            (ChangeSource::System, false),
            (ChangeSource::Import, false),
            (ChangeSource::Apply, false),
        ] {
            assert_eq!(runs_bindings(actor, source), runs, "{actor:?} {source:?}");
        }
    }
    let expected = [
        ("definitions", false),
        ("profile-grants", false),
        ("bootstrap", false),
        ("migrate", false),
        ("package-install", false),
        ("converter", false),
        ("ui-reset", false),
        ("approvals", true),
        ("module-host", false),
        ("native-module", false),
        ("connected-apps", false),
        ("oidc-discovery", false),
        ("federation", false),
        ("portal-signup", false),
        ("sandboxes", false),
        ("sandbox-provision", false),
        ("sandbox-limits", false),
        ("sandbox-lifecycle", false),
        ("api-tools", false),
        // Kn-dev spec p10/12: the model-call rows the llm.complete tool and the retention write.
        ("llm-calls", false),
        ("bulk-jobs", false),
        ("org-invitations", false),
        ("org-node-provision", false),
        ("org-node-purge", false),
        ("public-media-compensation", false),
        ("testing", false),
    ];
    let all = PlatformWriter::all();
    let labels: Vec<&str> = all.iter().map(|writer| writer.label()).collect();
    for label in &labels {
        assert!(
            expected.iter().any(|(name, _)| name == label),
            "{label} is not classified"
        );
    }
    for writer in all {
        let runs = expected.iter().find(|(name, _)| *name == writer.label()).unwrap().1;
        assert_eq!(writer.runs_bindings(), runs, "{}", writer.label());
        // An approval's outcome is written for its acting user, as `APPROVAL`.
        assert_eq!(
            runs_bindings(&Actor::Platform(writer), ChangeSource::Approval),
            runs,
            "{}",
            writer.label()
        );
        assert!(!runs_bindings(&Actor::Platform(writer), ChangeSource::System));
    }
}

/// C7: what a capability is given of a create, an update and a delete.
#[test]
fn input_snapshot() {
    let before = record(json!({"id": "r1", "name": "a", "note": null, "code": "x"}));
    let body = record(json!({"name": "b", "code": "x", "note": null}));
    // Create: every field set to a value counts.
    assert_eq!(input::changed_fields(None, &body), ["code", "name"]);
    // Update: only what differs from the stored record.
    assert_eq!(input::changed_fields(Some(&before), &body), ["name"]);
    let after = input::merged(Some(&before), &body);
    assert_eq!(after["name"], "b");
    assert_eq!(after["id"], "r1");
    // A principal that reads none of the collection sees the record's id only, and no change.
    assert_eq!(Value::Object(input::record_json(None, &after)), json!({"id": "r1"}));
    assert!(input::visible_changed(None, &["name".to_owned()]).is_empty());
    assert!(input::record_json(None, &body).is_empty(), "a create has no id yet");
    // A read's resource, flat: attributes, each to-one reference as its id, and the id.
    let flat = input::resource_json(&json!({
        "type": "things", "id": "r2", "attributes": {"name": "n"},
        "relationships": {"owner": {"data": {"type": "users", "id": "u1"}}, "parent": {"data": null}},
    }));
    assert_eq!(
        Value::Object(flat),
        json!({"name": "n", "owner": "u1", "parent": null, "id": "r2"})
    );
}

#[test]
fn the_caller_is_who_the_write_is_for() {
    let tenant = TenantId::generate();
    let id = Uuid::now_v7();
    let user = Actor::User {
        tenant_id: tenant,
        user_id: id,
        via: None,
        credential: Default::default(),
    };
    assert_eq!(input::caller(&user, Some(Amr::Oidc), Some(id)).kind, CallerKind::User);
    assert_eq!(
        input::caller(&user, Some(Amr::Service), Some(id)).kind,
        CallerKind::Service
    );
    let guest = input::caller(&Actor::Guest { tenant_id: tenant }, None, None);
    assert_eq!((guest.kind, guest.user_id), (CallerKind::Guest, None));
    let admin = Actor::PlatformAdmin {
        user_id: id,
        home_tenant_id: tenant,
    };
    assert_eq!(
        input::caller(&admin, Some(Amr::Oidc), None).kind,
        CallerKind::PlatformAdmin
    );
    // An approval's outcome carries the acting user.
    let approval = input::caller(&Actor::Platform(PlatformWriter::APPROVALS), None, Some(id));
    assert_eq!(
        (approval.kind, approval.user_id),
        (CallerKind::User, Some(id.to_string()))
    );
}

fn by() -> ModuleRef {
    ModuleRef {
        module: "acme-checks".into(),
        version: "1.2.0".into(),
        capability: "guard".into(),
    }
}

fn document(error: core_metadata::extensions::ModuleError) -> (u16, Vec<Value>) {
    let api = core_api::ApiError::from(core_metadata::WriteError::from(error));
    (api.status().as_u16(), api.errors())
}

/// C4–C6: the four answers. A delete refusal has no `source`; a hidden field's pointer is
/// `_record`.
#[test]
fn error_documents() {
    let hides = |field: &str| field == "secret";
    let refusal = |field: Option<&str>| Refusal {
        pointer: Some(core_metadata::extensions::pointer(field, &hides)),
        code: Some("TOO_LATE".into()),
        message: "The order is closed".into(),
    };
    let (status, errors) = document(by().rejected(vec![refusal(Some("status")), refusal(Some("secret"))], None));
    assert_eq!(status, 422);
    assert_eq!(errors.len(), 2);
    assert_eq!(errors[0]["code"], "MODULE_REJECTED");
    assert_eq!(errors[0]["status"], "422");
    assert_eq!(errors[0]["detail"], "The order is closed");
    assert_eq!(errors[0]["source"]["pointer"], "/data/attributes/status");
    assert_eq!(
        errors[0]["meta"],
        json!({"module": "acme-checks", "version": "1.2.0", "capability": "guard", "moduleCode": "TOO_LATE"})
    );
    assert_eq!(errors[1]["source"]["pointer"], "/data/attributes/_record");

    // A delete has no request document.
    let deleted = Refusal {
        pointer: None,
        code: None,
        message: "Kept".into(),
    };
    let (_, errors) = document(by().rejected(vec![deleted.clone()], None));
    assert!(errors[0].get("source").is_none(), "{}", errors[0]);
    assert!(errors[0]["meta"].get("moduleCode").is_none());

    let (status, errors) = document(by().conflict(deleted));
    assert_eq!((status, errors.len()), (409, 1));
    assert_eq!(errors[0]["code"], "MODULE_CONFLICT");

    let (status, errors) = document(by().failed("fuel"));
    assert_eq!(status, 422);
    assert_eq!(errors[0]["code"], "MODULE_FAILED");
    assert_eq!(errors[0]["detail"], "Module 'acme-checks' could not check this write");
    assert_eq!(errors[0]["meta"]["reason"], "fuel");
    assert!(errors[0].get("source").is_none());

    let (_, errors) = document(by().invalid_change("/data/attributes/note".into()));
    assert_eq!(errors[0]["meta"]["reason"], "invalid-change");
    assert_eq!(errors[0]["source"]["pointer"], "/data/attributes/note");

    let unavailable = core_api::ApiError::from(core_metadata::WriteError::from(by().unavailable("busy")));
    assert_eq!(unavailable.status().as_u16(), 503);
    assert_eq!(unavailable.errors()[0]["code"], "MODULE_UNAVAILABLE");
    assert_eq!(unavailable.errors()[0]["detail"], "Module 'acme-checks' is unavailable");
    assert_eq!(unavailable.errors()[0]["meta"]["reason"], "busy");
    // `Retry-After: <api.retry-after-seconds>` is the answer's.
    let ctx = core_api::error::Context {
        request_id: kn_service::RequestId::generate(),
        path: "/api/things".into(),
        links: kn_jsonapi::LinkBuilder::new("acme"),
        retry_after_secs: 7,
    };
    let response = ctx.error(unavailable);
    assert_eq!(response.headers().get("retry-after").unwrap(), "7");
    let response = ctx.error(core_metadata::WriteError::from(by().failed("trap")).into());
    assert!(response.headers().get("retry-after").is_none());
}

/// R8: a failure's answer is static. It has no place for the guest's trap text, exception text,
/// log or backtrace.
#[test]
fn no_guest_text_reaches_the_answer() {
    for reason in [
        "fuel",
        "memory",
        "stack",
        "trap",
        reason::INVALID_VERDICT,
        reason::INVALID_CHANGE,
        "input-too-large",
        "output-too-large",
        reason::CALL_LIMIT,
        reason::FORBIDDEN,
    ] {
        assert!(!reason::transient(reason), "{reason} repeats: 422");
        let (status, errors) = document(by().failed(reason));
        assert_eq!(status, 422);
        let text = Value::Array(errors).to_string();
        assert!(!text.contains("panic") && !text.contains("backtrace"), "{text}");
    }
    for reason in [reason::DEADLINE, "busy", reason::COMPILING, reason::UNAVAILABLE] {
        assert!(reason::transient(reason), "{reason} may pass on a retry: 503");
    }
    // `failed` and `unavailable` take a reason, never a text: their only inputs are the module's
    // id, version and capability key, which the install's manifest check bounds.
    let (_, errors) = document(by().failed("trap"));
    let members: Vec<&String> = errors[0].as_object().unwrap().keys().collect();
    assert!(
        members
            .iter()
            .all(|m| ["status", "code", "title", "detail", "meta"].contains(&m.as_str()))
    );
}

/// Limits: the effective value is the lowest of the setting, the module's request and the hard
/// cap; the write's budget left bounds the deadline.
#[test]
fn effective_limits_are_the_lowest() {
    let settings = Settings::default();
    let none = Requested::default();
    let limits = Limits::effective(&settings, &none, None);
    assert_eq!(limits.fuel, settings.fuel);
    assert_eq!(limits.memory_bytes, 64 << 20);
    assert_eq!(limits.deadline, Duration::from_millis(2000));
    let asked = Requested {
        fuel: Some(1_000_000),
        memory_mib: Some(16),
        timeout_ms: Some(500),
    };
    let limits = Limits::effective(&settings, &asked, Some(Duration::from_millis(120)));
    assert_eq!(limits.fuel, 1_000_000);
    assert_eq!(limits.memory_bytes, 16 << 20);
    assert_eq!(limits.deadline, Duration::from_millis(120), "the budget left");
    // A module may ask for less, never more; a setting past its cap is clamped.
    let greedy = Requested {
        fuel: Some(u64::MAX),
        memory_mib: Some(4096),
        timeout_ms: Some(60_000),
    };
    let raised = Settings {
        fuel: u64::MAX,
        memory_mib: 4096,
        deadline_ms: 60_000,
        ..settings
    };
    let limits = Limits::effective(&raised, &greedy, None);
    assert_eq!(limits.fuel, caps::FUEL);
    assert_eq!(limits.memory_bytes, usize::try_from(caps::MEMORY_MIB << 20).unwrap());
    assert_eq!(limits.deadline, Duration::from_millis(caps::DEADLINE_MS));
}

/// Limits: one tenant never holds the whole pool.
#[test]
fn tenant_concurrency_is_capped_by_the_pool() {
    let mut share = Share::of(Uuid::nil());
    share.max_concurrent = 1024;
    assert_eq!(share.concurrency(64), 48);
    assert_eq!(share.concurrency(1), 1);
    assert_eq!(share.concurrency(4), 3);
    share.max_concurrent = 8;
    assert_eq!(share.concurrency(64), 8);
}

/// Kn-dev spec p6/12 C21: each `wasm.render.*` key, its range, its default and its scopes are the
/// seeded definition's, and each schema minimum and maximum is its `core_wasm::caps::RENDER_*`.
#[test]
fn render_settings_match_their_caps() {
    let registry = core_settings::definitions::fallback_registry();
    for expected in core_documents::settings::DEFINITIONS {
        let definition = registry
            .definition(expected.key)
            .unwrap_or_else(|| panic!("{} is not defined", expected.key));
        assert_eq!(definition.schema["type"], "integer", "{}", expected.key);
        assert_eq!(
            definition.schema["minimum"],
            json!(expected.minimum),
            "{}",
            expected.key
        );
        assert_eq!(
            definition.schema["maximum"],
            json!(expected.maximum),
            "{}",
            expected.key
        );
        assert_eq!(definition.default, json!(expected.default), "{}", expected.key);
        let scopes: Vec<String> = definition
            .allowed_scopes
            .iter()
            .map(|scope| format!("{scope:?}").to_ascii_uppercase())
            .collect();
        assert_eq!(scopes, ["PLATFORM", "TIER"], "{}", expected.key);
        assert!(!definition.protected, "{}", expected.key);
    }
    let seeded = registry
        .definitions()
        .filter(|definition| definition.key.starts_with("wasm.render."))
        .count();
    assert_eq!(seeded, core_documents::settings::DEFINITIONS.len());
}

/// Limits: each key, its range, its default and its scopes are the seeded definition's, and each
/// schema maximum is its hard cap in `core_wasm::caps`.
#[test]
fn wasm_settings_definitions() {
    let registry = core_settings::definitions::fallback_registry();
    for expected in wasm_settings::DEFINITIONS {
        let definition = registry
            .definition(expected.key)
            .unwrap_or_else(|| panic!("{} is not defined", expected.key));
        assert_eq!(definition.schema["type"], "integer", "{}", expected.key);
        assert_eq!(
            definition.schema["minimum"],
            json!(expected.minimum),
            "{}",
            expected.key
        );
        assert_eq!(
            definition.schema["maximum"],
            json!(expected.maximum),
            "{}",
            expected.key
        );
        assert_eq!(definition.default, json!(expected.default), "{}", expected.key);
        let scopes: Vec<String> = definition
            .allowed_scopes
            .iter()
            .map(|scope| format!("{scope:?}").to_ascii_uppercase())
            .collect();
        assert_eq!(scopes, expected.scopes, "{}", expected.key);
        assert_eq!(
            format!("{:?}", definition.exposure).to_ascii_lowercase(),
            expected.exposure,
            "{}",
            expected.key
        );
        assert!(!definition.protected || expected.scopes.len() == 1, "{}", expected.key);
    }
    let seeded = registry
        .definitions()
        .filter(|definition| definition.key.starts_with("wasm.") && !definition.key.starts_with("wasm.render."))
        .count();
    assert_eq!(
        seeded,
        // The table's numbers, and the switch of the scripts.
        wasm_settings::DEFINITIONS.len() + 1,
        "a wasm.* definition the table lacks"
    );
    let switch = registry.definition(wasm_settings::SCRIPT_ENABLED).unwrap();
    assert_eq!(switch.default, json!(true));
    assert_eq!(switch.allowed_scopes.len(), 3);
    // Slice 01's setting, as this slice needs it: 4 MiB, P T N, protected.
    let component = registry.definition("modules.wasm.max-component-bytes").unwrap();
    assert_eq!(component.default, json!(4_194_304));
    assert!(component.protected);
    assert_eq!(component.allowed_scopes.len(), 3);
}

/// Observability: control characters become `\u{..}`, so a guest cannot forge a log line;
/// backtrace names are capped; a guest's line is emitted at `warn` at most.
#[test]
fn guest_logs_are_escaped_and_capped() {
    assert_eq!(
        escaped("ok\nlevel=error forged\r\t\u{1b}[0m\u{2028}", 200),
        "ok\\u{a}level=error forged\\u{d}\\u{9}\\u{1b}[0m\\u{2028}"
    );
    assert_eq!(escaped(&"x".repeat(500), 128).len(), 128);
    let frames: Vec<String> = (0..40).map(|n| format!("frame{n}\n{}", "y".repeat(300))).collect();
    let trace = backtrace(&frames);
    assert_eq!(trace.matches(" < ").count(), 19, "20 frames");
    assert!(!trace.contains('\n'));
    assert!(trace.split(" < ").all(|name| name.chars().count() <= 128 + 4));
    assert_eq!(super::telemetry::level_name(Level::Error), "error");
}

/// Observability: `wasm.log.max-lines-per-minute-per-tenant`.
#[test]
fn guest_log_rate_per_tenant() {
    let rate = LogRate::default();
    let (a, b) = (Uuid::now_v7(), Uuid::now_v7());
    let now = Instant::now();
    assert_eq!(rate.take(a, 4, 5, now), 4);
    assert_eq!(rate.take(a, 4, 5, now), 1, "the rest of the minute's lines");
    assert_eq!(rate.take(a, 4, 5, now), 0);
    assert_eq!(rate.take(b, 4, 5, now), 4, "another tenant has its own");
    assert_eq!(rate.take(a, 4, 5, now + Duration::from_secs(61)), 4, "a new minute");
    let lines = vec![
        LogLine {
            level: Level::Error,
            message: "one".into()
        };
        3
    ];
    let subject = Subject {
        tenant: Uuid::now_v7(),
        module: "m",
        capability: "c",
    };
    assert_eq!(
        emit_guest_lines(&rate, subject, &lines, 2, 100),
        1,
        "one line past the rate is dropped"
    );
}

/// Observability: no metric label carries a tenant, a module id or a record value.
#[test]
fn telemetry_carries_no_record_value_or_tenant_label() {
    let labels = call_labels("before-save", "reject");
    let keys: Vec<&str> = labels.iter().map(|label| label.key.as_str()).collect();
    assert_eq!(keys, ["kind", "outcome"]);
    // The span's attributes are named in one place; none is a value of the record, a problem's
    // message or a guest line.
    let source = include_str!("../extensions.rs");
    let span = &source[source.find("\"wasm.call\"").unwrap()..];
    let span = &span[..span.find(");").unwrap()];
    for forbidden in ["message", "detail", "before", "after", "record =", "settings"] {
        assert!(!span.contains(forbidden), "the wasm.call span names {forbidden}");
    }
    for attribute in [
        "kn.tenant_id",
        "kn.module.id",
        "kn.module.version",
        "kn.wasm.code.sha256",
        "kn.wasm.capability.kind",
        "kn.wasm.capability.key",
        "kn.collection",
        "kn.wasm.fuel_used",
        "kn.wasm.memory_peak",
        "kn.wasm.reads",
        "kn.wasm.outcome",
    ] {
        assert!(span.contains(attribute), "{attribute}");
    }
}

/// Rule 3: bindings are configuration. This runtime keeps none: it reads them from the
/// collection's definition each write, and the user-collection registry changes only in its
/// `ConfigChanged` handler. Its only caches are keyed by content digest (compiled code) or live
/// for one request.
#[test]
fn bindings_change_only_in_config_changed() {
    for (name, source) in [
        ("extensions.rs", include_str!("../extensions.rs")),
        ("code.rs", include_str!("code.rs")),
        ("reads.rs", include_str!("reads.rs")),
        ("input.rs", include_str!("input.rs")),
    ] {
        let code: String = source
            .lines()
            .filter(|line| !line.trim_start().starts_with("//"))
            .collect::<Vec<_>>()
            .join("\n");
        assert!(
            !code.contains("module_wasm_binding"),
            "{name} reads binding rows itself: bindings come from the collection's definition"
        );
        for held in [
            "Vec<ModuleBinding>>",
            "HashMap<String, ModuleBinding",
            "BTreeMap<String, ModuleBinding",
        ] {
            assert!(!code.contains(held), "{name} holds bindings in {held}");
        }
    }
    // The registry that holds them follows `tenant-modules`.
    let registry = include_str!("../../../core-storage/src/registry.rs");
    assert!(registry.contains("module_bindings::TENANT_MODULES"));
    let wiring = include_str!("../settings.rs");
    assert!(wiring.contains("core_model::module_bindings::TENANT_MODULES"));
}

mod code {
    use std::sync::Arc;

    use core_model::{BindingKind, BindingSpec, ModuleBinding};
    use core_wasm::{CacheLimits, Miss, Sandbox, StaticCaps};
    use kn_db::TenantId;
    use uuid::Uuid;

    use crate::extensions::code::testing::MemoryComponents;
    use crate::extensions::code::{Bundle, Code, CodeError};
    use crate::extensions::telemetry::Metrics;

    const PROBE: &[u8] = include_bytes!("../../../core-wasm/tests/probe.wasm");

    fn binding(path: &str, bytes: &[u8]) -> ModuleBinding {
        ModuleBinding {
            install: Uuid::now_v7(),
            principal: Uuid::now_v7(),
            module: "probe".into(),
            version: "1.0.0".into(),
            version_id: Uuid::now_v7(),
            kind: BindingKind::Hook,
            key: "allow".into(),
            every: false,
            component: "code".into(),
            path: path.into(),
            sha256: core_modules::sha256_hex(bytes),
            javascript: false,
            order: 1000,
            spec: BindingSpec {
                world: "kn:extension/write@1.0.0".into(),
                ..BindingSpec::default()
            },
        }
    }

    fn code() -> (Code, Arc<MemoryComponents>, Metrics) {
        let sandbox = Sandbox::start(&crate::testing::test_wasm_bootstrap()).unwrap();
        let source = Arc::new(MemoryComponents::default());
        let metrics = Metrics::new();
        (Code::new(sandbox, source.clone(), metrics.clone()), source, metrics)
    }

    fn bundle(tenant: TenantId) -> Bundle {
        Bundle {
            limits: core_wasm::js::BundleLimits::default(),
            share: core_wasm::Share::of(tenant.as_uuid()),
        }
    }

    /// Compilation: one compile per digest and process; the next asker finds it in the cache.
    #[tokio::test(flavor = "multi_thread")]
    async fn code_is_compiled_once_per_digest() {
        let (code, source, _) = code();
        source.put("wasm/probe.wasm", PROBE.to_vec());
        let tenant = TenantId::generate();
        let binding = binding("wasm/probe.wasm", PROBE);
        assert!(code.cached(&binding).is_none(), "startup compiles nothing up front");
        let limits = CacheLimits::default();
        let (first, second) = tokio::join!(
            code.ensure(tenant, &binding, limits, StaticCaps::default(), bundle(tenant)),
            code.ensure(tenant, &binding, limits, StaticCaps::default(), bundle(tenant)),
        );
        assert!(Arc::ptr_eq(&first.unwrap(), &second.unwrap()), "one compile, shared");
        assert_eq!(source.loads(), 1);
        assert!(code.cached(&binding).is_some());
        assert!(code.cached_bytes() > 0);
        // Another install of the same digest runs the same code.
        let mut other = binding.clone();
        other.install = Uuid::now_v7();
        code.ensure(
            TenantId::generate(),
            &other,
            limits,
            StaticCaps::default(),
            bundle(tenant),
        )
        .await
        .unwrap();
        assert_eq!(source.loads(), 1);
    }

    /// Compilation: stored bytes that fail their pinned digest are never run, and code that is
    /// gone is unavailable.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_stored_digest_mismatch_is_never_run() {
        let (code, source, _) = code();
        let tenant = TenantId::generate();
        let pinned = binding("wasm/probe.wasm", PROBE);
        let mut tampered = PROBE.to_vec();
        tampered.extend_from_slice(b"\0tampered");
        source.put("wasm/probe.wasm", tampered);
        let limits = CacheLimits::default();
        let refused = code
            .ensure(tenant, &pinned, limits, StaticCaps::default(), bundle(tenant))
            .await;
        assert_eq!(refused.unwrap_err(), Miss::Failed(CodeError::Digest));
        assert!(code.cached(&pinned).is_none());
        let gone = binding("wasm/gone.wasm", b"other bytes");
        let missing = code
            .ensure(tenant, &gone, limits, StaticCaps::default(), bundle(tenant))
            .await;
        assert!(matches!(missing, Err(Miss::Failed(CodeError::Unavailable(_)))));
        let mut bad_pin = pinned.clone();
        bad_pin.sha256 = "not-a-digest".into();
        let refused = code
            .ensure(tenant, &bad_pin, limits, StaticCaps::default(), bundle(tenant))
            .await;
        assert_eq!(refused.unwrap_err(), Miss::Failed(CodeError::Digest));
    }

    /// R14: every call is counted by its kind and outcome.
    #[test]
    fn every_call_is_counted_by_outcome() {
        let metrics = Metrics::new();
        for outcome in [
            "allow",
            "change",
            "reject",
            "conflict",
            "ignored",
            "fuel",
            "busy",
            "compiling",
        ] {
            metrics.call("before-save", outcome);
        }
        metrics.call("validate", "reject");
        let seen = metrics.seen();
        assert_eq!(seen.len(), 9);
        assert_eq!(seen[0], ("before-save", "allow".to_owned()));
        assert_eq!(seen[8], ("validate", "reject".to_owned()));
        // The runtime counts at every end of a call: no branch of a stage returns without it.
        let source = include_str!("../extensions.rs");
        for end in [
            "\"allow\"",
            "\"change\"",
            "\"reject\"",
            "\"conflict\"",
            "\"ignored\"",
            "failed.reason",
        ] {
            assert!(source.contains(&format!("count(kind, {end})")), "{end} is not counted");
        }
    }
}
