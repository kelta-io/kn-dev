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
        .parallel_compilation(true)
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

struct Run {
    result: Result<Output, RenderError>,
    fuel: u64,
    peak: usize,
    wall: std::time::Duration,
}

fn run(engine: &Engine, component: &Component, request: Request) -> wasmtime::Result<Run> {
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
    let result = renderer.call_render(&mut store, &request)?;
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
            {"type": "paragraph", "content": [{"type": "generatedAt", "format": {"style": "date", "length": "long"}}]}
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
    assert_eq!(component.component_type().exports(&engine).count(), 1);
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
    store.set_fuel(1_000_000).unwrap();
    store.set_epoch_deadline(u64::MAX / 2);
    let linker: Linker<Limits> = Linker::new(&engine);
    let renderer = Renderer::instantiate(&mut store, &component, &linker).unwrap();
    let trap = renderer.call_render(&mut store, &invoice(100)).unwrap_err();
    assert_eq!(trap.downcast_ref::<wasmtime::Trap>(), Some(&wasmtime::Trap::OutOfFuel));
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
