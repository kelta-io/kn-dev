//! The calculation world (kn-dev spec p10/06 R3, C2): the probe in `tests/calculator-guest`,
//! vendored as `tests/calculator-probe.wasm`, and the refusals of the check.

use std::sync::{Arc, OnceLock};

use crate::check::{CALCULATION_WORLD, Code, Declared, Kind, WORLDS, check};
use crate::limits::StaticCaps;
use crate::*;

use super::{shared, tenant};

/// A core module for `wasm32-unknown-unknown`: it imports `log` and nothing else.
const MODULE: &[u8] = include_bytes!("../../tests/calculator-probe.wasm");
const MODULE_SHA: &str = include_str!("../../tests/calculator-probe.wasm.sha256");
/// The same source built for `wasm32-wasip2`: a component whose standard library imports WASI.
const STD: &[u8] = include_bytes!("../../tests/calculator-std.wasm");
const STD_SHA: &str = include_str!("../../tests/calculator-std.wasm.sha256");

/// The probe as a component: what a module author's build does to a calculator.
fn component() -> &'static [u8] {
    static COMPONENT: OnceLock<Vec<u8>> = OnceLock::new();
    COMPONENT.get_or_init(|| {
        wit_component::ComponentEncoder::default()
            .module(MODULE)
            .unwrap()
            .validate(true)
            .encode()
            .unwrap()
    })
}

fn hex(digest: &Digest) -> String {
    digest.iter().map(|b| format!("{b:02x}")).collect()
}

fn calculator() -> Arc<Calculator> {
    static COMPILED: OnceLock<Arc<Calculator>> = OnceLock::new();
    COMPILED
        .get_or_init(|| {
            let (sandbox, _) = shared();
            sandbox
                .compile_calculator(component(), &sha256(component()), StaticCaps::default())
                .unwrap()
        })
        .clone()
}

fn limits() -> Limits {
    Limits::effective(
        &Settings {
            fuel: 50_000_000,
            deadline_ms: 3000,
            ..Settings::default()
        },
        &Requested::default(),
        None,
    )
}

async fn run(input: &str) -> CalculatorReport {
    run_with(input, limits()).await
}

async fn run_with(input: &str, limits: Limits) -> CalculatorReport {
    let (sandbox, _) = shared();
    sandbox
        .calculate(
            &calculator(),
            CalculatorCall {
                input: input.to_owned(),
                limits,
                share: Share {
                    slot_wait_ms: 2000,
                    ..Share::of(tenant(7_000_000 + u128::from(rand_id())))
                },
            },
        )
        .await
}

fn rand_id() -> u32 {
    use std::sync::atomic::{AtomicU32, Ordering};
    static NEXT: AtomicU32 = AtomicU32::new(0);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

#[test]
fn the_calculator_probes_are_the_vendored_builds() {
    assert_eq!(hex(&sha256(MODULE)), MODULE_SHA.trim());
    assert_eq!(hex(&sha256(STD)), STD_SHA.trim());
}

#[test]
fn the_world_is_offered_and_imports_only_log() {
    assert!(WORLDS.contains(&CALCULATION_WORLD));
    check(component(), &Declared::component(CALCULATION_WORLD)).unwrap();
    // The write world's component is not a calculator: it has no `calculator` export.
    let refusal = check(super::PROBE, &Declared::component(CALCULATION_WORLD)).unwrap_err();
    assert_eq!(refusal.code, Code::WorldMismatch);
}

#[test]
fn a_calculator_that_imports_the_clock_is_refused() {
    let refusal = check(STD, &Declared::component(CALCULATION_WORLD)).unwrap_err();
    assert_eq!(refusal.code, Code::ImportNotAllowed, "{refusal}");
    assert!(refusal.detail.contains("wasi:"), "{refusal}");
    let declared = Declared {
        world: CALCULATION_WORLD,
        kind: Kind::Component,
        caps: StaticCaps::default(),
    };
    assert_eq!(check(STD, &declared).unwrap_err().code, Code::ImportNotAllowed);
}

#[test]
fn world_imports_only_log() {
    let refusal = check(
        &std::fs::read(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/wit/vectors/kn-extension-net.wasm"
        ))
        .unwrap(),
        &Declared::component(CALCULATION_WORLD),
    )
    .unwrap_err();
    assert!(
        matches!(refusal.code, Code::WorldMismatch | Code::ImportNotAllowed),
        "{refusal}"
    );
}

#[tokio::test]
async fn a_calculator_sums_decimals_and_traces() {
    let report = run(
        r#"{"run":{"key":"k","version":1},"subject":{"id":"s1"},"inputs":{"lines":[{"amount":"12.50"},{"amount":"7.25"}]},"pinned":{"rate":"none"}}"#,
    )
    .await;
    let Ok(CalculationVerdict::Ok(json)) = &report.outcome else {
        panic!("{report:?}");
    };
    let value: serde_json::Value = serde_json::from_str(json).unwrap();
    assert_eq!(value["outputs"]["statement"][0]["total"], "19.75");
    assert_eq!(value["outputs"]["statement"][0]["count"], 2);
    assert_eq!(value["trace"]["sum"], "19.75");
    assert_eq!(report.logs.len(), 1);
}

#[tokio::test]
async fn a_calculator_is_deterministic_and_keeps_nothing() {
    let input = r#"{"subject":{"id":"s1"},"inputs":{"lines":[{"amount":"1.10"},{"amount":"2.20"}]}}"#;
    let first = run(input).await;
    let second = run(input).await;
    assert_eq!(first.outcome, second.outcome);
    assert_eq!(first.fuel_used, second.fuel_used);
}

#[tokio::test]
async fn a_refusal_is_a_verdict_not_a_failure() {
    let report = run(r#"{"subject":{"id":"s1","mode":"refuse"}}"#).await;
    assert_eq!(
        report.outcome,
        Ok(CalculationVerdict::Refused {
            code: "NOT_ELIGIBLE".to_owned(),
            cause: "the subject is not eligible".to_owned(),
        })
    );
    let report = run(r#"{"subject":{"id":"s1","mode":"bad-code"}}"#).await;
    assert_eq!(report.outcome, Err(Failure::InvalidVerdict));
}

#[tokio::test]
async fn a_loop_ends_by_fuel_and_a_panic_is_a_trap() {
    let report = run(r#"{"subject":{"id":"s1","mode":"loop"}}"#).await;
    assert_eq!(report.outcome, Err(Failure::Fuel), "{report:?}");
    let report = run(r#"{"subject":{"id":"s1","mode":"trap"}}"#).await;
    assert_eq!(report.outcome, Err(Failure::Trap), "{report:?}");
}

#[tokio::test]
async fn input_and_output_caps_hold() {
    let mut small = limits();
    small.input_bytes = 10;
    let report = run_with(r#"{"subject":{"id":"s1"}}"#, small).await;
    assert_eq!(report.outcome, Err(Failure::InputTooLarge));
    let mut small = limits();
    small.output_bytes = 1000;
    let report = run_with(r#"{"subject":{"id":"s1","mode":"big"}}"#, small).await;
    assert_eq!(report.outcome, Err(Failure::OutputTooLarge));
}

#[tokio::test]
async fn a_refused_component_never_compiles() {
    let (sandbox, _) = shared();
    let error = sandbox
        .compile_calculator(STD, &sha256(STD), StaticCaps::default())
        .unwrap_err();
    assert!(matches!(error, CompileError::Refused(_)), "{error}");
    let error = sandbox
        .compile_calculator(component(), &sha256(STD), StaticCaps::default())
        .unwrap_err();
    assert_eq!(error, CompileError::Digest);
}
