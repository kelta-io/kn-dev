//! The JavaScript engine on the host (spec p4/11 §6, the `core_wasm::engine::tests` rows): the
//! vendored engine, a bundle's compile and its calls. The bundle is the engine's own stub
//! fixture (kn-protocol `wit/vectors/stub.js`).

#![allow(clippy::unwrap_used)]

use std::sync::{Arc, OnceLock};

use super::*;
use crate::check::WORLDS;
use crate::tests::{call, shared, tenant};
use crate::{Call, Report, Settings};

const STUB: &str = include_str!("../../wit/vectors/stub.js");

fn share() -> Share {
    Share {
        slot_wait_ms: 5000,
        ..Share::of(tenant(77))
    }
}

async fn bundle(source: &str) -> Result<Arc<Compiled>, CompileError> {
    let (sandbox, _) = shared();
    sandbox
        .compile_bundle(
            source.as_bytes(),
            &sha256(source.as_bytes()),
            WORLDS[0],
            BundleLimits::default(),
            share(),
        )
        .await
}

async fn stub() -> Arc<Compiled> {
    static STUB_CODE: OnceLock<tokio::sync::OnceCell<Arc<Compiled>>> = OnceLock::new();
    STUB_CODE
        .get_or_init(tokio::sync::OnceCell::new)
        .get_or_init(|| async { bundle(STUB).await.unwrap() })
        .await
        .clone()
}

fn named(name: &str, code: &str) -> Call {
    let mut call = call("guard", "{}");
    call.write.after = Some(format!(r#"{{"id":"1","name":"{name}","code":"{code}"}}"#));
    call
}

async fn run(code: &Arc<Compiled>, call: Call) -> Report {
    let (sandbox, _) = shared();
    sandbox.run(code, call).await
}

fn message(report: &Report) -> String {
    match &report.outcome {
        Ok(Verdict::Reject(problems)) => problems[0].message.clone(),
        other => panic!("no rejection: {other:?}"),
    }
}

#[test]
fn the_vendored_engine_matches_its_digest() {
    let digest = check_engine().unwrap();
    assert_eq!(hex(&digest), engine_sha256());
    assert_eq!(engine_sha256().len(), 64);
    // The engine is a guest like any other: it passes the component check's structure, imports
    // and pool maxima (its world is `js-engine`, which no module may declare).
    let refused = crate::check(ENGINE, &Declared::component(WORLDS[0])).unwrap_err();
    assert_eq!(refused.code, Code::WorldMismatch, "{}", refused.detail);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_bundle_runs_on_the_vendored_engine() {
    let code = stub().await;
    assert_eq!(run(&code, named("allow", "")).await.outcome, Ok(Verdict::Allow));
    let report = run(&code, named("change", "")).await;
    let Ok(Verdict::Change(fields)) = &report.outcome else {
        panic!("{:?}", report.outcome);
    };
    assert_eq!(fields["note"], "set by the stub");
    let report = run(&code, named("reject", "")).await;
    let Ok(Verdict::Reject(problems)) = &report.outcome else {
        panic!("{:?}", report.outcome);
    };
    assert_eq!(problems[0].field.as_deref(), Some("name"));
    assert_eq!(problems[0].code.as_deref(), Some("STUB_REJECTED"));
    assert!(matches!(
        run(&code, named("conflict", "")).await.outcome,
        Ok(Verdict::Conflict(_))
    ));
    // The validator, and a delete hook.
    let mut validate = named("x", "bad");
    validate.entry = Entry::Validate;
    let Ok(Verdict::Problems(problems)) = run(&code, validate).await.outcome else {
        panic!("a validator answers problems");
    };
    assert_eq!(problems[0].code.as_deref(), Some("STUB_BAD_CODE"));
    let mut delete = named("keep", "");
    delete.entry = Entry::BeforeDelete;
    delete.write.before = delete.write.after.take();
    assert!(matches!(run(&code, delete).await.outcome, Ok(Verdict::Reject(_))));
    // Host functions: an undeclared read is the guest's to report; the log is kept.
    assert_eq!(message(&run(&code, named("read", "things")).await), "not-declared");
    let logged = run(&code, named("log", "")).await;
    assert_eq!(logged.outcome, Ok(Verdict::Allow));
    assert_eq!(logged.logs.len(), 4);
    // The clock is the write's.
    let clock = run(&code, named("clock", "")).await;
    let Ok(Verdict::Change(fields)) = &clock.outcome else {
        panic!("{:?}", clock.outcome);
    };
    assert_eq!(fields["note"], "2026-11-09T09:30:00.123Z");
}

#[tokio::test(flavor = "multi_thread")]
async fn globals_are_absent() {
    let code = stub().await;
    assert_eq!(message(&run(&code, named("net", "")).await), "ReferenceError");
    let probe = bundle(
        r#"export function beforeSave() {
            const absent = ["fetch", "XMLHttpRequest", "WebSocket", "require", "process", "Javy",
                "WebAssembly", "setTimeout", "performance", "Intl"];
            return { reject: [{ message: absent.filter((name) => typeof globalThis[name] !== "undefined").join(",") || "none" }] };
        }"#,
    )
    .await
    .unwrap();
    assert_eq!(message(&run(&probe, named("x", "")).await), "none");
}

#[tokio::test(flavor = "multi_thread")]
async fn dynamic_import_rejects() {
    let code = bundle(
        r#"export function beforeSave() {
            let seen = "pending";
            import("./other.js").then(() => { seen = "loaded"; }, (error) => { seen = error.name; });
            return { reject: [{ message: seen }] };
        }"#,
    )
    .await
    .unwrap();
    let seen = message(&run(&code, named("x", "")).await);
    assert_ne!(seen, "loaded", "the engine has no module loader");
}

#[tokio::test(flavor = "multi_thread")]
async fn math_random_differs_per_call() {
    let code = bundle("export function beforeSave() { return { reject: [{ message: String(Math.random()) }] }; }")
        .await
        .unwrap();
    let first = message(&run(&code, named("x", "")).await);
    let second = message(&run(&code, named("x", "")).await);
    assert_ne!(
        first, second,
        "instances of one snapshot must not repeat each other's sequence"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn missing_exports_allow() {
    let code = bundle("export function validate() { return []; }").await.unwrap();
    assert_eq!(run(&code, named("reject", "")).await.outcome, Ok(Verdict::Allow));
    let mut delete = named("keep", "");
    delete.entry = Entry::BeforeDelete;
    assert_eq!(run(&code, delete).await.outcome, Ok(Verdict::Allow));
    let only_hook = bundle("export function beforeSave() {}").await.unwrap();
    let mut validate = named("x", "bad");
    validate.entry = Entry::Validate;
    assert_eq!(
        run(&only_hook, validate).await.outcome,
        Ok(Verdict::Problems(Vec::new()))
    );
}

/// Engine outcomes (→ JavaScript): syntax at compile, an uncaught throw, out of memory, a stack
/// overflow, an invalid result; fuel as for a component.
#[tokio::test(flavor = "multi_thread")]
async fn engine_outcomes_map() {
    let Err(CompileError::Refused(refusal)) = bundle("export function beforeSave( {").await else {
        panic!("a syntax error is refused at compile");
    };
    assert_eq!(refusal.code, Code::ComponentInvalid);
    let Err(CompileError::Refused(refusal)) = bundle("import x from 'y'; export function beforeSave() {}").await else {
        panic!("an import is refused");
    };
    assert_eq!(refusal.code, Code::ComponentInvalid);
    let Err(CompileError::Refused(refusal)) = bundle("export const other = 1;").await else {
        panic!("a bundle with no function is refused");
    };
    assert_eq!(refusal.code, Code::WorldMismatch);

    let code = stub().await;
    for (name, failure) in [
        ("trap", Failure::Trap),
        ("loop", Failure::Fuel),
        ("bomb", Failure::Memory),
        ("deep", Failure::Stack),
    ] {
        let mut call = named(name, "");
        if name == "bomb" {
            // QuickJS spends fuel faster than it fills memory: a small cap and the most fuel
            // make the cap the limit that ends it.
            let settings = Settings {
                fuel: caps::FUEL,
                memory_mib: 16,
                deadline_ms: caps::DEADLINE_MS,
                ..Settings::default()
            };
            call.limits = Limits::effective(&settings, &crate::Requested::default(), None);
        }
        let report = run(&code, call).await;
        assert_eq!(report.outcome, Err(failure), "{name}: {:?}", report.trap);
    }
    let invalid = bundle("export function beforeSave() { return 42; }").await.unwrap();
    assert_eq!(
        run(&invalid, named("x", "")).await.outcome,
        Err(Failure::InvalidVerdict)
    );
}

/// `wasm.compile.fuel` and `wasm.compile.max-bytecode-bytes` bound a bundle's compile.
#[tokio::test(flavor = "multi_thread")]
async fn compile_is_bounded() {
    let (sandbox, _) = shared();
    let source = STUB.as_bytes();
    let within = |limits: BundleLimits| {
        let sandbox = Arc::clone(&sandbox);
        async move {
            sandbox
                .compile_bundle(source, &sha256(source), WORLDS[0], limits, share())
                .await
        }
    };
    let starved = within(BundleLimits {
        fuel: caps::FUEL_MIN,
        ..BundleLimits::default()
    })
    .await;
    let Err(CompileError::Refused(refusal)) = starved else {
        panic!("a compile past its fuel is refused");
    };
    assert_eq!(refusal.code, Code::ComponentInvalid);
    let small = within(BundleLimits {
        bytecode_bytes: 64,
        ..BundleLimits::default()
    })
    .await;
    assert!(matches!(small, Err(CompileError::Refused(_))));
    // A wrong pin is never compiled.
    let wrong = sandbox
        .compile_bundle(source, &[0; 32], WORLDS[0], BundleLimits::default(), share())
        .await;
    assert!(matches!(wrong, Err(CompileError::Digest)));
}
