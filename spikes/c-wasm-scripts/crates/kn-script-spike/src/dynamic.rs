//! Measures javy's dynamic-linking mode: the 1.3 MB QuickJS plugin module plus an ~11 KB runner
//! module that imports it, both instantiated per invocation in one store. Compared with the
//! static engine (plugin + runner bytecode in one module) on the same request.

use std::time::Instant;

use anyhow::{Context, Result};
use kn_script_api::{ScriptRequest, runner_request_json};
use wasmtime::{
    Config, Engine, InstanceAllocationStrategy, Linker, Module, PoolingAllocationConfig, Store,
};
use wasmtime_wasi::WasiCtxBuilder;
use wasmtime_wasi::p1::WasiP1Ctx;
use wasmtime_wasi::p2::pipe::{MemoryInputPipe, MemoryOutputPipe};

use crate::spike_dir;

fn engine() -> Result<Engine> {
    let mut c = Config::new();
    c.memory_init_cow(true);
    let mut pool = PoolingAllocationConfig::new();
    pool.total_core_instances(16)
        .total_memories(16)
        .total_tables(16)
        .max_memory_size(64 << 20)
        .linear_memory_keep_resident(4 << 20);
    c.allocation_strategy(InstanceAllocationStrategy::Pooling(pool));
    Ok(Engine::new(&c)?)
}

pub fn run(args: &[String]) -> Result<()> {
    let n: usize = args.first().and_then(|s| s.parse().ok()).unwrap_or(2000);
    let engine = engine()?;
    let dir = spike_dir().join("build");
    let plugin = Module::from_file(&engine, dir.join("javy-plugin.wasm"))?;
    let runner = Module::from_file(&engine, dir.join("kn-runner-dynamic.wasm"))?;
    let mut linker: Linker<WasiP1Ctx> = Linker::new(&engine);
    wasmtime_wasi::p1::add_to_linker_sync(&mut linker, |c| c)?;
    let plugin_pre = linker.instantiate_pre(&plugin)?;

    let req = ScriptRequest {
        source: Some("2 + 3".into()),
        bindings: Some(serde_json::Map::new()),
        ..ScriptRequest::default()
    };
    let input = runner_request_json(&req);
    let once = |print: bool| -> Result<f64> {
        let t0 = Instant::now();
        let out = MemoryOutputPipe::new(1 << 20);
        let err = MemoryOutputPipe::new(1 << 16);
        let wasi = WasiCtxBuilder::new()
            .stdin(MemoryInputPipe::new(input.clone().into_bytes()))
            .stdout(out.clone())
            .stderr(err.clone())
            .build_p1();
        let mut store = Store::new(&engine, wasi);
        let p = plugin_pre.instantiate(&mut store)?;
        let imports = [
            p.get_export(&mut store, "cabi_realloc")
                .context("cabi_realloc")?,
            p.get_export(&mut store, "invoke").context("invoke")?,
            p.get_export(&mut store, "memory").context("memory")?,
        ];
        let r = wasmtime::Instance::new(&mut store, &runner, &imports)?;
        let start = r.get_typed_func::<(), ()>(&mut store, "_start")?;
        let res = start.call(&mut store, ());
        let us = t0.elapsed().as_secs_f64() * 1e6;
        if print {
            println!(
                "dynamic: call={res:?} stdout={} stderr={}",
                String::from_utf8_lossy(&out.contents()),
                String::from_utf8_lossy(&err.contents())
            );
        }
        Ok(us)
    };
    once(true)?;
    let mut v: Vec<f64> = (0..n).map(|_| once(false)).collect::<Result<_>>()?;
    v.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    println!(
        "dynamic trivial x{n}: p50 {:.0} us, p99 {:.0} us (plugin {} B + runner {} B)",
        v[n / 2],
        v[(n * 99) / 100],
        std::fs::metadata(dir.join("javy-plugin.wasm"))?.len(),
        std::fs::metadata(dir.join("kn-runner-dynamic.wasm"))?.len()
    );
    Ok(())
}
