//! The built renderer, run as kn-core runs it (spec p6/12 C17, C18): wasmtime with fuel, the
//! epoch, kn-core's pool maxima and an **empty** linker. `KN_RENDER_WASM` names the component
//! (`kn-core/scripts/build-renderer.sh build` writes `target/wasm-guests/kn-render.wasm`).
//!
//! kn-core's own tests (`core_wasm::render`, `core_documents::engine`) hold the same properties
//! against kn-core's real sandbox; these hold them for the build, before it is vendored.

#![allow(clippy::unwrap_used, clippy::expect_used, missing_docs, reason = "tests")]

use std::path::PathBuf;

use wasmtime::component::{Component, Linker};
use wasmtime::{Config, Engine, InstanceAllocationStrategy, PoolingAllocationConfig, ResourceLimiter, Store};

// The made-up PDFs of the renderer's own tests.
#[path = "../../src/tests/pdf.rs"]
#[allow(dead_code, reason = "the renderer's own tests use the rest")]
mod pdf;

wasmtime::component::bindgen!({ world: "renderer", path: "../wit" });

// kn-core's `core_wasm::caps`: the per-instance maxima every guest of the pool must fit.
const SLOT_MEMORY_BYTES: usize = 512 << 20;
const WASM_STACK_BYTES: usize = 1 << 20;
const MEMORIES_PER_COMPONENT: u32 = 1;
const TABLES_PER_COMPONENT: u32 = 8;
const CORE_INSTANCES_PER_COMPONENT: u32 = 32;
const TABLE_ELEMENTS: usize = 100_000;
const CORE_INSTANCE_BYTES: usize = 4 << 20;
const COMPONENT_INSTANCE_BYTES: usize = 4 << 20;

/// The default render fuel and memory (`wasm.render.fuel`, `wasm.render.memory-mib`), set from
/// [`the_c39_record`]: about twice what C39's invoice needs (kn-core `docs/documents.md`).
const FUEL: u64 = 80_000_000_000;
const MEMORY: usize = 384 << 20;

const FONT: &[u8] = include_bytes!("../../../core-documents/fonts/NotoSans-Regular.ttf");
const BOLD: &[u8] = include_bytes!("../../../core-documents/fonts/NotoSans-Bold.ttf");

fn component_bytes() -> Vec<u8> {
    let path = std::env::var_os("KN_RENDER_WASM").map_or_else(
        || PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../../target/wasm-guests/kn-render.wasm"),
        PathBuf::from,
    );
    std::fs::read(&path)
        .unwrap_or_else(|e| panic!("{}: {e}; run kn-core/scripts/build-renderer.sh build", path.display()))
}

fn engine() -> Engine {
    let mut pool = PoolingAllocationConfig::new();
    pool.total_component_instances(1)
        .total_core_instances(CORE_INSTANCES_PER_COMPONENT)
        .total_memories(MEMORIES_PER_COMPONENT)
        .total_tables(TABLES_PER_COMPONENT)
        .max_memory_size(SLOT_MEMORY_BYTES)
        .max_memories_per_component(MEMORIES_PER_COMPONENT)
        .max_memories_per_module(MEMORIES_PER_COMPONENT)
        .max_tables_per_component(TABLES_PER_COMPONENT)
        .max_tables_per_module(TABLES_PER_COMPONENT)
        .max_core_instances_per_component(CORE_INSTANCES_PER_COMPONENT)
        .table_elements(TABLE_ELEMENTS)
        .max_core_instance_size(CORE_INSTANCE_BYTES)
        .max_component_instance_size(COMPONENT_INSTANCE_BYTES);
    let mut config = Config::new();
    config
        .wasm_component_model(true)
        .consume_fuel(true)
        .epoch_interruption(true)
        .memory_init_cow(true)
        .cranelift_nan_canonicalization(true)
        .relaxed_simd_deterministic(true)
        .max_wasm_stack(WASM_STACK_BYTES)
        .shared_memory(false)
        .wasm_memory64(false)
        .memory_reservation(SLOT_MEMORY_BYTES as u64)
        .memory_may_move(false)
        // `KN_RENDER_SERIAL=1` compiles as the worker does (`core-wasm`'s engine).
        .parallel_compilation(std::env::var_os("KN_RENDER_SERIAL").is_none())
        .allocation_strategy(InstanceAllocationStrategy::Pooling(pool));
    Engine::new(&config).unwrap()
}

struct Limits {
    memory: usize,
    denied: bool,
    peak: usize,
}

impl ResourceLimiter for Limits {
    fn memory_growing(&mut self, _current: usize, desired: usize, _maximum: Option<usize>) -> wasmtime::Result<bool> {
        let ok = desired <= self.memory;
        self.denied |= !ok;
        if ok {
            self.peak = self.peak.max(desired);
        }
        Ok(ok)
    }

    fn table_growing(&mut self, _current: usize, desired: usize, _maximum: Option<usize>) -> wasmtime::Result<bool> {
        Ok(desired <= TABLE_ELEMENTS)
    }
}

struct Run<T = Output> {
    result: Result<T, RenderError>,
    fuel: u64,
    peak: usize,
    wall: std::time::Duration,
}

fn run(engine: &Engine, component: &Component, request: Request) -> wasmtime::Result<Run> {
    run_export(engine, component, |renderer, store| {
        renderer.call_render(store, &request)
    })
}

fn run_form(engine: &Engine, component: &Component, request: &FormRequest) -> wasmtime::Result<Run<FormOutput>> {
    run_export(engine, component, |renderer, store| {
        renderer.call_render_form(store, request)
    })
}

fn run_inspect(engine: &Engine, component: &Component, pdf: &[u8]) -> wasmtime::Result<Run<Inspection>> {
    run_export(engine, component, |renderer, store| renderer.call_inspect(store, pdf))
}

fn run_export<T>(
    engine: &Engine,
    component: &Component,
    call: impl FnOnce(&Renderer, &mut Store<Limits>) -> wasmtime::Result<Result<T, RenderError>>,
) -> wasmtime::Result<Run<T>> {
    let fuel = FUEL;
    let mut store = Store::new(
        engine,
        Limits {
            memory: MEMORY,
            denied: false,
            peak: 0,
        },
    );
    store.limiter(|limits| limits);
    store.set_fuel(fuel)?;
    store.set_epoch_deadline(u64::MAX / 2);
    // The empty linker: any import would fail here.
    let linker: Linker<Limits> = Linker::new(engine);
    let renderer = Renderer::instantiate(&mut store, component, &linker)?;
    let started = std::time::Instant::now();
    let result = call(&renderer, &mut store)?;
    let wall = started.elapsed();
    let fuel = fuel - store.get_fuel()?;
    Ok(Run {
        result,
        fuel,
        peak: store.data().peak,
        wall,
    })
}

fn request(template: serde_json::Value, values: serde_json::Value, output: OutputKind) -> Request {
    Request {
        template: template.to_string(),
        values: serde_json::json!({"root": {"type": "record", "fields": values}}).to_string(),
        fonts: vec![
            Font {
                family: "noto-sans".to_owned(),
                data: FONT.to_vec(),
            },
            Font {
                family: "noto-sans".to_owned(),
                data: BOLD.to_vec(),
            },
        ],
        assets: Vec::new(),
        locale: "nl_NL".to_owned(),
        time_zone: "Europe/Amsterdam".to_owned(),
        now: "2026-11-24T10:15:00+01:00".to_owned(),
        output,
    }
}

fn letter() -> Request {
    request(
        serde_json::json!({"key": "letter", "label": "Letter", "collection": "contacts", "body": [
            {"type": "heading", "level": 1, "content": [{"type": "text", "text": "Hallo "}, {"type": "field", "path": "name"}]},
            {"type": "paragraph", "content": [{"type": "generatedAt", "format": {"kind": "date", "dateForm": "long"}}]}
        ]}),
        serde_json::json!({"name": {"type": "text", "value": "#panic()"}}),
        OutputKind::Pdf(PdfOptions {
            viewer_pages: 1,
            dpi: 72,
        }),
    )
}

fn invoice(rows: usize) -> Request {
    invoice_of(rows, |i| format!("Line {i}"), 0)
}

fn invoice_of(rows: usize, name: impl Fn(usize) -> String, viewer_pages: u32) -> Request {
    let items: Vec<serde_json::Value> = (0..rows)
        .map(|i| {
            serde_json::json!({"type": "record", "fields": {
                "name": {"type": "text", "value": name(i)},
                "amount": {"type": "currency", "value": format!("{i}.25"), "currency": "EUR"}
            }})
        })
        .collect();
    request(
        serde_json::json!({"key": "invoice", "label": "Invoice", "collection": "invoices",
        "footer": [{"type": "paragraph", "content": [{"type": "pageNumber"}, {"type": "text", "text": " / "}, {"type": "pageCount"}]}],
        "body": [{"type": "table", "source": "lines", "columns": [
            {"header": [{"type": "text", "text": "Item"}], "cell": [{"type": "field", "path": "name"}], "width": 3},
            {"header": [{"type": "text", "text": "Bedrag"}], "cell": [{"type": "field", "path": "amount"}], "align": "end"}
        ]}]}),
        serde_json::json!({"lines": {"type": "list", "items": items}}),
        OutputKind::Pdf(PdfOptions { viewer_pages, dpi: 96 }),
    )
}

#[test]
fn the_renderer_lists_no_imports() {
    let bytes = component_bytes();
    assert_eq!(
        documents_render_host::component_imports(&bytes).unwrap(),
        Vec::<String>::new()
    );
    let engine = engine();
    let component = Component::new(&engine, &bytes).unwrap();
    assert_eq!(component.component_type().imports(&engine).count(), 0);
    assert_eq!(component.component_type().exports(&engine).count(), 4);
}

#[test]
fn the_renderer_fits_the_pool_maxima_and_renders() {
    let engine = engine();
    let component = Component::new(&engine, component_bytes()).unwrap();
    let letter = run(&engine, &component, letter()).unwrap();
    let output = letter.result.unwrap();
    assert!(output.pdf.as_deref().unwrap().starts_with(b"%PDF-"));
    assert_eq!(output.page_count, 1);
    assert_eq!(output.pages.len(), 1);
    eprintln!("letter: {} fuel", letter.fuel);

    let invoice = run(&engine, &component, invoice(1000)).unwrap();
    let output = invoice.result.unwrap();
    assert!(output.page_count > 10);
    eprintln!(
        "invoice of 1000 rows, {} pages: {} fuel",
        output.page_count, invoice.fuel
    );
    assert!(invoice.fuel < FUEL, "1000 rows fit the default fuel");
}

#[test]
fn same_request_same_bytes_and_fuel() {
    let engine = engine();
    let component = Component::new(&engine, component_bytes()).unwrap();
    let first = run(&engine, &component, letter()).unwrap();
    let second = run(&engine, &component, letter()).unwrap();
    assert_eq!(first.fuel, second.fuel, "fuel is deterministic");
    let (first, second) = (first.result.unwrap(), second.result.unwrap());
    assert_eq!(first.pdf, second.pdf);
    let pngs = |o: &Output| o.pages.iter().map(|p| p.png.clone()).collect::<Vec<_>>();
    assert_eq!(pngs(&first), pngs(&second));
}

#[test]
fn errors_cross_the_boundary_with_no_text() {
    let engine = engine();
    let component = Component::new(&engine, component_bytes()).unwrap();
    let mut bad = letter();
    bad.template = "{".to_owned();
    let error = run(&engine, &component, bad).unwrap().result.unwrap_err();
    assert_eq!(error.kind, ErrorKind::Layout);
    assert_eq!(error.pointer, None);
}

#[test]
fn fuel_ends_a_render() {
    let engine = engine();
    let component = Component::new(&engine, component_bytes()).unwrap();
    let mut store = Store::new(
        &engine,
        Limits {
            memory: MEMORY,
            denied: false,
            peak: 0,
        },
    );
    store.limiter(|limits| limits);
    // Instantiating the renderer alone takes about 12 M.
    store.set_fuel(50_000_000).unwrap();
    store.set_epoch_deadline(u64::MAX / 2);
    let linker: Linker<Limits> = Linker::new(&engine);
    let renderer = Renderer::instantiate(&mut store, &component, &linker).unwrap();
    let trap = renderer.call_render(&mut store, &invoice(100)).unwrap_err();
    assert_eq!(trap.downcast_ref::<wasmtime::Trap>(), Some(&wasmtime::Trap::OutOfFuel));
}

fn form_request(source: Vec<u8>, items: serde_json::Value) -> FormRequest {
    FormRequest {
        source,
        items: serde_json::json!({ "items": items }).to_string(),
        signature: None,
        fonts: vec![Font {
            family: "noto-sans".to_owned(),
            data: FONT.to_vec(),
        }],
        locale: "en_US".to_owned(),
        now: "2026-12-28T10:15:00+01:00".to_owned(),
        title: "Certificate".to_owned(),
        output: OutputKind::Pdf(PdfOptions {
            viewer_pages: 1,
            dpi: 72,
        }),
    }
}

fn text_item(field: &str, y: f64, text: &str) -> serde_json::Value {
    serde_json::json!({
        "field": field, "cells": null, "lines": 1, "align": "start",
        "place": {"page": 1, "x": 60.0, "y": y, "width": 200.0, "height": 14.0},
        "content": {"type": "value", "value": {"type": "text", "value": text}, "format": null}
    })
}

/// Spec p6/17 R20, R27: a form's fields are listed, and values are placed in their boxes.
#[test]
fn a_form_is_inspected_and_rendered() {
    let engine = engine();
    let component = Component::new(&engine, component_bytes()).unwrap();
    let source = pdf::Source::form(1, &[pdf::SCRIPTED_WIDGET]).bytes();

    let inspected = run_inspect(&engine, &component, &source).unwrap();
    eprintln!("inspect: {} fuel", inspected.fuel);
    let inspection = inspected.result.unwrap();
    assert_eq!((inspection.pages[0].width, inspection.pages[0].height), pdf::PAGE);
    let field = &inspection.fields[0];
    assert_eq!((field.name.as_str(), field.kind), ("name", PdfFieldKind::Text));
    let widget = &field.widgets[0];
    assert_eq!(
        (widget.page, widget.x, widget.y, widget.width, widget.height),
        (Some(1), 60.0, 40.0, 200.0, 20.0)
    );
    assert_eq!((widget.border, widget.on_value.as_deref()), (WidgetBorder::None, None));

    let items = serde_json::json!([
        text_item("name", 40.0, "#panic()"),
        text_item("long", 60.0, &"W".repeat(100))
    ]);
    let request = form_request(source, items);
    let first = run_form(&engine, &component, &request).unwrap();
    eprintln!(
        "form: {} fuel, {} MiB peak, {:?}",
        first.fuel,
        first.peak >> 20,
        first.wall
    );
    let output = first.result.unwrap();
    assert_eq!(output.overflow, ["long"]);
    assert_eq!(
        (output.page_count, output.pages.len(), output.warnings.len()),
        (1, 1, 0)
    );
    let bytes = output.pdf.unwrap();
    assert!(bytes.starts_with(b"%PDF-1.7"));
    assert!(!bytes.windows(10).any(|window| window == b"JavaScript"));

    let second = run_form(&engine, &component, &request).unwrap();
    assert_eq!(first.fuel, second.fuel, "fuel is deterministic");
    assert_eq!(second.result.unwrap().pdf, Some(bytes));
}

/// Spec p6/17 R35: a form as full as a template may be fits the default fuel and memory.
#[test]
fn a_full_form_fits_the_default_fuel() {
    let engine = engine();
    let component = Component::new(&engine, component_bytes()).unwrap();
    let items: Vec<serde_json::Value> = (0..500)
        .map(|i| {
            let long = "a text that shrinks as far as it can, and is still too long ".repeat(3);
            let mut item = text_item(&format!("f{i}"), f64::from(i % 180), &long);
            item["lines"] = serde_json::json!(1 + i % 2);
            item
        })
        .collect();
    let request = form_request(pdf::Source::default().bytes(), items.into());
    let full = run_form(&engine, &component, &request).unwrap();
    eprintln!(
        "500 texts at every size: {} fuel, {} MiB peak, {:?}",
        full.fuel,
        full.peak >> 20,
        full.wall
    );
    assert_eq!(full.result.unwrap().overflow.len(), 500);
    assert!(full.fuel * 3 / 2 < FUEL && full.peak * 3 / 2 < MEMORY);
}

/// Spec p6/17 R2, R20: a source no form can use and one that smuggles a script are refused with
/// their own kinds; what the reader itself cannot bear ends in the sandbox, as a trap.
#[test]
fn hostile_forms_end_in_the_sandbox() {
    let engine = engine();
    let component = Component::new(&engine, component_bytes()).unwrap();
    let form = |source: Vec<u8>| run_form(&engine, &component, &form_request(source, serde_json::json!([])));
    let kind = |run: Run<FormOutput>| run.result.unwrap_err().kind;

    assert_eq!(kind(form(b"hello".to_vec()).unwrap()), ErrorKind::Source);
    assert_eq!(kind(form(pdf::encrypted(true)).unwrap()), ErrorKind::Source);
    assert!(form(pdf::encrypted(false)).unwrap().result.is_ok());
    let damaged = run_inspect(&engine, &component, b"hello").unwrap();
    assert_eq!(damaged.result.unwrap_err().kind, ErrorKind::Source);
    let script = pdf::Source {
        resources: "/Properties<</Q<</S/JavaScript/JS(x)>>>>".to_owned(),
        ..pdf::Source::default()
    };
    assert_eq!(kind(form(script.bytes()).unwrap()), ErrorKind::Active);

    // A page tree that holds itself, and an array nested 20 000 deep.
    let looped = pdf::file(
        "1.7",
        &[
            b"<</Type/Catalog/Pages 2 0 R>>".to_vec(),
            b"<</Type/Pages/Kids[2 0 R 2 0 R]/Count 9>>".to_vec(),
        ],
        "",
    );
    let nested = pdf::Source {
        resources: "/Properties<</D 6 0 R>>".to_owned(),
        extra: vec![format!("{}{}", "[".repeat(20_000), "]".repeat(20_000)).into_bytes()],
        ..pdf::Source::default()
    };
    for (what, source) in [("a looped page tree", looped), ("a deep array", nested.bytes())] {
        match form(source) {
            Err(trap) => assert!(trap.downcast_ref::<wasmtime::Trap>().is_some(), "{what}: {trap:?}"),
            Ok(run) => assert!(run.result.is_err(), "{what} was drawn"),
        }
    }
}

/// Spec p6/12 C39: the numbers `kn-core/docs/documents.md` records. An invoice of 1000 rows over
/// about 100 pages with 20 viewer pages at 96 dpi, and a one-page letter, under the default fuel
/// and memory.
#[test]
fn the_c39_record() {
    let bytes = component_bytes();
    let engine = engine();
    let started = std::time::Instant::now();
    let component = Component::new(&engine, &bytes).unwrap();
    eprintln!(
        "component: {} bytes, compiled in {:?} (parallel)",
        bytes.len(),
        started.elapsed()
    );

    let letter = run(&engine, &component, letter()).unwrap();
    let out = letter.result.unwrap();
    eprintln!(
        "letter: {} page, 1 viewer page at 72 dpi: {} fuel, {} MiB peak, {:?}, {} PDF bytes",
        out.page_count,
        letter.fuel,
        letter.peak >> 20,
        letter.wall,
        out.pdf.as_ref().map_or(0, Vec::len)
    );

    let long = |i: usize| {
        format!(
            "Line {i}: a description long enough to wrap onto a second line of the table, as invoice lines often do"
        )
    };
    let plain = run(&engine, &component, invoice_of(1000, long, 0)).unwrap();
    let out = plain.result.unwrap();
    eprintln!(
        "invoice: 1000 rows, {} pages, no viewer pages: {} fuel ({} per row), {} MiB peak, {:?}, {} PDF bytes",
        out.page_count,
        plain.fuel,
        plain.fuel / 1000,
        plain.peak >> 20,
        plain.wall,
        out.pdf.as_ref().map_or(0, Vec::len)
    );
    let viewer = run(&engine, &component, invoice_of(1000, long, 20)).unwrap();
    let out = viewer.result.unwrap();
    eprintln!(
        "invoice: 1000 rows, {} pages, 20 viewer pages at 96 dpi: {} fuel ({} per page image), {} MiB peak, {:?}, {} PNG bytes",
        out.page_count,
        viewer.fuel,
        (viewer.fuel - plain.fuel) / 20,
        viewer.peak >> 20,
        viewer.wall,
        out.pages.iter().map(|p| p.png.len()).sum::<usize>()
    );
    assert_eq!(out.pages.len(), 20);
    assert!(viewer.fuel < FUEL, "the invoice fits the default fuel");
    assert!(viewer.peak < MEMORY, "and the default memory");

    // C39's case: 1000 rows over about 100 pages, 20 viewer pages.
    let longer = |i: usize| {
        format!(
            "Line {i}: {}",
            "a description that wraps over several lines of the table's first column, ".repeat(6)
        )
    };
    let hundred = run(&engine, &component, invoice_of(1000, longer, 20)).unwrap();
    let out = hundred.result.unwrap();
    eprintln!(
        "invoice: 1000 rows, {} pages, 20 viewer pages at 96 dpi: {} fuel, {} MiB peak, {:?}, {} PDF bytes",
        out.page_count,
        hundred.fuel,
        hundred.peak >> 20,
        hundred.wall,
        out.pdf.as_ref().map_or(0, Vec::len)
    );
    assert!(out.page_count >= 90, "{} pages", out.page_count);
    assert!(
        hundred.fuel * 3 / 2 < FUEL,
        "C39's invoice fits the default fuel, with half again to spare"
    );
    assert!(hundred.peak * 3 / 2 < MEMORY, "and the default memory");
}

/// The compile kn-core does: serial (kn-core's wasmtime has no parallel compilation, spec
/// p4/11). Slow, so run by hand: `cargo test … -- --ignored serial_compile`.
#[test]
#[ignore = "about a minute"]
fn serial_compile() {
    let bytes = component_bytes();
    let mut config = Config::new();
    config
        .wasm_component_model(true)
        .consume_fuel(true)
        .epoch_interruption(true)
        .parallel_compilation(false);
    let engine = Engine::new(&config).unwrap();
    let started = std::time::Instant::now();
    let component = Component::new(&engine, &bytes).unwrap();
    eprintln!(
        "serial compile: {:?}, {} bytes of code",
        started.elapsed(),
        component.serialize().map_or(0, |c| c.len())
    );
}

/// Kn-dev spec p6/18 R3, spike S1: the sandboxed component counts what leaves its cell, by the
/// drawn glyphs, and nothing in a page that fits.
#[test]
fn a_grid_reports_what_leaves_its_cell() {
    let engine = engine();
    let component = Component::new(&engine, component_bytes()).unwrap();
    let paragraph = |text: &str| serde_json::json!({"type": "paragraph", "content": [{"type": "text", "text": text}]});
    let long = "Acknowledgementofreceiptandreturnofthegoods";
    let cases = [
        (serde_json::json!({"exact": 9}), paragraph("fits"), 0),
        (serde_json::json!({"exact": 9}), paragraph(long), 1),
        // The word, and the 8 pt checkbox beside it.
        (serde_json::json!({"exact": 2}), paragraph("gypsy"), 2),
        // Taller than the page: both cells of the row leave it.
        (serde_json::json!({"exact": 400}), paragraph("x"), 2),
    ];
    for (height, block, count) in cases {
        let template = serde_json::json!({
            "key": "ruled", "label": "Ruled", "collection": "invoices",
            "body": [{"type": "grid", "columns": [{"mm": 30}, {"fr": 1}], "rows": [
                {"height": height, "cells": [
                    {"borders": {"bottom": {"width": 1}}, "blocks": [block]},
                    {"blocks": [{"type": "paragraph", "content": [
                        {"type": "checkbox", "when": {"path": "x", "op": "isNull"}}, {"type": "leader"}
                    ]}]}
                ]}
            ]}]
        });
        let output = OutputKind::Pdf(PdfOptions {
            viewer_pages: 0,
            dpi: 96,
        });
        let output = run(&engine, &component, request(template, serde_json::json!({}), output))
            .unwrap()
            .result
            .unwrap();
        let warned: Vec<(WarningCode, u32)> = output.warnings.iter().map(|w| (w.code, w.count)).collect();
        let counts: Vec<u32> = warned
            .iter()
            .map(|(code, n)| {
                assert!(matches!(code, WarningCode::CellOverflow));
                *n
            })
            .collect();
        let wanted: Vec<u32> = (count > 0).then_some(count).into_iter().collect();
        assert_eq!(counts, wanted, "{height}");
    }
}

/// Spec p11/05 R9: what a report costs, for the files `KN_REPORT_GIVEN` names.
#[test]
fn the_r9_record() {
    let Some(dir) = std::env::var_os("KN_REPORT_GIVEN") else {
        return;
    };
    let bytes = component_bytes();
    let engine = engine();
    let started = std::time::Instant::now();
    let component = Component::new(&engine, &bytes).unwrap();
    eprintln!("component: {} bytes, compiled in {:?}", bytes.len(), started.elapsed());
    let mut files: Vec<_> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|e| e == "json"))
        .collect();
    files.sort_by_key(|p| std::fs::metadata(p).unwrap().len());
    for file in files {
        let request = ReportRequest {
            report: std::fs::read_to_string(&file).unwrap(),
            fonts: letter().fonts,
            now: "2026-03-31T14:00:00+02:00".to_owned(),
            output: OutputKind::Pdf(PdfOptions {
                viewer_pages: 0,
                dpi: 96,
            }),
        };
        let size = request.report.len();
        let run = run_export(&engine, &component, |renderer, store| {
            renderer.call_render_report(store, &request)
        })
        .unwrap();
        let out = run.result.unwrap();
        eprintln!(
            "{}: {} pages, {size} bytes in: {} fuel, {} MiB peak, {:?}, {} PDF bytes",
            file.file_name().unwrap().to_string_lossy(),
            out.page_count,
            run.fuel,
            run.peak >> 20,
            run.wall,
            out.pdf.as_ref().map_or(0, Vec::len)
        );
    }
}
