use crate::tests::{call, run, said, shared};
use crate::*;

/// Spec p4/11 C10: no directory is preopened, so no path can be opened or written.
#[tokio::test]
async fn the_file_system_has_no_preopens() {
    let report = run("fs", "/etc/passwd").await;
    let said = said(&report);
    assert!(
        !said.contains("entries") && !said.contains("opened") && !said.contains("written"),
        "{said}"
    );
    assert!(
        said.starts_with("root=") && said.contains(" open=") && said.contains(" write="),
        "{said}"
    );
}

/// Spec p4/11 C10: no variables, no arguments, no working directory.
#[tokio::test]
async fn environment_and_arguments_are_empty() {
    // The host gives no working directory; `/` is the guest's own libc default, and it opens
    // nothing (`the_file_system_has_no_preopens`).
    assert_eq!(said(&run("env", "").await), "vars=0 args=0 cwd=/");
}

/// Spec p4/11 → Install checks: stdout and stderr are `log` lines at `info` and `warn`, under the
/// same caps.
#[tokio::test]
async fn stdout_becomes_capped_log_lines() {
    let report = run("stdout", "").await;
    assert_eq!(report.outcome, Ok(Verdict::Allow));
    let lines: Vec<(Level, &str)> = report.logs.iter().map(|l| (l.level, l.message.as_str())).collect();
    assert_eq!(
        lines,
        [
            (Level::Info, "to stdout"),
            (Level::Warn, "to stderr"),
            (Level::Warn, "no newline")
        ]
    );

    let flood = run("stdout-flood", "500").await;
    assert_eq!(flood.outcome, Ok(Verdict::Allow));
    assert_eq!(flood.logs.len(), 21);
    assert_eq!(flood.logs[19].message, "line 19");
    assert_eq!(
        (flood.logs[20].level, flood.logs[20].message.as_str()),
        (Level::Warn, "truncated")
    );
    assert_eq!(flood.logs_dropped, 480);
}

/// Spec p4/11 → Host functions: `log.write` keeps `wasm.log.max-lines` lines and
/// `wasm.log.max-bytes` bytes; the rest is dropped and one `truncated` line says so.
#[tokio::test]
async fn log_caps_lines_and_bytes() {
    let report = run("log", "").await;
    let lines: Vec<(Level, &str)> = report.logs.iter().map(|l| (l.level, l.message.as_str())).collect();
    assert_eq!(lines, [(Level::Debug, "a debug line"), (Level::Error, "an error line")]);
    assert_eq!(report.logs_dropped, 0);

    let flood = run("log-flood", "25").await;
    assert_eq!(flood.logs.len(), 21);
    assert_eq!(flood.logs[20].message, "truncated");
    assert_eq!(flood.logs_dropped, 5);

    // One line past the byte cap is cut to it, and only those bytes are copied.
    let big = run("log-big", "100000").await;
    assert_eq!(big.outcome, Ok(Verdict::Allow));
    assert_eq!(big.logs[0].message.len(), 8192);
    assert_eq!(big.logs.last().unwrap().message, "truncated");

    // No lines kept at all.
    let (sandbox, probe) = shared();
    let mut quiet = call("log-flood", "3");
    quiet.limits.log_lines = 0;
    let report = sandbox.run(&probe, quiet).await;
    assert_eq!(report.outcome, Ok(Verdict::Allow));
    assert_eq!((report.logs.len(), report.logs_dropped), (1, 3));
}

/// Spec p4/11 D6, C14: the wall clock is the write's instant, at microseconds; the monotonic
/// clock does not move, even across a sleep.
#[tokio::test]
async fn clocks_read_the_write_time() {
    let started = std::time::Instant::now();
    let report = run("clock", "").await;
    // 2026-11-09T09:30:00.123456Z, in microseconds; the guest slept an hour in between.
    assert_eq!(said(&report), "wall=1794216600123456 again=1794216600123456 elapsed=0");
    assert!(started.elapsed() < std::time::Duration::from_secs(60));
}

/// Spec p4/11 D6: a sleep returns at once, so a guest that sleeps in a loop burns fuel and ends
/// on it (or on its host calls), never on the clock.
#[tokio::test]
async fn a_sleep_burns_fuel_and_never_waits() {
    let report = run("sleep-loop", "").await;
    let failure = report.outcome.unwrap_err();
    assert!(matches!(failure, Failure::Fuel | Failure::CallLimit), "{failure:?}");
    assert!(!failure.transient());
    assert!(report.host_calls > 100, "{}", report.host_calls);
}

/// Spec p4/11 → Determinism: randomness is real, fresh on every call.
#[tokio::test]
async fn randomness_differs_per_call() {
    let (a, b, c) = (
        said(&run("random", "").await),
        said(&run("random", "").await),
        said(&run("random", "").await),
    );
    assert_eq!(a.len(), 32);
    assert!(a != b && b != c && a != c, "{a} {b} {c}");
    // Within one call, too.
    assert_ne!(a[..16], a[16..]);
}

/// Spec p4/11 → Determinism: an arithmetic NaN is the canonical one on every CPU.
#[tokio::test]
async fn nan_is_canonical() {
    assert_eq!(said(&run("nan", "").await), "7fc00000 7ff8000000000000");
}

#[tokio::test]
async fn exit_ends_the_call_as_a_trap() {
    let report = run("exit", "").await;
    assert_eq!(report.outcome, Err(Failure::Trap));
    assert_eq!(report.trap, Some("exit"));
}
