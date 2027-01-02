//! Flow scripts on the vendored engine (kn-dev spec p8/42 R8–R17). The cases shared with the
//! engine's own tests are kn-protocol's `wit/vectors/script.json`.

#![allow(clippy::unwrap_used)]

use serde_json::json;

use super::*;
use crate::tests::{call, shared, tenant};
use crate::{Bootstrap, Level};

/// Long waits: a loaded machine must not turn a test's call into `busy`.
fn settings() -> ScriptSettings {
    ScriptSettings {
        slot_wait_ms: 2000,
        compile_wait_ms: 30_000,
        ..ScriptSettings::default()
    }
}

fn scripts() -> Arc<Scripts> {
    Scripts::new(shared().0)
}

fn call_of<'a>(source: &'a str, input: &'a Value, settings: ScriptSettings) -> ScriptCall<'a> {
    ScriptCall {
        source,
        input,
        tenant: tenant(42),
        settings,
        left: None,
    }
}

async fn run_with(source: &str, settings: ScriptSettings) -> ScriptReport {
    scripts().run(call_of(source, &Value::Null, settings)).await
}

async fn run(source: &str) -> ScriptReport {
    run_with(source, settings()).await
}

fn shown(thrown: &Thrown) -> Value {
    json!({"name": thrown.name, "message": thrown.message, "at": thrown.at})
}

#[tokio::test(flavor = "multi_thread")]
async fn vectors() {
    let file: Value = serde_json::from_str(include_str!("../../wit/vectors/script.json")).unwrap();
    let scripts = scripts();
    let mut wrong = Vec::new();
    for vector in file["vectors"].as_array().unwrap() {
        let expect = &vector["expect"];
        let source = vector["source"].as_str().unwrap();
        let report = scripts.run(call_of(source, &vector["input"], settings())).await;
        let found = match &report.outcome {
            Ok(output) => json!({"output": output}),
            Err(ScriptFailure::Refused(ScriptRefusal::Syntax(thrown))) => json!({"syntax": shown(thrown)}),
            Err(ScriptFailure::Refused(ScriptRefusal::NoDefaultExport)) => json!({"noDefaultExport": true}),
            Err(ScriptFailure::Thrown(thrown)) => json!({"exception": shown(thrown)}),
            Err(ScriptFailure::InvalidResult(why))
                if expect["invalidResult"].as_str().is_some_and(|text| why.contains(text)) =>
            {
                expect.clone()
            }
            other => json!(format!("{other:?}")),
        };
        if found != *expect {
            wrong.push(format!("{}: {found}", vector["name"]));
        }
        if let Some(logs) = vector.get("logs") {
            let found: Vec<Value> = report
                .logs
                .iter()
                .map(|line| {
                    let level = match line.level {
                        Level::Debug => "debug",
                        Level::Info => "info",
                        Level::Warn => "warn",
                        Level::Error => "error",
                    };
                    json!([level, line.message])
                })
                .collect();
            assert_eq!(&json!(found), logs);
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[tokio::test(flavor = "multi_thread")]
async fn no_kn_global() {
    let report = run("export default () => Object.getOwnPropertyNames(globalThis).filter((name) => /^kn|fetch|require|process|setTimeout|Intl/.test(name));").await;
    assert_eq!(report.outcome, Ok(json!([])));
    let report = run("export default () => kn.records.get('orders', '1');").await;
    let Err(ScriptFailure::Thrown(thrown)) = report.outcome else {
        panic!("{:?}", report.outcome)
    };
    assert_eq!(thrown.name, "ReferenceError");
}

/// Were `kn` back, the host gives the call no reads.
#[tokio::test]
async fn reads_are_refused() {
    use crate::state::Host as _;
    let left = Duration::from_secs(1);
    assert_eq!(
        NoReads.get("orders", "1", left).await,
        Err(crate::ReadError::NotDeclared)
    );
    assert!(NoReads.find("orders", "", 1, left).await.is_err());
    assert_eq!(settings().limits(None).reads, 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn fuel() {
    let loops = "export default () => { for (;;) {} };";
    let report = run(loops).await;
    assert_eq!(report.outcome, Err(ScriptFailure::Limit("fuel")), "{:?}", report.trap);
    assert_eq!(report.fuel_used, settings().fuel);
    // The same input ends the same way, whatever it catches.
    let caught = "export default () => { try { for (;;) {} } catch { return 1; } };";
    assert_eq!(run(caught).await.outcome, Err(ScriptFailure::Limit("fuel")));
    // Console lines cost fuel too: they are no way around it.
    let shouts = "export default () => { for (;;) console.log('x'); };";
    let report = run(shouts).await;
    assert_eq!(report.outcome, Err(ScriptFailure::Limit("fuel")));
    // The last line is the sandbox's own: how many it dropped.
    assert_eq!(report.logs.len(), 21);
    assert!(report.logs_dropped > 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn memory() {
    let bomb = "export default () => { const held = []; for (;;) held.push(new Array(65536).fill(1)); };";
    assert_eq!(run(bomb).await.outcome, Err(ScriptFailure::Limit("memory")));
    // Catching the error changes nothing: the limiter knows.
    let caught = "export default () => { try { const held = []; for (;;) held.push(new Array(65536).fill(1)); } catch {} return 1; };";
    assert_eq!(run(caught).await.outcome, Err(ScriptFailure::Limit("memory")));
    // An error that only says so is the script's own.
    let report = run("export default () => { throw new Error('out of memory'); };").await;
    assert!(matches!(report.outcome, Err(ScriptFailure::Thrown(_))));
}

#[tokio::test(flavor = "multi_thread")]
async fn stack() {
    let deep =
        "const deep = (n) => deep(n + 1) + 1;\nexport default () => { try { return deep(0); } catch { return 1; } };";
    assert_eq!(run(deep).await.outcome, Err(ScriptFailure::Limit("stack")));
    // At compile it is the source's fault.
    let nested = format!("export default () => {}1{};", "[".repeat(20_000), "]".repeat(20_000));
    let checked = scripts().check(&nested, tenant(42), &settings()).await;
    assert_eq!(checked, Err(ScriptRefusal::TooComplex));
}

#[tokio::test(flavor = "multi_thread")]
async fn output() {
    let small = ScriptSettings {
        max_value_bytes: 1000,
        ..settings()
    };
    let report = run_with("export default () => 'x'.repeat(998);", small).await;
    assert!(report.outcome.is_ok());
    let report = run_with("export default () => 'x'.repeat(999);", small).await;
    assert_eq!(report.outcome, Err(ScriptFailure::Limit("output")));
    let input = json!("x".repeat(999));
    let report = scripts().run(call_of("export default () => 1;", &input, small)).await;
    assert_eq!(report.outcome, Err(ScriptFailure::Limit("input")));
    assert_eq!(report.fuel_used, 0);
    // What a run's state cannot hold.
    for source in [
        "export default () => 'a\\0b';",
        "export default () => ({ ['a\\0']: 1 });",
        "export default () => { let deep = 1; for (let i = 0; i < 500; i++) deep = [deep]; return deep; };",
        "export default () => '\\ud800';",
    ] {
        let outcome = run(source).await.outcome;
        assert!(matches!(outcome, Err(ScriptFailure::InvalidResult(_))), "{outcome:?}");
    }
    // A text that only writes the escape is fine.
    assert_eq!(
        run("export default () => '\\\\u0000';").await.outcome,
        Ok(json!("\\u0000"))
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn deadline() {
    let short = ScriptSettings {
        deadline_ms: 50,
        fuel: caps::SCRIPT_FUEL,
        ..settings()
    };
    let report = run_with("export default () => { for (;;) {} };", short).await;
    assert_eq!(report.outcome, Err(ScriptFailure::Deadline));
    // The caller's own timeout is shorter still.
    let scripts = scripts();
    let source = "export default () => { for (;;) {} };";
    scripts.check(source, tenant(42), &settings()).await.unwrap();
    let call = ScriptCall {
        left: Some(Duration::ZERO),
        ..call_of(source, &Value::Null, settings())
    };
    assert_eq!(scripts.run(call).await.outcome, Err(ScriptFailure::Deadline));
}

#[test]
fn settings_cannot_pass_the_caps() {
    let limits = ScriptSettings {
        fuel: u64::MAX,
        memory_mib: 1 << 20,
        deadline_ms: u64::MAX,
        max_value_bytes: u64::MAX,
        log_max_lines: u64::MAX,
        log_max_bytes: u64::MAX,
        ..settings()
    }
    .limits(None);
    assert_eq!(limits.fuel, caps::SCRIPT_FUEL);
    assert_eq!(limits.memory_bytes, caps::SLOT_MEMORY_BYTES);
    assert_eq!(limits.deadline, Duration::from_secs(10));
    assert_eq!(limits.input_bytes as u64, caps::INPUT_BYTES);
    assert_eq!(limits.log_lines as u64, caps::LOG_LINES);
    assert_eq!(limits.log_bytes as u64, caps::LOG_BYTES);
    let left = settings().limits(Some(Duration::from_millis(7)));
    assert_eq!(left.deadline, Duration::from_millis(7));
    for slots in [1, 65] {
        let bootstrap = Bootstrap {
            script_slots: slots,
            ..Bootstrap::default()
        };
        assert!(
            bootstrap
                .validate()
                .unwrap_err()
                .to_string()
                .contains("KN_SCRIPT_SLOTS")
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn compiles_are_not_counted_per_hour() {
    let counted = ScriptSettings {
        cache: CacheLimits {
            max_per_hour_per_tenant: 1,
            ..CacheLimits::default()
        },
        ..settings()
    };
    let scripts = scripts();
    for n in 0..4 {
        let source = format!("export default () => {n};");
        scripts.check(&source, tenant(42), &counted).await.unwrap();
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_new_engine_digest_compiles_again() {
    let source = "export default () => 1;";
    let first = scripts();
    first.check(source, tenant(42), &settings()).await.unwrap();
    assert!(first.cache.get(&first.key(source)).is_some());
    let second = Scripts::with(shared().0, [7; 32], Arc::new(SystemClock::default()));
    assert_ne!(first.key(source), second.key(source));
    assert!(first.cache.get(&second.key(source)).is_none());
}

/// Every script place is taken, and a write hook still runs at once.
#[tokio::test(flavor = "multi_thread")]
async fn scripts_never_take_a_write_slot() {
    let (sandbox, probe) = shared();
    let mut held = Vec::new();
    for n in 0..4 {
        let share = settings().share(tenant(900 + n / 2));
        held.push(sandbox.script_shares.acquire(&share, 1).await);
    }
    assert!(sandbox.scripts_in_use() >= 4);
    assert_eq!(sandbox.in_use(), 0);
    let report = sandbox.run(&probe, call("guard", "{}")).await;
    assert!(!matches!(report.outcome, Err(Failure::Busy)));
    assert_eq!(report.pool_wait.as_secs(), 0);
}

#[tokio::test]
async fn one_tenant_gets_half() {
    let shares = crate::shares::Shares::halved(8, Arc::new(SystemClock::default()));
    let share = Share {
        slot_wait_ms: 1,
        ..ScriptSettings {
            max_concurrent: 64,
            ..settings()
        }
        .share(tenant(1))
    };
    let mut held = Vec::new();
    for _ in 0..4 {
        held.push(shares.acquire(&share, 1).await.unwrap());
    }
    assert!(shares.acquire(&share, 1).await.is_err());
    let other = Share {
        tenant: tenant(2),
        ..share
    };
    assert!(shares.acquire(&other, 1).await.is_ok());
}

#[test]
fn the_cause_keeps_its_place() {
    let thrown = |name: &str, message: &str, at| Thrown {
        name: name.to_owned(),
        message: message.to_owned(),
        at,
    };
    assert_eq!(
        thrown("TypeError", "cannot read property 'amount' of undefined", Some((3, 10))).cause(),
        "TypeError: cannot read property 'amount' of undefined (line 3, column 10)"
    );
    assert_eq!(thrown("Error", "", None).cause(), "Error");
    assert_eq!(thrown("Error", "a\0b\nc", None).cause(), "Error: a b c");
    let long = thrown(&"N".repeat(5000), &"é".repeat(5000), Some((u32::MAX, 1))).cause();
    assert_eq!(long.chars().count(), 1000);
    assert!(long.ends_with("é (line 4294967295, column 1)"), "{long}");
}

/// Whatever is thrown, the call ends as thrown, with text that can be stored.
#[tokio::test(flavor = "multi_thread")]
async fn hostile_error_objects() {
    for thrown in [
        "null",
        "undefined",
        "Symbol('x')",
        "{ get name() { throw 1; }, get message() { throw 2; } }",
        "{ name: { toString() { throw 1; } }, message: 7 }",
        "new Proxy(new Error('x'), { getPrototypeOf() { throw 1; }, get() { for (const a of [1]) throw a; } })",
        "Object.assign(new Error('x'), { name: '\\0' })",
        "Object.defineProperty(new Error('x'), 'stack', { value: 'at script.js:99999999999999:1' })",
        "Object.defineProperty(new Error('x'), 'message', { value: '\\ud800' })",
    ] {
        let report = run(&format!("export default () => {{ throw {thrown}; }};")).await;
        let Err(ScriptFailure::Thrown(error)) = &report.outcome else {
            panic!("{thrown}: {:?}", report.outcome)
        };
        assert!(!error.cause().contains('\0'), "{thrown}");
    }
}

/// What a script costs, to choose the defaults by: `cargo test -p core-wasm --release costs --
/// --ignored --nocapture`.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "a measurement, not a check"]
#[allow(clippy::print_stdout, reason = "a manual measurement prints its numbers")]
async fn costs() {
    let orders: Vec<Value> = (0..500)
        .map(|n| json!({"id": n, "status": if n % 3 == 0 {"OPEN"} else {"DONE"}, "amount": f64::from(n) * 1.5}))
        .collect();
    let orders = json!({ "input": { "orders": orders } });
    let big = format!(
        "export default () => 1;\n{}",
        (0..).map(|n| format!("const f{n} = (a, b) => {{ if (a > b) {{ return {{ a, b, n: {n} }}; }} return [a, b].map((x) => x * {n}); }};\n"))
            .take(2400)
            .collect::<String>()
    );
    let started = Instant::now();
    scripts().warm().await.unwrap();
    println!("the engine's own compile: {:?}", started.elapsed());
    for (name, source, input) in [
        ("returns 1", "export default () => 1;", &Value::Null),
        (
            "groups 500 orders",
            "export default ({ input }) => Object.values(input.orders.reduce((all, o) => { (all[o.status] ??= { status: o.status, count: 0, sum: 0 }).count++; all[o.status].sum += o.amount; return all; }, {}));",
            &orders,
        ),
        (
            "ten million additions",
            "export default () => { let n = 0; for (let i = 0; i < 1e7; i++) n += i; return n; };",
            &Value::Null,
        ),
        ("loops", "export default () => { for (;;) {} };", &Value::Null),
        ("200 KiB of source", &big, &Value::Null),
    ] {
        let scripts = scripts();
        let wide = ScriptSettings {
            fuel: 10_000_000_000,
            deadline_ms: 10_000,
            ..settings()
        };
        let started = Instant::now();
        scripts.check(source, tenant(1), &wide).await.unwrap();
        let compile = started.elapsed();
        let report = scripts.run(call_of(source, input, wide)).await;
        println!(
            "{name}: {} source bytes, compile {compile:?}, run {:?}, fuel {}, memory {} KiB, {:?}",
            source.len(),
            report.duration,
            report.fuel_used,
            report.memory_peak / 1024,
            report.outcome.as_ref().err()
        );
    }
}
