#![allow(clippy::unwrap_used, clippy::expect_used)]

//! The render entry point's tests (kn-dev spec p6/12 §6, C18 and C21). They run the render probe
//! (`tests/render-guest`, vendored as the core module `tests/render-probe.wasm` and made a
//! component here), and the write probe for what a render guest must not be.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use uuid::Uuid;

use super::*;
use crate::{Bootstrap, Epoch, SystemClock};

const RENDER_PROBE: &[u8] = include_bytes!("../../tests/render-probe.wasm");
const RENDER_PROBE_SHA256: &str = include_str!("../../tests/render-probe.wasm.sha256");

static NEXT_TENANT: AtomicU64 = AtomicU64::new(0);

/// A tenant no other test uses: admission is per process, and tests run side by side.
fn tenant() -> Uuid {
    Uuid::from_u128(2_000_000 + u128::from(NEXT_TENANT.fetch_add(1, Ordering::Relaxed)))
}

/// The render probe as a component: what the build tool does to the document renderer.
fn component() -> Arc<[u8]> {
    static COMPONENT: OnceLock<Arc<[u8]>> = OnceLock::new();
    COMPONENT
        .get_or_init(|| {
            let encoded = wit_component::ComponentEncoder::default()
                .module(RENDER_PROBE)
                .unwrap()
                .validate(true)
                .encode()
                .unwrap();
            Arc::from(encoded)
        })
        .clone()
}

fn bootstrap() -> Bootstrap {
    Bootstrap {
        pool_slots: 2,
        threads: 1,
        compile_threads: 1,
        memory_mib: 256,
        render_slots: 2,
        preview_slots: 2,
        render_memory_mib: 2048,
        script_slots: 2,
    }
}

async fn sandbox_with(bootstrap: &Bootstrap) -> (Arc<Sandbox>, Arc<Renderer>) {
    let sandbox = Sandbox::start_with(bootstrap, Epoch::Thread, Arc::new(SystemClock::default())).unwrap();
    let renderer = sandbox.compile_renderer(component()).await.unwrap();
    (sandbox, renderer)
}

fn request(template: &str) -> Request {
    Request {
        template: template.to_owned(),
        values: r#"{"root":{}}"#.to_owned(),
        fonts: vec![Font {
            family: "sans".to_owned(),
            data: vec![1; 10],
        }],
        assets: vec![Asset {
            key: "logo".to_owned(),
            media_type: "image/png".to_owned(),
            data: vec![2; 20],
        }],
        locale: "nl-NL".to_owned(),
        time_zone: "Europe/Amsterdam".to_owned(),
        now: "2026-11-24T10:00:00+01:00".to_owned(),
        output: OutputKind::Pdf(PdfOptions {
            viewer_pages: 0,
            dpi: 96,
        }),
    }
}

fn limits() -> RenderLimits {
    RenderLimits::effective(&RenderSettings::default())
}

fn share(tenant: Uuid) -> RenderShare {
    RenderShare {
        tenant,
        max_concurrent: 8,
        slot_wait_ms: 2000,
    }
}

fn call(template: &str) -> RenderCall {
    RenderCall {
        kind: RenderKind::Generate,
        request: request(template),
        limits: limits(),
        share: share(tenant()),
    }
}

fn pdf(report: &RenderReport) -> String {
    match &report.outcome {
        Ok(output) => String::from_utf8(output.pdf.clone().unwrap()).unwrap(),
        other => panic!("the probe did not answer: {other:?}"),
    }
}

/// Waits until `done`, at most `within`.
async fn until(within: Duration, done: impl Fn() -> bool) -> bool {
    let end = Instant::now() + within;
    while Instant::now() < end {
        if done() {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(2)).await;
    }
    done()
}

#[test]
fn the_render_probe_is_the_vendored_build() {
    let actual: String = sha256(RENDER_PROBE).iter().map(|b| format!("{b:02x}")).collect();
    assert_eq!(actual, RENDER_PROBE_SHA256.trim(), "run tests/render-guest/build.sh");
}

/// C18: a render guest lists no import, and the check counts none.
#[tokio::test]
async fn the_renderer_lists_no_imports() {
    let code = component();
    assert_eq!(imports(&code).unwrap(), Vec::<String>::new());
    check(&code).unwrap();
    let (_, renderer) = sandbox_with(&bootstrap()).await;
    assert_eq!(renderer.digest(), &sha256(&code));
}

/// C18: a guest with any import never runs as a renderer: the check refuses it, and the empty
/// linker refuses it even when the check is skipped.
#[tokio::test]
async fn a_render_guest_with_any_import_fails_to_instantiate() {
    let probe = crate::tests::PROBE;
    let refusal = check(probe).unwrap_err();
    assert_eq!(refusal.code, crate::check::Code::ImportNotAllowed, "{refusal}");
    assert!(!imports(probe).unwrap().is_empty());
    let sandbox = Sandbox::start_with(&bootstrap(), Epoch::Thread, Arc::new(SystemClock::default())).unwrap();
    let error = sandbox.compile_renderer(Arc::from(probe)).await.unwrap_err();
    assert!(error.contains("imports"), "{error}");
    let error = sandbox.build_renderer(probe).unwrap_err();
    assert!(error.contains("imports"), "{error}");
    // A core module is no component.
    assert_eq!(
        check(RENDER_PROBE).unwrap_err().code,
        crate::check::Code::ComponentInvalid
    );
}

/// C18: the request crosses whole, and the output comes back.
#[tokio::test]
async fn a_request_crosses_and_an_output_comes_back() {
    let (sandbox, renderer) = sandbox_with(&bootstrap()).await;
    let report = sandbox.render(&renderer, call("echo")).await;
    assert_eq!(
        pdf(&report),
        r#"{"root":{}}|sans=10|logo=20|nl-NL|Europe/Amsterdam|2026-11-24T10:00:00+01:00"#
    );
    assert!(report.fuel_used > 0);
    assert!(report.memory_peak > 0);
    let mut preview = call("pages:3");
    preview.kind = RenderKind::Preview;
    preview.request.output = OutputKind::Preview(PreviewOptions {
        pages: vec![1, 2, 3],
        dpi: 72,
    });
    let output = sandbox.render(&renderer, preview).await.outcome.unwrap();
    assert_eq!(output.page_count, 3);
    assert_eq!(output.pages.iter().map(|p| p.number).collect::<Vec<_>>(), [1, 2, 3]);
    assert_eq!(output.values[0].pointer, "/body/0");
    assert_eq!(
        output.warnings,
        [
            Warning {
                code: WarningCode::MissingGlyphs,
                count: 2
            },
            Warning {
                code: WarningCode::CellOverflow,
                count: 3
            }
        ]
    );
    let placed = &output.boxes[0];
    assert_eq!((placed.pointer.as_str(), placed.page), ("/body/1", 2));
    assert_eq!((placed.x, placed.y, placed.width, placed.height), (1.0, 2.0, 3.0, 4.5));
    assert_eq!(
        output.overflows.iter().map(|o| o.reason.as_str()).collect::<Vec<_>>(),
        ["cell", "margin", "page"]
    );
}

/// C18: the same request gives the same bytes and spends the same fuel.
#[tokio::test]
async fn same_request_same_bytes_and_fuel() {
    let (sandbox, renderer) = sandbox_with(&bootstrap()).await;
    let first = sandbox.render(&renderer, call("echo")).await;
    let second = sandbox.render(&renderer, call("echo")).await;
    assert_eq!(first.outcome, second.outcome);
    assert_eq!(first.fuel_used, second.fuel_used);
}

/// C18: the guest's closed error crosses, with its pointer and no text.
#[tokio::test]
async fn a_guest_error_crosses_closed() {
    let (sandbox, renderer) = sandbox_with(&bootstrap()).await;
    let report = sandbox.render(&renderer, call("fail")).await;
    assert_eq!(
        report.outcome,
        Err(RenderFailure::Guest(RenderError {
            kind: ErrorKind::Layout,
            pointer: Some("/body/0".to_owned())
        }))
    );
    // A panic is a trap, never its message.
    let report = sandbox.render(&renderer, call("nothing-of-the-sort")).await;
    assert_eq!(report.outcome, Err(RenderFailure::Trap));
}

/// C21: each per-render limit ends a render with its own failure.
#[tokio::test]
async fn every_limit_ends_a_render_with_its_failure() {
    let (sandbox, renderer) = sandbox_with(&bootstrap()).await;
    let with = |template: &str, settings: RenderSettings| RenderCall {
        limits: RenderLimits::effective(&settings),
        ..call(template)
    };
    let base = RenderSettings::default();

    let fuel = sandbox
        .render(
            &renderer,
            with(
                "spin",
                RenderSettings {
                    fuel: caps::RENDER_FUEL.0,
                    deadline_ms: caps::RENDER_DEADLINE_MS.1,
                    ..base
                },
            ),
        )
        .await;
    assert_eq!(fuel.outcome, Err(RenderFailure::Fuel));
    assert_eq!(fuel.fuel_used, caps::RENDER_FUEL.0);

    let started = Instant::now();
    let deadline = sandbox
        .render(
            &renderer,
            with(
                "spin",
                RenderSettings {
                    fuel: caps::RENDER_FUEL.1,
                    deadline_ms: 200,
                    ..base
                },
            ),
        )
        .await;
    assert_eq!(deadline.outcome, Err(RenderFailure::Deadline));
    assert!(started.elapsed() < Duration::from_secs(2), "{:?}", started.elapsed());

    let memory = sandbox
        .render(&renderer, with("grow:100", RenderSettings { memory_mib: 64, ..base }))
        .await;
    assert_eq!(memory.outcome, Err(RenderFailure::Memory));
    let grown = sandbox.render(&renderer, with("grow:100", base)).await;
    assert_eq!(grown.outcome.unwrap().page_count, 100);
    assert!(grown.memory_peak >= 100 << 20);

    let stack = sandbox.render(&renderer, with("recurse", base)).await;
    assert_eq!(stack.outcome, Err(RenderFailure::Stack));

    let output = sandbox
        .render(
            &renderer,
            with(
                "big:2000000",
                RenderSettings {
                    max_output_bytes: caps::RENDER_OUTPUT_BYTES.0,
                    ..base
                },
            ),
        )
        .await;
    assert_eq!(output.outcome, Err(RenderFailure::OutputTooLarge));

    let mut large = with(
        "echo",
        RenderSettings {
            max_input_bytes: caps::RENDER_INPUT_BYTES.0,
            ..base
        },
    );
    large.request.values = "x".repeat(2 << 20);
    let input = sandbox.render(&renderer, large).await;
    assert_eq!(input.outcome, Err(RenderFailure::InputTooLarge));
    assert_eq!(input.fuel_used, 0);
}

fn form_request(items: &str) -> FormRequest {
    FormRequest {
        source: vec![0; 100],
        items: items.to_owned(),
        signature: Some(vec![1; 7]),
        fonts: request("").fonts,
        locale: "en_US".to_owned(),
        now: "2026-12-28T10:00:00+01:00".to_owned(),
        title: "Certificate".to_owned(),
        output: OutputKind::Pdf(PdfOptions {
            viewer_pages: 0,
            dpi: 96,
        }),
    }
}

fn call_of<R>(request: R, settings: RenderSettings) -> RenderCall<R> {
    RenderCall {
        kind: RenderKind::Preview,
        request,
        limits: RenderLimits::effective(&settings),
        share: share(tenant()),
    }
}

fn report_request(report: &str) -> ReportRequest {
    ReportRequest {
        report: report.to_owned(),
        fonts: request("").fonts,
        now: "2026-12-28T10:00:00+01:00".to_owned(),
        output: OutputKind::Pdf(PdfOptions {
            viewer_pages: 0,
            dpi: 96,
        }),
    }
}

/// Spec p11/05 R3: a report crosses whole, and its render keeps the limits of every other.
#[tokio::test]
async fn a_report_crosses_and_keeps_the_limits() {
    let (sandbox, renderer) = sandbox_with(&bootstrap()).await;
    let base = RenderSettings::default();
    let run = async |report: &str, settings| {
        let call = call_of(report_request(report), settings);
        sandbox.render_report(&renderer, call).await.outcome
    };
    let output = run("echo", base).await.unwrap();
    assert_eq!(output.pdf.unwrap(), b"1|2026-12-28T10:00:00+01:00");
    assert_eq!((output.page_count, output.pages.len()), (3, 1));
    assert_eq!(output.warnings[0].count, 1);
    let layout = RenderError {
        kind: ErrorKind::Layout,
        pointer: None,
    };
    assert_eq!(run("no such", base).await, Err(RenderFailure::Guest(layout)));
    let small = RenderSettings {
        max_input_bytes: caps::RENDER_INPUT_BYTES.0,
        max_output_bytes: caps::RENDER_OUTPUT_BYTES.0,
        ..base
    };
    assert_eq!(run("big", small).await, Err(RenderFailure::OutputTooLarge));
    assert_eq!(
        run(&"x".repeat(2 << 20), small).await,
        Err(RenderFailure::InputTooLarge)
    );
    let short = RenderSettings {
        deadline_ms: 200,
        ..base
    };
    assert_eq!(run("spin", short).await, Err(RenderFailure::Deadline));
}

/// Spec p6/17 R27: a form request and an inspected PDF cross whole, and so do their answers and
/// their closed errors.
#[tokio::test]
async fn a_form_and_an_inspection_cross() {
    let (sandbox, renderer) = sandbox_with(&bootstrap()).await;
    let base = RenderSettings::default();
    let report = sandbox
        .render_form(&renderer, call_of(form_request("echo"), base))
        .await;
    assert!(report.fuel_used > 0 && report.memory_peak > 0);
    let output = report.outcome.unwrap();
    assert_eq!(
        String::from_utf8(output.pdf.unwrap()).unwrap(),
        "100|Some(7)|1|en_US|2026-12-28T10:00:00+01:00|Certificate"
    );
    assert_eq!((output.page_count, output.pages.len()), (2, 1));
    assert_eq!(output.overflow, ["name", "city"]);
    assert_eq!(output.warnings[0].count, 1);
    let active = sandbox
        .render_form(&renderer, call_of(form_request("active"), base))
        .await;
    let guest = |kind| RenderFailure::Guest(RenderError { kind, pointer: None });
    assert_eq!(active.outcome, Err(guest(ErrorKind::Active)));

    let inspection = sandbox
        .inspect(&renderer, call_of(b"echo".to_vec(), base))
        .await
        .outcome
        .unwrap();
    assert_eq!(
        inspection,
        Inspection {
            pages: vec![PageSize {
                width: 612.0,
                height: 792.5
            }],
            fields: vec![PdfField {
                name: "form[0].status".to_owned(),
                label: Some("Status".to_owned()),
                kind: PdfFieldKind::Radio,
                max_length: Some(9),
                required: true,
                read_only: false,
                multiline: true,
                options: vec!["a".to_owned()],
                widgets: vec![Widget {
                    page: Some(1),
                    x: 1.0,
                    y: 2.0,
                    width: 3.0,
                    height: 4.5,
                    on_value: Some("1".to_owned()),
                    border: WidgetBorder::Comb,
                }],
            }],
        }
    );
    let damaged = sandbox.inspect(&renderer, call_of(b"%PDF".to_vec(), base)).await;
    assert_eq!(damaged.outcome, Err(guest(ErrorKind::Source)));
}

/// Spec p6/17 R27: both exports run under every limit of a render, and take its slots.
#[tokio::test]
async fn a_form_and_an_inspection_have_a_renders_limits() {
    let (sandbox, renderer) = sandbox_with(&bootstrap()).await;
    let short = RenderSettings {
        fuel: caps::RENDER_FUEL.1,
        deadline_ms: 200,
        ..RenderSettings::default()
    };
    let small = RenderSettings {
        max_input_bytes: caps::RENDER_INPUT_BYTES.0,
        max_output_bytes: caps::RENDER_OUTPUT_BYTES.0,
        ..RenderSettings::default()
    };
    let form = |items: &str, settings| call_of(form_request(items), settings);
    let pdf = |bytes: &[u8], settings| call_of(bytes.to_vec(), settings);

    let spin = sandbox.render_form(&renderer, form("spin", short)).await;
    assert_eq!(spin.outcome, Err(RenderFailure::Deadline));
    let spin = sandbox.inspect(&renderer, pdf(b"spin", short)).await;
    assert_eq!(spin.outcome, Err(RenderFailure::Deadline));
    let stack = sandbox.inspect(&renderer, pdf(b"recurse", small)).await;
    assert_eq!(stack.outcome, Err(RenderFailure::Stack));

    let big = sandbox.render_form(&renderer, form("big", small)).await;
    assert_eq!(big.outcome, Err(RenderFailure::OutputTooLarge));
    let big = sandbox.inspect(&renderer, pdf(b"big", small)).await;
    assert_eq!(big.outcome, Err(RenderFailure::OutputTooLarge));

    // The source and the signature count towards the input together.
    let mut large = form("echo", small);
    large.request.source = vec![0; 600 << 10];
    large.request.signature = Some(vec![0; 600 << 10]);
    let large = sandbox.render_form(&renderer, large).await;
    assert_eq!((large.outcome, large.fuel_used), (Err(RenderFailure::InputTooLarge), 0));
    let large = sandbox.inspect(&renderer, pdf(&[0; 2 << 20], small)).await;
    assert_eq!((large.outcome, large.fuel_used), (Err(RenderFailure::InputTooLarge), 0));

    // A form that runs holds its kind's slot and its memory; dropped, it frees both.
    let long = RenderSettings {
        deadline_ms: 20_000,
        ..short
    };
    let running = sandbox.render_form(&renderer, form("spin", long));
    let held = async {
        assert!(
            until(Duration::from_secs(5), || sandbox.renders_running(RenderKind::Preview)
                == 1)
            .await
        );
        assert_eq!(sandbox.render_memory_in_use(), 384 << 20);
    };
    tokio::select! {
        _ = running => panic!("the spin ended by itself"),
        () = held => {}
    }
    assert!(until(Duration::from_secs(1), || sandbox.render_memory_in_use() == 0).await);
    assert_eq!(sandbox.renders_running(RenderKind::Preview), 0);
}

/// C21: every setting is clamped by its hard cap and its floor.
#[test]
fn render_settings_are_clamped_by_their_caps() {
    let high = RenderLimits::effective(&RenderSettings {
        fuel: u64::MAX,
        memory_mib: u64::MAX,
        deadline_ms: u64::MAX,
        max_input_bytes: u64::MAX,
        max_output_bytes: u64::MAX,
    });
    assert_eq!(high.fuel, caps::RENDER_FUEL.1);
    assert_eq!(high.memory_bytes, caps::SLOT_MEMORY_BYTES);
    assert_eq!(high.deadline, Duration::from_millis(caps::RENDER_DEADLINE_MS.1));
    assert_eq!(high.input_bytes as u64, caps::RENDER_INPUT_BYTES.1);
    assert_eq!(high.output_bytes as u64, caps::RENDER_OUTPUT_BYTES.1);
    let low = RenderLimits::effective(&RenderSettings {
        fuel: 0,
        memory_mib: 0,
        deadline_ms: 0,
        max_input_bytes: 0,
        max_output_bytes: 0,
    });
    assert_eq!(low.fuel, caps::RENDER_FUEL.0);
    assert_eq!(low.memory_bytes as u64, caps::RENDER_MEMORY_MIB.0 << 20);
    assert_eq!(low.deadline, Duration::from_millis(caps::RENDER_DEADLINE_MS.0));
    // The defaults C39 set.
    let defaults = limits();
    assert_eq!(defaults.fuel, 80_000_000_000);
    assert_eq!(defaults.memory_bytes, 384 << 20);
    // A tenant's share is at most half of a kind's slots.
    let wide = RenderShare {
        tenant: tenant(),
        max_concurrent: 100,
        slot_wait_ms: u64::MAX,
    };
    assert_eq!(
        (wide.concurrency(2), wide.concurrency(3), wide.concurrency(8)),
        (1, 2, 4)
    );
    assert_eq!(wide.slot_wait(), Duration::from_millis(caps::RENDER_SLOT_WAIT_MS));
}

fn spinning(tenant: Uuid, kind: RenderKind, deadline_ms: u64) -> RenderCall {
    RenderCall {
        kind,
        request: request("spin"),
        limits: RenderLimits::effective(&RenderSettings {
            fuel: caps::RENDER_FUEL.1,
            deadline_ms,
            ..RenderSettings::default()
        }),
        share: share(tenant),
    }
}

/// C21: a render takes no write hook's pool slot and none of `KN_WASM_MEMORY_MIB`.
#[tokio::test]
async fn renders_never_draw_on_the_write_shares() {
    let (sandbox, renderer) = sandbox_with(&bootstrap()).await;
    let running = {
        let (sandbox, renderer) = (Arc::clone(&sandbox), Arc::clone(&renderer));
        tokio::spawn(async move {
            sandbox
                .render(&renderer, spinning(tenant(), RenderKind::Generate, 500))
                .await
        })
    };
    assert!(
        until(Duration::from_secs(5), || sandbox.renders_running(RenderKind::Generate)
            == 1)
        .await
    );
    assert_eq!((sandbox.in_use(), sandbox.memory_in_use()), (0, 0));
    assert_eq!(sandbox.render_memory_in_use(), 384 << 20);
    assert_eq!(running.await.unwrap().outcome, Err(RenderFailure::Deadline));
    assert_eq!(sandbox.render_memory_in_use(), 0);
}

/// C21: renders run on their own threads: a write hook runs while every render thread spins.
#[tokio::test]
async fn renders_run_on_their_own_threads() {
    let (sandbox, renderer) = sandbox_with(&bootstrap()).await;
    let probe = crate::tests::probe(&sandbox);
    let spins: Vec<_> = [
        RenderKind::Generate,
        RenderKind::Generate,
        RenderKind::Preview,
        RenderKind::Preview,
    ]
    .into_iter()
    .map(|kind| {
        let (sandbox, renderer) = (Arc::clone(&sandbox), Arc::clone(&renderer));
        tokio::spawn(async move { sandbox.render(&renderer, spinning(tenant(), kind, 3000)).await })
    })
    .collect();
    assert!(
        until(Duration::from_secs(5), || {
            sandbox.renders_running(RenderKind::Generate) == 2 && sandbox.renders_running(RenderKind::Preview) == 2
        })
        .await
    );
    let started = Instant::now();
    let report = sandbox.run(&probe, crate::tests::call("allow", "")).await;
    assert_eq!(report.outcome, Ok(crate::Verdict::Allow));
    assert!(started.elapsed() < Duration::from_secs(2), "{:?}", started.elapsed());
    for spin in spins {
        spin.abort();
    }
}

/// C21: a render takes its whole memory at admission; past the budget it waits, then is busy,
/// and never fails mid-call.
#[tokio::test]
async fn admission_takes_the_whole_memory() {
    let (sandbox, renderer) = sandbox_with(&Bootstrap {
        render_memory_mib: 512,
        ..bootstrap()
    })
    .await;
    let first = {
        let (sandbox, renderer) = (Arc::clone(&sandbox), Arc::clone(&renderer));
        tokio::spawn(async move {
            sandbox
                .render(&renderer, spinning(tenant(), RenderKind::Generate, 1000))
                .await
        })
    };
    assert!(until(Duration::from_secs(5), || sandbox.render_memory_in_use() == 384 << 20).await);
    let mut second = call("echo");
    second.share.slot_wait_ms = 50;
    let report = sandbox.render(&renderer, second).await;
    assert_eq!(report.outcome, Err(RenderFailure::Busy));
    assert!(report.slot_wait >= Duration::from_millis(50));
    assert_eq!(report.fuel_used, 0);
    // A smaller render fits beside it.
    let mut small = call("echo");
    small.limits.memory_bytes = 64 << 20;
    assert!(sandbox.render(&renderer, small).await.outcome.is_ok());
    first.await.unwrap();
}

/// C21: one tenant holds at most half of a kind's slots; a preview never takes a generation slot.
#[tokio::test]
async fn one_tenant_cannot_hold_every_slot_and_previews_have_their_own() {
    let (sandbox, renderer) = sandbox_with(&bootstrap()).await;
    let one = tenant();
    let first = {
        let (sandbox, renderer) = (Arc::clone(&sandbox), Arc::clone(&renderer));
        tokio::spawn(async move {
            sandbox
                .render(&renderer, spinning(one, RenderKind::Generate, 1000))
                .await
        })
    };
    assert!(
        until(Duration::from_secs(5), || sandbox.renders_running(RenderKind::Generate)
            == 1)
        .await
    );
    let mut again = call("echo");
    again.share = RenderShare {
        slot_wait_ms: 50,
        ..share(one)
    };
    assert_eq!(sandbox.render(&renderer, again).await.outcome, Err(RenderFailure::Busy));
    // Another tenant takes the other slot.
    assert!(sandbox.render(&renderer, call("echo")).await.outcome.is_ok());
    // The same tenant still previews.
    let mut preview = call("echo");
    preview.kind = RenderKind::Preview;
    preview.share = share(one);
    assert!(sandbox.render(&renderer, preview).await.outcome.is_ok());
    first.await.unwrap();
}

/// C21: a render's future dropped mid-call frees its slot and its memory within a tick or two.
#[tokio::test]
async fn a_dropped_render_frees_its_slot_within_a_tick() {
    let (sandbox, renderer) = sandbox_with(&bootstrap()).await;
    let render = sandbox.render(&renderer, spinning(tenant(), RenderKind::Generate, 20_000));
    let ended = tokio::time::timeout(Duration::from_millis(300), render).await;
    assert!(ended.is_err(), "the spin ended by itself");
    let dropped = Instant::now();
    assert!(
        until(Duration::from_secs(1), || {
            sandbox.renders_running(RenderKind::Generate) == 0 && sandbox.render_memory_in_use() == 0
        })
        .await
    );
    // Within a few epoch ticks on a loaded machine; the guest yields at every tick.
    assert!(
        dropped.elapsed() < Duration::from_millis(200),
        "{:?}",
        dropped.elapsed()
    );
}

/// C17: a render guest past the pool's per-component maxima is refused before any compile.
#[test]
fn a_render_guest_over_the_pool_maxima_is_refused() {
    let elements = caps::TABLE_ELEMENTS + 1;
    for (wat, problem) in [
        ("(component (core module (memory 1) (memory 1)))".to_owned(), "memories"),
        (
            format!("(component (core module (table {elements} funcref)))"),
            "elements",
        ),
    ] {
        let code = wat::parse_str(&wat).unwrap();
        let refusal = check(&code).unwrap_err();
        assert_eq!(refusal.code, crate::check::Code::ComponentInvalid, "{refusal}");
        assert!(refusal.detail.contains(problem), "{refusal}");
    }
}
