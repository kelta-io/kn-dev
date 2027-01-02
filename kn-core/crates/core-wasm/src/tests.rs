#![allow(clippy::unwrap_used, clippy::expect_used)]

//! The sandbox's tests (kn-dev spec p4/11 §6). They run the probe guest (`tests/guest`, vendored
//! as `tests/probe.wasm`), and a few components written as WAT for what Rust cannot express.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use futures::future::BoxFuture;
use tokio::sync::{Notify, Semaphore};
use uuid::Uuid;

use crate::check::{ALLOWED_IMPORTS, Declared, WORLDS};
use crate::linker::LINKED;
use crate::*;

mod calculators;
mod limits;
mod sandbox;
mod wasi;

pub(crate) const PROBE: &[u8] = include_bytes!("../tests/probe.wasm");
pub(crate) const NOW: Duration = Duration::new(1_794_216_600, 123_456_000);

static NEXT_TENANT: AtomicU64 = AtomicU64::new(0);

pub(crate) fn tenant(n: u128) -> Uuid {
    Uuid::from_u128(n)
}

/// One shared sandbox with the epoch thread, and the probe compiled on it once.
pub(crate) fn shared() -> (Arc<Sandbox>, Arc<Compiled>) {
    static SHARED: OnceLock<(Arc<Sandbox>, Arc<Compiled>)> = OnceLock::new();
    SHARED
        .get_or_init(|| {
            let sandbox = Sandbox::start(&Bootstrap {
                pool_slots: 64,
                threads: 4,
                compile_threads: 1,
                memory_mib: 8192,
                ..Bootstrap::default()
            })
            .unwrap();
            let probe = probe(&sandbox);
            (sandbox, probe)
        })
        .clone()
}

pub(crate) fn probe(sandbox: &Sandbox) -> Arc<Compiled> {
    sandbox
        .compile(PROBE, &sha256(PROBE), &Declared::component(WORLDS[0]))
        .unwrap()
}

pub(crate) fn write(capability: &str, settings: &str) -> Write {
    Write {
        capability: capability.to_owned(),
        tenant_id: tenant(1).to_string(),
        collection: "things".to_owned(),
        operation: Operation::Update,
        record_id: Some("0192e4a0-0000-7000-8000-000000000001".to_owned()),
        before: Some(r#"{"id":"1","name":"old"}"#.to_owned()),
        after: Some(r#"{"id":"1","name":"new"}"#.to_owned()),
        changed: vec!["name".to_owned()],
        caller: Caller {
            kind: CallerKind::User,
            user_id: Some("0192e4a0-0000-7000-8000-0000000000aa".to_owned()),
        },
        change_source: "API".to_owned(),
        locale: "en-GB".to_owned(),
        now: "2026-11-09T09:30:00.123456Z".to_owned(),
        settings: settings.to_owned(),
    }
}

pub(crate) fn call(capability: &str, settings: &str) -> Call {
    Call {
        entry: Entry::BeforeSave,
        write: write(capability, settings),
        dry_run: false,
        now: NOW,
        limits: Limits::effective(&Settings::default(), &Requested::default(), None),
        // Each call is its own tenant unless a test says otherwise: tests run side by side on
        // one sandbox, and a tenant's share is per process.
        // The wait for a slot is long: a loaded machine must not turn a test's call into `busy`.
        share: Share {
            slot_wait_ms: 2000,
            ..Share::of(tenant(
                1_000_000 + u128::from(NEXT_TENANT.fetch_add(1, Ordering::Relaxed)),
            ))
        },
        host: Box::new(NoReads),
    }
}

pub(crate) async fn run(capability: &str, settings: &str) -> Report {
    let (sandbox, probe) = shared();
    sandbox.run(&probe, call(capability, settings)).await
}

/// The message of the one problem the probe answers with.
pub(crate) fn said(report: &Report) -> String {
    match &report.outcome {
        Ok(Verdict::Reject(problems)) if problems.len() == 1 => problems[0].message.clone(),
        other => panic!(
            "the probe did not answer: {other:?} (trap {:?}, {:?})",
            report.trap, report.backtrace
        ),
    }
}

/// A component of the world `write` from a core module in WAT. Its exports take the lowered
/// `write` (a pointer) and return a pointer to their result; zeroed memory there is `allow`.
pub(crate) fn wat_component(body: &str) -> Vec<u8> {
    let wat = format!(
        r#"(module
            {body}
            (global $next (mut i32) (i32.const 4096))
            (func (export "cabi_realloc") (param i32 i32 i32 i32) (result i32)
                (local $at i32)
                (local.set $at (i32.and (i32.add (global.get $next) (i32.const 7)) (i32.const -8)))
                (global.set $next (i32.add (local.get $at) (local.get 3)))
                (local.get $at))
            (func (export "kn:extension/hooks@1.0.0#before-delete") (param i32) (result i32) (i32.const 0))
            (func (export "kn:extension/validators@1.0.0#validate") (param i32) (result i32) (i32.const 0))
        )"#
    );
    let mut module = wat::parse_str(wat).unwrap();
    let mut map = wit_parser::SourceMap::new();
    for (name, text) in crate::check::WIT {
        map.push_str(name, text);
    }
    let mut resolve = wit_parser::Resolve::default();
    let package = resolve.push_group(map.parse().map_err(|(_, e)| e).unwrap()).unwrap();
    let world = resolve.select_world(&[package], Some("write")).unwrap();
    wit_component::embed_component_metadata(&mut module, &resolve, world, wit_component::StringEncoding::UTF8, false)
        .unwrap();
    wit_component::ComponentEncoder::default()
        .module(&module)
        .unwrap()
        .validate(true)
        .encode()
        .unwrap()
}

/// A host whose reads wait until the test lets them through.
pub(crate) struct Gate {
    pub(crate) entered: Arc<Notify>,
    pub(crate) open: Arc<Semaphore>,
}

impl Host for Gate {
    fn get<'a>(&'a mut self, _: &'a str, _: &'a str, _: Duration) -> BoxFuture<'a, Result<Option<String>, ReadError>> {
        Box::pin(async move {
            self.entered.notify_one();
            let _ = self.open.acquire().await;
            Ok(None)
        })
    }

    fn find<'a>(
        &'a mut self,
        _: &'a str,
        _: &'a str,
        _: u32,
        _: Duration,
    ) -> BoxFuture<'a, Result<Vec<String>, ReadError>> {
        Box::pin(async { Ok(Vec::new()) })
    }
}

/// A host over a fixed set of records per tenant.
pub(crate) struct Rows {
    pub(crate) rows: Vec<String>,
    pub(crate) calls: Arc<AtomicU64>,
}

impl Host for Rows {
    fn get<'a>(
        &'a mut self,
        collection: &'a str,
        id: &'a str,
        _: Duration,
    ) -> BoxFuture<'a, Result<Option<String>, ReadError>> {
        Box::pin(async move {
            self.calls.fetch_add(1, Ordering::Relaxed);
            match collection {
                "things" => Ok(self
                    .rows
                    .iter()
                    .find(|row| row.contains(&format!(r#""id":"{id}""#)))
                    .cloned()),
                "secrets" => Err(ReadError::Forbidden),
                _ => Err(ReadError::NotDeclared),
            }
        })
    }

    fn find<'a>(
        &'a mut self,
        collection: &'a str,
        filter: &'a str,
        limit: u32,
        remaining: Duration,
    ) -> BoxFuture<'a, Result<Vec<String>, ReadError>> {
        Box::pin(async move {
            self.calls.fetch_add(1, Ordering::Relaxed);
            assert!(remaining >= Duration::from_millis(1));
            match (collection, filter) {
                ("things", "bad") => Err(ReadError::InvalidFilter("no such field".to_owned())),
                // A host that ignores the limit: the sandbox cuts the answer.
                ("things", "all") => Ok(self.rows.clone()),
                ("things", _) => Ok(self.rows.iter().take(limit as usize).cloned().collect()),
                _ => Err(ReadError::NotDeclared),
            }
        })
    }
}

#[test]
fn the_probe_is_the_vendored_build() {
    let pinned = include_str!("../tests/probe.wasm.sha256").trim();
    let actual: String = sha256(PROBE).iter().map(|b| format!("{b:02x}")).collect();
    assert_eq!(actual, pinned, "run tests/guest/build.sh");
}

/// Spec p4/11 R15: the linker's interface set equals the allow-list, and nothing else is linked.
#[test]
fn the_linker_links_exactly_the_allow_list() {
    let mut linked = LINKED.to_vec();
    let mut allowed = ALLOWED_IMPORTS.to_vec();
    linked.sort_unstable();
    allowed.sort_unstable();
    assert_eq!(linked, allowed);
    assert!(
        !linked
            .iter()
            .any(|name| name.contains("sockets") || name.contains("http"))
    );
    // The linker is built from that list alone, and never by a whole-world helper.
    let source = include_str!("linker.rs");
    assert_eq!(source.matches("for interface in LINKED").count(), 1);
    for forbidden in [
        "add_to_linker_async",
        "add_to_linker_sync",
        "add_to_linker_with_options",
        "sockets::",
        "wasmtime_wasi_http",
        "define_unknown_imports_as_traps",
    ] {
        assert!(!source.contains(forbidden), "linker.rs names {forbidden}");
    }
    // Each component vector that imports something else cannot be instantiated: compiling
    // refuses it at the check, before the linker is ever asked.
    let (sandbox, _) = shared();
    for file in ["wasi-sockets.wasm", "wasi-http.wasm", "unknown-import.wasm"] {
        let bytes = std::fs::read(format!("{}/wit/vectors/{file}", env!("CARGO_MANIFEST_DIR"))).unwrap();
        let error = sandbox
            .compile(&bytes, &sha256(&bytes), &Declared::component(WORLDS[0]))
            .unwrap_err();
        assert!(
            matches!(error, CompileError::Refused(ref r) if r.code == crate::check::Code::ImportNotAllowed),
            "{file}: {error}"
        );
    }
}

/// Spec p4/11 §6: the platform's own guests pass `check` and fit every default. The guest SDKs'
/// stub and the JavaScript engine join this list when they are vendored.
#[test]
fn the_allow_list_covers_the_platforms_own_guests() {
    let checked = check(PROBE, &Declared::component(WORLDS[0])).unwrap();
    let defaults = StaticCaps::default();
    assert!(checked.code_bytes <= defaults.code_bytes && checked.functions <= defaults.functions);
    let (resolve, world) = match wit_parser::decoding::decode(PROBE).unwrap() {
        wit_parser::decoding::DecodedWasm::Component(resolve, world) => (resolve, world),
        wit_parser::decoding::DecodedWasm::WitPackage(..) => panic!("not a component"),
    };
    let imports: Vec<String> = resolve.worlds[world]
        .imports
        .keys()
        .map(|key| resolve.name_world_key(key))
        .collect();
    // The probe is built on Rust's standard library: it imports WASI, and only allowed WASI.
    assert!(imports.iter().any(|name| name.starts_with("wasi:cli/")), "{imports:?}");
    assert!(
        imports.iter().all(|name| crate::check::import_allowed(name)),
        "{imports:?}"
    );
}

#[tokio::test]
async fn the_probe_fits_every_default() {
    let report = run("allow", "").await;
    assert_eq!(report.outcome, Ok(Verdict::Allow));
    let limits = Limits::effective(&Settings::default(), &Requested::default(), None);
    assert!(report.fuel_used < limits.fuel / 100, "{}", report.fuel_used);
    assert!(report.memory_peak <= limits.memory_bytes / 8, "{}", report.memory_peak);
}

/// Spec p4/11 §6 (Sandbox): the settings the engine is built with.
#[test]
fn engine_config_snapshot() {
    let settings: Vec<String> = settings()
        .into_iter()
        .map(|(name, value)| format!("{name}={value}"))
        .collect();
    assert_eq!(
        settings,
        [
            "wasmtime=50.0.5",
            "component-model=on",
            "async=on",
            "consume-fuel=on",
            "epoch-interruption=on",
            "memory-init-cow=on",
            "nan-canonicalization=on",
            "relaxed-simd-deterministic=on",
            "spectre-mitigations=default",
            "parallel-compilation=off",
            "async-stack-zeroing=on",
            "code-cache=off",
            "max-wasm-stack=1048576",
            "async-stack-size=2097152",
            "threads=off",
            "shared-memory=off",
            "memory64=off",
            "gc=off",
            "exceptions=off",
            "stack-switching=off",
            "wide-arithmetic=off",
            "custom-page-sizes=off",
            "component-model-async=off",
            "slot-memory-bytes=536870912",
            "memories-per-component=1",
            "tables-per-component=8",
            "core-instances-per-component=32",
            "table-elements=100000",
        ]
    );
    // What is `off` by build: wasmtime is compiled without these features.
    let manifest = include_str!("../Cargo.toml");
    let wasmtime = &manifest[manifest.find("wasmtime = {").unwrap()..manifest.find("wasmtime-wasi = {").unwrap()];
    assert!(wasmtime.contains("default-features = false"));
    for feature in [
        "parallel-compilation",
        "cache",
        "threads",
        "gc",
        "stack-switching",
        "component-model-async",
        "wat",
    ] {
        assert!(
            !wasmtime.contains(&format!("\"{feature}\"")),
            "wasmtime is built with {feature}"
        );
    }
    // The engine refuses what the config turns off.
    let (sandbox, _) = shared();
    for (wat, what) in [
        ("(component (core module (memory i64 1)))", "memory64"),
        ("(component (core module (memory 1 1 shared)))", "threads"),
        ("(component (core module (type (struct))))", "gc"),
        ("(component (core module (tag (param i32))))", "exceptions"),
    ] {
        let bytes = wat::parse_str(wat).unwrap();
        assert!(
            sandbox
                .compile(&bytes, &sha256(&bytes), &Declared::component(WORLDS[0]))
                .is_err(),
            "{what}"
        );
    }
    // Two engines with one config have one fingerprint.
    let other = Sandbox::start(&Bootstrap {
        pool_slots: 1,
        threads: 1,
        compile_threads: 1,
        memory_mib: 64,
        ..Bootstrap::default()
    })
    .unwrap();
    assert_eq!(other.fingerprint(), sandbox.fingerprint());
}

#[test]
fn bootstrap_values_out_of_range_refuse_to_start() {
    let ok = Bootstrap::default();
    assert_eq!(
        (ok.pool_slots, ok.threads, ok.compile_threads, ok.memory_mib),
        (64, 2, 1, 2048)
    );
    assert_eq!((ok.render_slots, ok.preview_slots, ok.render_memory_mib), (2, 2, 2048));
    assert_eq!(ok.script_slots, 8);
    assert_eq!(ok.total_slots(), 76);
    ok.validate().unwrap();
    for (bad, name) in [
        (Bootstrap { pool_slots: 0, ..ok }, "KN_WASM_POOL_SLOTS"),
        (Bootstrap { pool_slots: 1025, ..ok }, "KN_WASM_POOL_SLOTS"),
        (Bootstrap { threads: 0, ..ok }, "KN_WASM_THREADS"),
        (Bootstrap { threads: 65, ..ok }, "KN_WASM_THREADS"),
        (
            Bootstrap {
                compile_threads: 17,
                ..ok
            },
            "KN_WASM_COMPILE_THREADS",
        ),
        (Bootstrap { memory_mib: 63, ..ok }, "KN_WASM_MEMORY_MIB"),
        (
            Bootstrap {
                memory_mib: 65_537,
                ..ok
            },
            "KN_WASM_MEMORY_MIB",
        ),
        // Kn-dev spec p6/12 C21: one render or preview slot would let one tenant's half be the
        // whole, so it refuses to start.
        (Bootstrap { render_slots: 1, ..ok }, "KN_RENDER_SLOTS"),
        (Bootstrap { render_slots: 9, ..ok }, "KN_RENDER_SLOTS"),
        (Bootstrap { preview_slots: 1, ..ok }, "KN_PREVIEW_SLOTS"),
        (Bootstrap { preview_slots: 5, ..ok }, "KN_PREVIEW_SLOTS"),
        (
            Bootstrap {
                render_memory_mib: 511,
                ..ok
            },
            "KN_RENDER_MEMORY_MIB",
        ),
        (
            Bootstrap {
                render_memory_mib: 16_385,
                ..ok
            },
            "KN_RENDER_MEMORY_MIB",
        ),
    ] {
        let error = Sandbox::start(&bad).unwrap_err();
        assert!(error.to_string().starts_with(name), "{error}");
    }
}

/// Spec p4/11 D5: no compiled artifact is written, serialized or read back.
#[test]
fn compiled_code_is_never_written() {
    for (file, source) in [
        ("lib.rs", include_str!("lib.rs")),
        ("engine.rs", include_str!("engine.rs")),
        ("compile.rs", include_str!("compile.rs")),
        ("cache.rs", include_str!("cache.rs")),
        ("call.rs", include_str!("call.rs")),
    ] {
        for word in [
            ".serialize(",
            "deserialize(",
            "std::fs",
            "File::",
            "enable_incremental_compilation",
            "Cache::from_file",
        ] {
            assert!(!source.contains(word), "{file} names {word}");
        }
    }
    // The compile itself leaves the working directory as it was.
    let before = std::fs::read_dir(env!("CARGO_MANIFEST_DIR")).unwrap().count();
    let (sandbox, _) = shared();
    let compiled = probe(&sandbox);
    assert!(compiled.bytes() > 0);
    assert_eq!(std::fs::read_dir(env!("CARGO_MANIFEST_DIR")).unwrap().count(), before);
}

/// Spec p4/11 → Compilation: bytes that are not the pinned ones are never compiled or run.
#[test]
fn a_stored_digest_mismatch_is_never_run() {
    let (sandbox, _) = shared();
    let mut pinned = sha256(PROBE);
    pinned[0] ^= 1;
    assert_eq!(
        sandbox
            .compile(PROBE, &pinned, &Declared::component(WORLDS[0]))
            .unwrap_err(),
        CompileError::Digest
    );
    let mut tampered = PROBE.to_vec();
    *tampered.last_mut().unwrap() ^= 1;
    assert_eq!(
        sandbox
            .compile(&tampered, &sha256(PROBE), &Declared::component(WORLDS[0]))
            .unwrap_err(),
        CompileError::Digest
    );
}

#[tokio::test]
async fn compiles_run_on_the_compile_pool() {
    let (sandbox, _) = shared();
    let name = sandbox
        .on_compile_pool(|| std::thread::current().name().map(str::to_owned))
        .await
        .unwrap();
    assert_eq!(name.as_deref(), Some("kn-wasm-compile-0"));
    let pooled = Arc::clone(&sandbox);
    let compiled = sandbox.on_compile_pool(move || probe(&pooled)).await.unwrap();
    assert_eq!(compiled.digest(), &sha256(PROBE));
}
