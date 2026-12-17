use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use tokio::sync::{Notify, Semaphore};

use crate::check::{Declared, WORLDS};
use crate::tests::{Gate, NOW, PROBE, Rows, call, probe, run, said, shared, tenant, wat_component, write};
use crate::*;

struct ManualClock(AtomicU64);

impl Clock for ManualClock {
    fn now(&self) -> Duration {
        Duration::from_millis(self.0.load(Ordering::Relaxed))
    }
}

fn small(slots: u32, epoch: Epoch) -> (Arc<Sandbox>, Arc<ManualClock>) {
    let clock = Arc::new(ManualClock(AtomicU64::new(0)));
    let bootstrap = Bootstrap {
        pool_slots: slots,
        threads: 2,
        compile_threads: 1,
        memory_mib: 64,
        ..Bootstrap::default()
    };
    let time: Arc<dyn Clock> = Arc::<ManualClock>::clone(&clock);
    (Sandbox::start_with(&bootstrap, epoch, time).unwrap(), clock)
}

/// A tenant's default share with a long wait for a slot: a loaded machine must not turn a
/// test's call into `busy`.
fn patient(n: u128) -> Share {
    Share {
        slot_wait_ms: 2000,
        ..Share::of(tenant(n))
    }
}

fn problem(field: Option<&str>, code: Option<&str>, message: &str) -> Problem {
    Problem {
        field: field.map(str::to_owned),
        code: code.map(str::to_owned),
        message: message.to_owned(),
    }
}

#[tokio::test]
async fn every_verdict_comes_back() {
    assert_eq!(run("allow", "").await.outcome, Ok(Verdict::Allow));
    let change = run("change", "").await.outcome.unwrap();
    assert_eq!(
        change,
        Verdict::Change(serde_json::from_str(r#"{"note":"set by the probe"}"#).unwrap())
    );
    assert_eq!(
        run("reject", "").await.outcome,
        Ok(Verdict::Reject(vec![problem(
            Some("name"),
            Some("PROBE_REJECTED"),
            "The probe rejects this record"
        )]))
    );
    assert_eq!(run("reject-none", "").await.outcome, Ok(Verdict::Reject(Vec::new())));
    assert_eq!(
        run("conflict", "").await.outcome,
        Ok(Verdict::Conflict(problem(
            None,
            Some("PROBE_CONFLICT"),
            "The probe has a conflict"
        )))
    );

    let (sandbox, probe) = shared();
    let delete = |capability: &str| Call {
        entry: Entry::BeforeDelete,
        ..call(capability, "")
    };
    assert_eq!(sandbox.run(&probe, delete("allow")).await.outcome, Ok(Verdict::Allow));
    assert_eq!(
        sandbox.run(&probe, delete("keep")).await.outcome,
        Ok(Verdict::Reject(vec![problem(
            None,
            Some("PROBE_KEPT"),
            "The probe keeps this record"
        )]))
    );
    assert_eq!(
        sandbox.run(&probe, delete("conflict")).await.outcome,
        Ok(Verdict::Conflict(problem(None, None, "The probe has a conflict")))
    );
    let validate = |capability: &str| Call {
        entry: Entry::Validate,
        ..call(capability, "")
    };
    assert_eq!(
        sandbox.run(&probe, validate("allow")).await.outcome,
        Ok(Verdict::Problems(Vec::new()))
    );
    assert_eq!(
        sandbox.run(&probe, validate("bad-code")).await.outcome,
        Ok(Verdict::Problems(vec![problem(
            Some("code"),
            Some("PROBE_BAD_CODE"),
            "The code is bad"
        )]))
    );
}

/// Spec p4/11 C7: the guest sees the whole `write` record.
#[tokio::test]
async fn the_guest_sees_the_write() {
    let report = run("echo", r#"{"limit":3}"#).await;
    assert_eq!(
        said(&report),
        format!(
            "{}|things|update|Some(\"0192e4a0-0000-7000-8000-000000000001\")|Some(\"{{\\\"id\\\":\\\"1\\\",\\\"name\\\":\\\"old\\\"}}\")|Some(\"{{\\\"id\\\":\\\"1\\\",\\\"name\\\":\\\"new\\\"}}\")|[\"name\"]|user|Some(\"0192e4a0-0000-7000-8000-0000000000aa\")|\"API\"|en-GB|2026-11-09T09:30:00.123456Z|{{\"limit\":3}}",
            tenant(1)
        )
    );
}

/// Spec p4/11 → What the client sees: a verdict that breaks a protocol constant.
#[tokio::test]
async fn an_invalid_verdict_fails() {
    for (capability, settings) in [
        ("change-text", "[1,2]"),
        ("change-text", "not json"),
        ("change-text", "\"text\""),
        ("message", "0|x"),
        ("message", "1001|x"),
        ("code", "lower"),
        ("code", "1ABC"),
        (
            "code",
            "TOO_LONG_AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA",
        ),
        ("problems", "101"),
    ] {
        assert_eq!(
            run(capability, settings).await.outcome,
            Err(Failure::InvalidVerdict),
            "{capability} {settings}"
        );
    }
    // The bounds themselves pass: 1000 characters (not bytes), a 63-character code, 100 problems.
    assert_eq!(said(&run("message", "1000|é").await).chars().count(), 1000);
    assert!(run("code", &format!("A{}", "9".repeat(62))).await.outcome.is_ok());
    assert!(matches!(run("problems", "100").await.outcome, Ok(Verdict::Reject(p)) if p.len() == 100));
    assert!(matches!(run("change-text", "{}").await.outcome, Ok(Verdict::Change(fields)) if fields.is_empty()));
    let (sandbox, probe) = shared();
    let many = Call {
        entry: Entry::Validate,
        ..call("many", "101")
    };
    assert_eq!(sandbox.run(&probe, many).await.outcome, Err(Failure::InvalidVerdict));
}

/// Spec p4/11 C6: over the input cap the call does not start; over the output cap the verdict is
/// refused before it is parsed.
#[tokio::test]
async fn input_and_output_caps() {
    let (sandbox, probe) = shared();
    let mut big = call("allow", "");
    big.write.after = Some("x".repeat(300_000));
    let report = sandbox.run(&probe, big).await;
    assert_eq!(report.outcome, Err(Failure::InputTooLarge));
    assert_eq!((report.fuel_used, report.memory_peak, report.host_calls), (0, 0, 0));

    let mut exact = call("allow", "");
    exact.limits.input_bytes = exact.write.bytes();
    assert_eq!(sandbox.run(&probe, exact).await.outcome, Ok(Verdict::Allow));
    let mut over = call("allow", "");
    over.limits.input_bytes = over.write.bytes() - 1;
    assert_eq!(sandbox.run(&probe, over).await.outcome, Err(Failure::InputTooLarge));

    // 100 problems of 1000 bytes pass 64 KiB.
    let mut loud = call("big", "100");
    loud.limits.output_bytes = 65_536;
    assert_eq!(sandbox.run(&probe, loud).await.outcome, Err(Failure::OutputTooLarge));
    let mut change = call("change-text", &format!("{{\"note\":\"{}\"}}", "n".repeat(2000)));
    change.limits.output_bytes = 1024;
    assert_eq!(sandbox.run(&probe, change).await.outcome, Err(Failure::OutputTooLarge));
    assert!(run("big", "100").await.outcome.is_ok());
}

/// Spec p4/11 C11, D4: fuel ends an endless loop, the same way every time, and it is not
/// retryable.
#[tokio::test]
async fn fuel_stops_an_endless_loop() {
    let first = run("loop", "").await;
    assert_eq!(first.outcome, Err(Failure::Fuel));
    assert_eq!(first.fuel_used, 500_000_000);
    assert!(!Failure::Fuel.transient());
    let second = run("loop", "").await;
    assert_eq!((second.outcome, second.fuel_used), (first.outcome, first.fuel_used));
    // The next call is unaffected.
    assert_eq!(run("allow", "").await.outcome, Ok(Verdict::Allow));
}

/// Spec p4/11 → Limits: the fuel of a fixed sequence of operations, within a band. A wasmtime
/// upgrade that moves it is stated in the release note.
#[tokio::test]
async fn fuel_per_operation_is_pinned() {
    let base = run("spin", "0").await.fuel_used;
    let spun = run("spin", "100000").await.fuel_used;
    let per_round = (spun - base) / 100_000;
    assert!(
        (4..=40).contains(&per_round),
        "{per_round} fuel per round ({base} to start)"
    );
    // Fuel is deterministic: the same call burns the same fuel.
    assert_eq!(run("spin", "100000").await.fuel_used, spun);
    assert_eq!(run("spin", "0").await.fuel_used, base);
    assert!(base < 5_000_000, "{base}");
}

/// Spec p4/11 M5: every host call burns 10 000 fuel plus 1 per byte that crosses.
#[tokio::test]
async fn host_calls_burn_fuel() {
    let none = run("log-flood", "0").await;
    let ten = run("log-flood", "10").await;
    assert_eq!(ten.host_calls - none.host_calls, 10);
    let per_call = (ten.fuel_used - none.fuel_used) / 10;
    assert!((10_000..11_000).contains(&per_call), "{per_call}");
    // Bytes cost: a line of 4000 kept bytes burns about 4000 more than a short one.
    let short = run("log-big", "10").await.fuel_used;
    let long = run("log-big", "4010").await.fuel_used;
    assert!(long - short >= 4000, "{}", long - short);
    // A call whose fuel only covers the guest's own work cannot pay for its host calls.
    let (sandbox, probe) = shared();
    let mut poor = call("log-flood", "200");
    poor.limits.fuel = none.fuel_used + 1_000_000;
    let report = sandbox.run(&probe, poor).await;
    assert_eq!(report.outcome, Err(Failure::Fuel));
    assert!(report.host_calls < 200);
}

/// Spec p4/11 D4: a loop of host calls ends on `call-limit` (or fuel), never on the clock.
#[tokio::test]
async fn a_host_call_loop_ends_on_call_limit() {
    let report = run("log-loop", "").await;
    assert_eq!(report.outcome, Err(Failure::CallLimit));
    assert_eq!(report.host_calls, 10_001);
    assert!(!Failure::CallLimit.transient());
    let (sandbox, probe) = shared();
    let mut few = call("log-flood", "5");
    few.limits.host_calls = 3;
    assert_eq!(sandbox.run(&probe, few).await.outcome, Err(Failure::CallLimit));
}

/// Spec p4/11 → Host functions: arguments are measured before they are copied.
#[tokio::test]
async fn oversized_host_arguments_are_refused_before_copy() {
    let (sandbox, probe) = shared();
    let calls = Arc::new(AtomicU64::new(0));
    let rows = || {
        Box::new(Rows {
            rows: vec![r#"{"id":"1"}"#.to_owned()],
            calls: Arc::clone(&calls),
        })
    };
    // A 65-byte collection is `not-declared`, a 65-byte id is none, a 4097-byte filter is
    // `invalid-filter`; the host is never asked.
    let report = sandbox
        .run(
            &probe,
            Call {
                host: rows(),
                ..call("long-names", "65|4097")
            },
        )
        .await;
    assert_eq!(
        said(&report),
        "not-declared|none|invalid-filter: a filter is at most 4096 bytes"
    );
    assert_eq!(calls.load(Ordering::Relaxed), 0);
    assert_eq!(report.reads, 0);
    // At the bounds the host is asked.
    let report = sandbox
        .run(
            &probe,
            Call {
                host: rows(),
                ..call("long-names", "64|4096")
            },
        )
        .await;
    assert_eq!(said(&report), "not-declared|none|ok");
    assert_eq!(calls.load(Ordering::Relaxed), 3);
}

/// Spec p4/11 D3: reads are counted, clamped and bounded in bytes.
#[tokio::test]
async fn read_limits_are_enforced() {
    let (sandbox, probe) = shared();
    let rows: Vec<String> = (0..80)
        .map(|n| format!(r#"{{"id":"{n}","pad":"{}"}}"#, "p".repeat(100)))
        .collect();
    let host = |calls: &Arc<AtomicU64>| {
        Box::new(Rows {
            rows: rows.clone(),
            calls: Arc::clone(calls),
        })
    };
    let calls = Arc::new(AtomicU64::new(0));

    assert_eq!(
        said(
            &sandbox
                .run(
                    &probe,
                    Call {
                        host: host(&calls),
                        ..call("get", "things|7")
                    }
                )
                .await
        ),
        format!("found {}", rows[7])
    );
    assert_eq!(
        said(
            &sandbox
                .run(
                    &probe,
                    Call {
                        host: host(&calls),
                        ..call("get", "things|nope")
                    }
                )
                .await
        ),
        "none"
    );
    assert_eq!(
        said(
            &sandbox
                .run(
                    &probe,
                    Call {
                        host: host(&calls),
                        ..call("get", "secrets|1")
                    }
                )
                .await
        ),
        "forbidden"
    );
    assert_eq!(
        said(
            &sandbox
                .run(
                    &probe,
                    Call {
                        host: host(&calls),
                        ..call("get", "others|1")
                    }
                )
                .await
        ),
        "not-declared"
    );
    assert_eq!(
        said(
            &sandbox
                .run(
                    &probe,
                    Call {
                        host: host(&calls),
                        ..call("find", "things|bad|5")
                    }
                )
                .await
        ),
        "invalid-filter: no such field"
    );
    // `limit` is clamped to `wasm.write.max-read-records`, also when the host ignores it.
    assert_eq!(
        said(
            &sandbox
                .run(
                    &probe,
                    Call {
                        host: host(&calls),
                        ..call("find", "things||500")
                    }
                )
                .await
        ),
        "found 50"
    );
    assert_eq!(
        said(
            &sandbox
                .run(
                    &probe,
                    Call {
                        host: host(&calls),
                        ..call("find", "things|all|500")
                    }
                )
                .await
        ),
        "found 50"
    );
    assert_eq!(
        said(
            &sandbox
                .run(
                    &probe,
                    Call {
                        host: host(&calls),
                        ..call("find", "things||3")
                    }
                )
                .await
        ),
        "found 3"
    );

    // The eleventh read of a call is `limit-exceeded`.
    let report = sandbox
        .run(
            &probe,
            Call {
                host: host(&calls),
                ..call("find-many", "12|things")
            },
        )
        .await;
    let answers = said(&report);
    let answers: Vec<&str> = answers.split(',').collect();
    assert_eq!(answers.len(), 12);
    assert!(
        answers[..10].iter().all(|a| *a == "found 10") && answers[10..].iter().all(|a| *a == "limit-exceeded"),
        "{answers:?}"
    );
    assert_eq!(report.reads, 10);

    // All of a call's reads share the output bytes: the read that would pass them gets nothing.
    let mut tight = Call {
        host: host(&calls),
        ..call("find-many", "5|things")
    };
    tight.limits.output_bytes = 3000;
    let report = sandbox.run(&probe, tight).await;
    assert_eq!(
        said(&report),
        "found 10,found 10,limit-exceeded,limit-exceeded,limit-exceeded"
    );
}

/// Spec p4/11 → Host functions: two tenants run one digest, each with its own state.
#[tokio::test]
async fn two_tenants_one_digest_read_only_their_own() {
    let (sandbox, probe) = shared();
    let rows = |owner: &str| {
        Box::new(Rows {
            rows: vec![format!(r#"{{"id":"1","owner":"{owner}"}}"#)],
            calls: Arc::default(),
        })
    };
    let a = Call {
        host: rows("a"),
        share: patient(0xa),
        ..call("get", "things|1")
    };
    let b = Call {
        host: rows("b"),
        share: patient(0xb),
        ..call("get", "things|1")
    };
    let (a, b) = tokio::join!(sandbox.run(&probe, a), sandbox.run(&probe, b));
    assert_eq!(said(&a), r#"found {"id":"1","owner":"a"}"#);
    assert_eq!(said(&b), r#"found {"id":"1","owner":"b"}"#);
}

/// Spec p4/11 R15, Sandbox: a canary one call writes is not there for the next, in the same slot.
#[tokio::test]
async fn no_state_survives_a_call() {
    // One slot: every call runs in it.
    let (sandbox, _) = small(1, Epoch::Thread);
    let probe = probe(&sandbox);
    let as_tenant = |n: u128, capability: &str| Call {
        share: Share::of(tenant(n)),
        ..call(capability, "")
    };
    assert_eq!(said(&sandbox.run(&probe, as_tenant(1, "canary-get")).await), "0");
    assert_eq!(
        said(&sandbox.run(&probe, as_tenant(1, "canary-set")).await),
        "c0ffee00c0ffee00"
    );
    // Another tenant, then the same one: neither sees it.
    assert_eq!(said(&sandbox.run(&probe, as_tenant(2, "canary-get")).await), "0");
    assert_eq!(said(&sandbox.run(&probe, as_tenant(1, "canary-get")).await), "0");
    // Not after a trap, a memory bomb or a fuel stop either.
    for capability in ["trap", "bomb", "loop"] {
        assert!(sandbox.run(&probe, as_tenant(1, capability)).await.outcome.is_err());
        assert_eq!(said(&sandbox.run(&probe, as_tenant(2, "canary-get")).await), "0");
    }
    assert_eq!((sandbox.in_use(), sandbox.memory_in_use()), (0, 0));
}

/// Spec p4/11 C11: growth past the call's cap is refused, and the guest's end is `memory`.
#[tokio::test]
async fn memory_growth_past_the_cap_is_refused() {
    let report = run("bomb", "").await;
    assert_eq!(report.outcome, Err(Failure::Memory));
    assert!(
        report.memory_peak <= 64 << 20 && report.memory_peak > 32 << 20,
        "{}",
        report.memory_peak
    );
    // A guest that asks politely is told no, and goes on.
    assert_eq!(said(&run("grow", "100000000").await), "refused");
    assert_eq!(said(&run("grow", "10000000").await), "got 10000000");
    // The module asked for less than the setting: its own request is the cap.
    let (sandbox, probe) = shared();
    let mut modest = call("grow", "10000000");
    modest.limits = Limits::effective(
        &Settings::default(),
        &Requested {
            memory_mib: Some(4),
            ..Requested::default()
        },
        None,
    );
    assert_eq!(said(&sandbox.run(&probe, modest).await), "refused");
    assert_eq!(run("allow", "").await.outcome, Ok(Verdict::Allow));
}

/// Spec p4/11 C11: a memory that starts past the cap never instantiates.
#[tokio::test]
async fn initial_memory_past_the_cap_is_refused() {
    let (sandbox, _) = shared();
    // 2000 pages are 125 MiB: under a slot's 512, over the call's 64.
    let bytes = wat_component(
        r#"(memory (export "memory") 2000) (func (export "kn:extension/hooks@1.0.0#before-save") (param i32) (result i32) (i32.const 0))"#,
    );
    let code = sandbox
        .compile(&bytes, &sha256(&bytes), &Declared::component(WORLDS[0]))
        .unwrap();
    let report = sandbox.run(&code, call("allow", "")).await;
    assert_eq!(report.outcome, Err(Failure::Memory));
    assert_eq!(report.memory_peak, 0);
    let mut roomy = call("allow", "");
    roomy.limits.memory_bytes = 128 << 20;
    assert_eq!(sandbox.run(&code, roomy).await.outcome, Ok(Verdict::Allow));
}

/// Spec p4/11 m23: the limiter refuses table growth past the table cap.
#[tokio::test]
async fn table_growth_past_the_cap_is_refused() {
    let (sandbox, _) = shared();
    let component = |grow: u32| {
        wat_component(&format!(
            r#"(memory (export "memory") 2)
               (table $t 1 funcref)
               (func (export "kn:extension/hooks@1.0.0#before-save") (param i32) (result i32)
                   (if (i32.eq (table.grow $t (ref.null func) (i32.const {grow})) (i32.const -1)) (then unreachable))
                   (i32.const 0))"#
        ))
    };
    let within = component(99_999);
    let code = sandbox
        .compile(&within, &sha256(&within), &Declared::component(WORLDS[0]))
        .unwrap();
    assert_eq!(sandbox.run(&code, call("allow", "")).await.outcome, Ok(Verdict::Allow));
    let past = component(100_000);
    let code = sandbox
        .compile(&past, &sha256(&past), &Declared::component(WORLDS[0]))
        .unwrap();
    assert_eq!(
        sandbox.run(&code, call("allow", "")).await.outcome,
        Err(Failure::Memory)
    );
}

/// Spec p4/11 → Stack: a recursion without end is reported as `stack`.
#[tokio::test]
async fn a_stack_overflow_is_reported_as_stack() {
    let report = run("deep", "").await;
    assert_eq!(report.outcome, Err(Failure::Stack), "{:?}", report.trap);
    assert_eq!(run("allow", "").await.outcome, Ok(Verdict::Allow));
}

/// Spec p4/11 R8: a trap reports its kind and the guest's function names, never its text.
#[tokio::test]
async fn a_trap_reports_no_guest_text() {
    let report = run("trap", "").await;
    assert_eq!(report.outcome, Err(Failure::Trap));
    assert_eq!(report.trap, Some("unreachable"));
    assert!(report.backtrace.len() <= caps::BACKTRACE.0);
    assert!(
        report
            .backtrace
            .iter()
            .all(|name| name.chars().count() <= caps::BACKTRACE.1)
    );
    // The panic message went to stderr: it is a guest log line, not part of the outcome.
    assert!(
        report
            .logs
            .iter()
            .any(|line| line.level == Level::Warn && line.message.contains("probe panic")),
        "{:?}",
        report.logs
    );
}

/// Spec p4/11 B2: all stores draw on the process's guest-memory budget.
#[tokio::test]
async fn process_memory_budget_refuses_growth() {
    // The process has 64 MiB for every store together; each call may take 512.
    let (sandbox, _) = small(2, Epoch::Thread);
    let probe = probe(&sandbox);
    let roomy = |capability: &str, settings: &str| {
        let mut call = call(capability, settings);
        call.limits.memory_bytes = caps::SLOT_MEMORY_BYTES;
        call
    };
    assert_eq!(said(&sandbox.run(&probe, roomy("grow", "100000000")).await), "refused");
    assert_eq!(
        said(&sandbox.run(&probe, roomy("grow", "30000000")).await),
        "got 30000000"
    );
    // A guest that cannot go on without the memory ends `busy`: a retry may pass.
    assert_eq!(sandbox.run(&probe, roomy("bomb", "")).await.outcome, Err(Failure::Busy));
    assert_eq!(sandbox.memory_in_use(), 0);
}

/// Spec p4/11 B2: a tenant's stores draw on its share of that budget.
#[tokio::test]
async fn tenant_memory_share_is_busy() {
    let (sandbox, probe) = shared();
    let narrow = |capability: &str, settings: &str| Call {
        share: Share {
            max_memory_mib: 16,
            ..patient(7)
        },
        ..call(capability, settings)
    };
    assert_eq!(
        sandbox.run(&probe, narrow("bomb", "")).await.outcome,
        Err(Failure::Busy)
    );
    assert_eq!(said(&sandbox.run(&probe, narrow("grow", "30000000")).await), "refused");
    // Another tenant's share is its own.
    assert_eq!(said(&run("grow", "30000000").await), "got 30000000");
}

/// Spec p4/11 B2: a tenant past its fuel rate waits, then is `busy`; the bucket refills with time.
#[tokio::test]
async fn a_tenant_past_its_fuel_rate_is_busy() {
    let (sandbox, clock) = small(2, Epoch::Thread);
    let probe = probe(&sandbox);
    let share = Share {
        fuel_per_second: 100_000_000,
        slot_wait_ms: 0,
        ..Share::of(tenant(3))
    };
    let burn = |capability: &str| {
        let mut call = Call {
            share,
            ..call(capability, "")
        };
        call.limits.fuel = 100_000_000;
        call
    };
    // The loop takes the whole bucket and burns it.
    assert_eq!(sandbox.run(&probe, burn("loop")).await.outcome, Err(Failure::Fuel));
    let report = sandbox.run(&probe, burn("allow")).await;
    assert_eq!(report.outcome, Err(Failure::Busy));
    assert_eq!(report.fuel_used, 0);
    // Another tenant is not held up.
    assert_eq!(
        sandbox
            .run(
                &probe,
                Call {
                    share: Share::of(tenant(4)),
                    ..call("allow", "")
                }
            )
            .await
            .outcome,
        Ok(Verdict::Allow)
    );
    // Half a second refills half a call.
    clock.0.store(500, Ordering::Relaxed);
    assert_eq!(sandbox.run(&probe, burn("allow")).await.outcome, Err(Failure::Busy));
    clock.0.store(1000, Ordering::Relaxed);
    assert_eq!(sandbox.run(&probe, burn("allow")).await.outcome, Ok(Verdict::Allow));
    // That call returned what it did not use, so the bucket lacks only what it burned: the next
    // call waits for that much, not for a whole second.
    assert_eq!(sandbox.run(&probe, burn("allow")).await.outcome, Err(Failure::Busy));
    clock.0.store(1100, Ordering::Relaxed);
    assert_eq!(sandbox.run(&probe, burn("allow")).await.outcome, Ok(Verdict::Allow));
}

fn gate() -> (Box<Gate>, Arc<Notify>, Arc<Semaphore>) {
    let (entered, open) = (Arc::new(Notify::new()), Arc::new(Semaphore::new(0)));
    (
        Box::new(Gate {
            entered: Arc::clone(&entered),
            open: Arc::clone(&open),
        }),
        entered,
        open,
    )
}

/// Spec p4/11 → One call: with every slot taken a call waits `wasm.slot-wait-ms`, then is `busy`.
#[tokio::test]
async fn pool_exhaustion_waits_then_busy() {
    let (sandbox, _) = small(1, Epoch::Manual);
    let probe = probe(&sandbox);
    let (host, entered, open) = gate();
    let holder = {
        let (sandbox, probe) = (Arc::clone(&sandbox), Arc::clone(&probe));
        tokio::spawn(async move {
            sandbox
                .run(
                    &probe,
                    Call {
                        host,
                        ..call("get", "things|1")
                    },
                )
                .await
        })
    };
    entered.notified().await;
    assert_eq!(sandbox.in_use(), 1);
    let waiting = Call {
        share: Share {
            slot_wait_ms: 50,
            ..Share::of(tenant(2))
        },
        ..call("allow", "")
    };
    let report = sandbox.run(&probe, waiting).await;
    assert_eq!(report.outcome, Err(Failure::Busy));
    assert!(report.pool_wait >= Duration::from_millis(50), "{:?}", report.pool_wait);
    // A call that is waiting gets the slot when it frees.
    let patient = {
        let (sandbox, probe) = (Arc::clone(&sandbox), Arc::clone(&probe));
        tokio::spawn(async move {
            sandbox
                .run(
                    &probe,
                    Call {
                        share: Share {
                            slot_wait_ms: 2000,
                            ..Share::of(tenant(2))
                        },
                        ..call("allow", "")
                    },
                )
                .await
        })
    };
    tokio::time::sleep(Duration::from_millis(20)).await;
    open.add_permits(1);
    assert_eq!(said(&holder.await.unwrap()), "none");
    assert_eq!(patient.await.unwrap().outcome, Ok(Verdict::Allow));
    assert_eq!(sandbox.in_use(), 0);
}

/// Spec p4/11 → Limits: a tenant's calls past its share wait, then are `busy`, with slots free.
#[tokio::test]
async fn tenant_concurrency_waits_then_busy() {
    let (sandbox, _) = small(4, Epoch::Manual);
    let probe = probe(&sandbox);
    let share = Share {
        max_concurrent: 1,
        slot_wait_ms: 20,
        ..Share::of(tenant(5))
    };
    let (host, entered, open) = gate();
    let holder = {
        let (sandbox, probe) = (Arc::clone(&sandbox), Arc::clone(&probe));
        tokio::spawn(async move {
            sandbox
                .run(
                    &probe,
                    Call {
                        host,
                        share,
                        ..call("get", "things|1")
                    },
                )
                .await
        })
    };
    entered.notified().await;
    assert_eq!(
        sandbox
            .run(
                &probe,
                Call {
                    share,
                    ..call("allow", "")
                }
            )
            .await
            .outcome,
        Err(Failure::Busy)
    );
    // The pool has room: another tenant runs.
    assert_eq!(
        sandbox
            .run(
                &probe,
                Call {
                    share: Share::of(tenant(6)),
                    ..call("allow", "")
                }
            )
            .await
            .outcome,
        Ok(Verdict::Allow)
    );
    open.add_permits(1);
    holder.await.unwrap();
    assert_eq!(
        sandbox
            .run(
                &probe,
                Call {
                    share,
                    ..call("allow", "")
                }
            )
            .await
            .outcome,
        Ok(Verdict::Allow)
    );
}

/// Spec p4/11 D4: the deadline ends a guest stalled in a host call; it is checked when the read
/// returns, and the read is never abandoned.
#[tokio::test]
async fn the_deadline_stops_a_guest_stalled_in_a_host_call() {
    let (sandbox, _) = small(1, Epoch::Manual);
    let probe = probe(&sandbox);
    let (host, entered, open) = gate();
    let mut stalled = Call {
        host,
        ..call("get", "things|1")
    };
    stalled.limits.deadline = Duration::from_millis(30);
    let running = {
        let (sandbox, probe) = (Arc::clone(&sandbox), Arc::clone(&probe));
        tokio::spawn(async move { sandbox.run(&probe, stalled).await })
    };
    entered.notified().await;
    // Three ticks are the 30 ms. The read is still in flight: nothing ends yet.
    for _ in 0..3 {
        sandbox.tick();
    }
    tokio::time::sleep(Duration::from_millis(20)).await;
    assert!(!running.is_finished());
    open.add_permits(1);
    let report = running.await.unwrap();
    assert_eq!(report.outcome, Err(Failure::Deadline));
    assert!(Failure::Deadline.transient());
    // The same read inside its deadline answers.
    let (host, entered, open) = gate();
    let running = {
        let (sandbox, probe) = (Arc::clone(&sandbox), Arc::clone(&probe));
        tokio::spawn(async move {
            sandbox
                .run(
                    &probe,
                    Call {
                        host,
                        ..call("get", "things|1")
                    },
                )
                .await
        })
    };
    entered.notified().await;
    sandbox.tick();
    open.add_permits(1);
    assert_eq!(said(&running.await.unwrap()), "none");
}

/// Spec p4/11 → Guests run on their own threads: a looping guest gives its worker back at every
/// epoch tick, and traps when its deadline passes. The test advances the epoch by hand.
#[tokio::test]
async fn a_looping_guest_yields_at_every_epoch() {
    let (sandbox, _) = small(1, Epoch::Manual);
    let probe = probe(&sandbox);
    let mut looping = call("loop", "");
    looping.limits.fuel = caps::FUEL;
    looping.share.fuel_per_second = caps::FUEL_PER_SECOND_PER_TENANT;
    looping.limits.deadline = Duration::from_millis(50);
    let running = {
        let (sandbox, probe) = (Arc::clone(&sandbox), Arc::clone(&probe));
        tokio::spawn(async move { sandbox.run(&probe, looping).await })
    };
    // Without a tick the guest never yields and never ends.
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(sandbox.yields(), 0);
    assert!(!running.is_finished());
    // Each of the first four ticks is one yield.
    for tick in 1..=4u64 {
        sandbox.tick();
        for _ in 0..500 {
            if sandbox.yields() == tick {
                break;
            }
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
        assert_eq!(sandbox.yields(), tick);
        assert!(!running.is_finished());
    }
    // The fifth is the deadline.
    sandbox.tick();
    let report = running.await.unwrap();
    assert_eq!(report.outcome, Err(Failure::Deadline));
    assert_eq!(sandbox.yields(), 4);
    // An epoch tick is no host call: it burns no fuel and counts toward no limit.
    assert_eq!(report.host_calls, 0);
    assert!(report.fuel_used < caps::FUEL);
}

/// Spec p4/11 → Guests run on their own threads: a looping guest never holds up the caller's
/// runtime, and other guests still run.
#[tokio::test]
async fn a_looping_guest_delays_no_one_else() {
    let (sandbox, probe) = shared();
    let mut looping = Call {
        share: patient(8),
        ..call("loop", "")
    };
    looping.limits.fuel = 2_000_000_000;
    let (looped, allowed) = tokio::join!(sandbox.run(&probe, looping), async {
        let mut allowed = 0;
        for _ in 0..20 {
            if sandbox
                .run(
                    &probe,
                    Call {
                        share: patient(9),
                        ..call("allow", "")
                    },
                )
                .await
                .outcome
                == Ok(Verdict::Allow)
            {
                allowed += 1;
            }
        }
        allowed
    });
    assert_eq!(looped.outcome, Err(Failure::Fuel));
    assert_eq!(allowed, 20);
}

/// Spec p4/11 D8: a worst-case component at the static caps compiles on one thread within a set
/// time. Cranelift takes no deadline; the caps bound its input.
#[tokio::test]
#[ignore = "nightly: compiles 4 MiB of code"]
async fn a_worst_case_component_at_the_caps_compiles_within_budget() {
    // Functions of about 1 KiB of straight-line arithmetic each, as many as fit the default code
    // cap of 4 MiB.
    let body: String = (0..120)
        .map(|n| format!("(local.set 0 (i32.add (i32.mul (local.get 0) (i32.const {n})) (i32.const 7)))"))
        .collect();
    let component = |count: usize| {
        let functions: String = (0..count)
            .map(|_| format!("(func (param i32) (result i32) {body} (local.get 0))"))
            .collect();
        wat_component(&format!(
            r#"(memory (export "memory") 2) {functions} (func (export "kn:extension/hooks@1.0.0#before-save") (param i32) (result i32) (i32.const 0))"#
        ))
    };
    let sample = check(&component(100), &Declared::component(WORLDS[0])).unwrap();
    let count = usize::try_from((4 << 20) * 100 / sample.code_bytes).unwrap() - 8;
    let bytes = component(count);
    let checked = check(&bytes, &Declared::component(WORLDS[0])).unwrap();
    assert!(
        checked.code_bytes > 4_000_000 && checked.code_bytes <= 4 << 20,
        "{}",
        checked.code_bytes
    );
    let (sandbox, _) = shared();
    let started = std::time::Instant::now();
    let pooled = Arc::clone(&sandbox);
    let code = sandbox
        .on_compile_pool(move || pooled.compile(&bytes, &sha256(&bytes), &Declared::component(WORLDS[0])))
        .await
        .unwrap()
        .unwrap();
    assert!(started.elapsed() < Duration::from_secs(60), "{:?}", started.elapsed());
    assert_eq!(sandbox.run(&code, call("allow", "")).await.outcome, Ok(Verdict::Allow));
}

#[test]
fn the_write_counts_its_bytes() {
    let write = write("allow", "{}");
    let expected =
        "allow".len() + 36 + "things".len() + 36 + 23 + 23 + "name".len() + 36 + "API".len() + "en-GB".len() + 27 + 2;
    assert_eq!(write.bytes(), expected);
    assert_eq!(NOW.as_micros(), 1_794_216_600_123_456);
    assert!(PROBE.len() < 1 << 20);
}

/// Old writes and new previews use the same component ABI, with per-call request context.
#[tokio::test(flavor = "multi_thread")]
async fn a_hook_reads_the_dry_run_flag() {
    let (sandbox, _) = shared();
    let code = probe(&sandbox);
    for (dry_run, note) in [(true, "preview"), (false, "committed")] {
        let input = Call {
            dry_run,
            ..call("dry-run", "")
        };
        let report = sandbox.run(&code, input).await;
        assert_eq!(
            report.outcome,
            Ok(Verdict::Change(
                serde_json::json!({"note": note}).as_object().unwrap().clone()
            ))
        );
    }
}
