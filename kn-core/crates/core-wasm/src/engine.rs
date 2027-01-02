//! The engine (spec p4/11 → The sandbox): one per process, built in `main()` from the bootstrap
//! config. The pooling allocator is the instance pool; guests run on their own tokio runtime and
//! compiles on their own threads, so neither ever runs on the runtime that serves requests.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError, mpsc};
use std::time::Duration;

use sha2::{Digest as _, Sha256};
use wasmtime::component::Linker;
use wasmtime::{Config, Engine, InstanceAllocationStrategy, PoolingAllocationConfig};

use crate::caps;
use crate::compile::Digest;
use crate::shares::{Clock, Shares, SystemClock};
use crate::state::{State, Ticks};

/// The bootstrap values (rule 6): fixed when the engine and its threads are built.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Bootstrap {
    /// `KN_WASM_POOL_SLOTS`: instances one process runs at once.
    pub pool_slots: u32,
    /// `KN_WASM_THREADS`: the guest runtime's worker threads.
    pub threads: usize,
    /// `KN_WASM_COMPILE_THREADS`: the compile pool's threads.
    pub compile_threads: usize,
    /// `KN_WASM_MEMORY_MIB`: the memory of all stores running at once.
    pub memory_mib: u64,
    /// `KN_RENDER_SLOTS` (kn-dev spec p6/12 C21): generations one process runs at once.
    pub render_slots: u32,
    /// `KN_PREVIEW_SLOTS`: previews one process runs at once.
    pub preview_slots: u32,
    /// `KN_RENDER_MEMORY_MIB`: the memory of all renders running at once.
    pub render_memory_mib: u64,
    /// `KN_SCRIPT_SLOTS` (kn-dev spec p8/42 R14): flow scripts one process runs at once.
    pub script_slots: u32,
}

impl Default for Bootstrap {
    fn default() -> Self {
        Self {
            pool_slots: 64,
            threads: 2,
            compile_threads: 1,
            memory_mib: 2048,
            render_slots: 2,
            preview_slots: 2,
            render_memory_mib: 2048,
            script_slots: 8,
        }
    }
}

/// Why the sandbox did not start. A service exits `78` on either.
#[derive(Debug, thiserror::Error)]
pub enum StartError {
    /// A bootstrap value out of its range.
    #[error("{name} must be {min} to {max}, not {value}")]
    Range {
        /// The variable.
        name: &'static str,
        /// The least value.
        min: u64,
        /// The most.
        max: u64,
        /// What it was.
        value: u64,
    },
    /// The engine, its pool or a thread could not be built.
    #[error("the wasm engine could not start: {0}")]
    Engine(String),
}

impl Bootstrap {
    /// Checks every value's range.
    ///
    /// # Errors
    ///
    /// [`StartError::Range`] for the first value out of range.
    pub fn validate(&self) -> Result<(), StartError> {
        let range = |name, value: u64, min: u64, max: u64| {
            if (min..=max).contains(&value) {
                Ok(())
            } else {
                Err(StartError::Range { name, min, max, value })
            }
        };
        range(
            "KN_WASM_POOL_SLOTS",
            u64::from(self.pool_slots),
            1,
            u64::from(caps::POOL_SLOTS),
        )?;
        range("KN_WASM_THREADS", self.threads as u64, 1, caps::THREADS as u64)?;
        range(
            "KN_WASM_COMPILE_THREADS",
            self.compile_threads as u64,
            1,
            caps::COMPILE_THREADS as u64,
        )?;
        range(
            "KN_WASM_MEMORY_MIB",
            self.memory_mib,
            caps::PROCESS_MEMORY_MIB.0,
            caps::PROCESS_MEMORY_MIB.1,
        )?;
        range(
            "KN_RENDER_SLOTS",
            u64::from(self.render_slots),
            u64::from(caps::RENDER_SLOTS.0),
            u64::from(caps::RENDER_SLOTS.1),
        )?;
        range(
            "KN_PREVIEW_SLOTS",
            u64::from(self.preview_slots),
            u64::from(caps::PREVIEW_SLOTS.0),
            u64::from(caps::PREVIEW_SLOTS.1),
        )?;
        range(
            "KN_RENDER_MEMORY_MIB",
            self.render_memory_mib,
            caps::RENDER_PROCESS_MEMORY_MIB.0,
            caps::RENDER_PROCESS_MEMORY_MIB.1,
        )?;
        range(
            "KN_SCRIPT_SLOTS",
            u64::from(self.script_slots),
            u64::from(caps::SCRIPT_SLOTS.0),
            u64::from(caps::SCRIPT_SLOTS.1),
        )
    }

    /// The pool's instances: the write hooks' slots, and the render, preview and script slots beside them.
    #[must_use]
    pub fn total_slots(&self) -> u32 {
        self.pool_slots + self.render_slots + self.preview_slots + self.script_slots
    }
}

/// What advances the epoch.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Epoch {
    /// One dedicated OS thread, every [`caps::EPOCH_TICK_MS`]. Never a tokio task.
    Thread,
    /// Only [`Sandbox::tick`]: tests advance the epoch by hand.
    Manual,
}

/// The engine's settings, as text: what the config snapshot test pins and the compiled-cache
/// fingerprint hashes. [`config`] sets exactly these.
#[must_use]
pub fn settings() -> Vec<(&'static str, String)> {
    vec![
        ("wasmtime", "50.0.5".to_owned()),
        ("component-model", "on".to_owned()),
        ("async", "on".to_owned()),
        ("consume-fuel", "on".to_owned()),
        ("epoch-interruption", "on".to_owned()),
        ("memory-init-cow", "on".to_owned()),
        ("nan-canonicalization", "on".to_owned()),
        ("relaxed-simd-deterministic", "on".to_owned()),
        ("spectre-mitigations", "default".to_owned()),
        ("parallel-compilation", "off".to_owned()),
        ("async-stack-zeroing", "on".to_owned()),
        ("code-cache", "off".to_owned()),
        ("max-wasm-stack", caps::WASM_STACK_BYTES.to_string()),
        ("async-stack-size", caps::ASYNC_STACK_BYTES.to_string()),
        ("threads", "off".to_owned()),
        ("shared-memory", "off".to_owned()),
        ("memory64", "off".to_owned()),
        ("gc", "off".to_owned()),
        ("exceptions", "off".to_owned()),
        ("stack-switching", "off".to_owned()),
        ("wide-arithmetic", "off".to_owned()),
        ("custom-page-sizes", "off".to_owned()),
        ("component-model-async", "off".to_owned()),
        ("slot-memory-bytes", caps::SLOT_MEMORY_BYTES.to_string()),
        ("memories-per-component", caps::MEMORIES_PER_COMPONENT.to_string()),
        ("tables-per-component", caps::TABLES_PER_COMPONENT.to_string()),
        (
            "core-instances-per-component",
            caps::CORE_INSTANCES_PER_COMPONENT.to_string(),
        ),
        ("table-elements", caps::TABLE_ELEMENTS.to_string()),
    ]
}

/// The engine's config for `slots` pool slots. The features wasmtime is built without (its
/// on-disk code cache, parallel compilation, threads, GC, stack switching, component-model
/// async) cannot be turned on here: see `Cargo.toml`.
fn config(slots: u32) -> Config {
    let mut pool = PoolingAllocationConfig::new();
    pool.total_component_instances(slots)
        .total_core_instances(slots * caps::CORE_INSTANCES_PER_COMPONENT)
        .total_memories(slots * caps::MEMORIES_PER_COMPONENT)
        .total_tables(slots * caps::TABLES_PER_COMPONENT)
        .total_stacks(slots)
        .max_memory_size(caps::SLOT_MEMORY_BYTES)
        .max_memories_per_component(caps::MEMORIES_PER_COMPONENT)
        .max_memories_per_module(caps::MEMORIES_PER_COMPONENT)
        .max_tables_per_component(caps::TABLES_PER_COMPONENT)
        .max_tables_per_module(caps::TABLES_PER_COMPONENT)
        .max_core_instances_per_component(caps::CORE_INSTANCES_PER_COMPONENT)
        .table_elements(caps::TABLE_ELEMENTS)
        .max_core_instance_size(caps::CORE_INSTANCE_BYTES)
        .max_component_instance_size(caps::COMPONENT_INSTANCE_BYTES);

    let mut config = Config::new();
    config
        .wasm_component_model(true)
        .consume_fuel(true)
        .epoch_interruption(true)
        .memory_init_cow(true)
        .cranelift_nan_canonicalization(true)
        .relaxed_simd_deterministic(true)
        .async_stack_zeroing(true)
        .max_wasm_stack(caps::WASM_STACK_BYTES)
        .async_stack_size(caps::ASYNC_STACK_BYTES)
        .shared_memory(false)
        .wasm_memory64(false)
        .wasm_wide_arithmetic(false)
        .wasm_custom_page_sizes(false)
        .concurrency_support(false)
        .memory_reservation(caps::SLOT_MEMORY_BYTES as u64)
        .memory_may_move(false)
        .allocation_strategy(InstanceAllocationStrategy::Pooling(pool));
    config
}

type Job = Box<dyn FnOnce() + Send + 'static>;

/// The one sandbox of a process.
pub struct Sandbox {
    engine: Engine,
    linker: Linker<State>,
    fingerprint: Digest,
    slots: u32,
    pub(crate) shares: Arc<Shares>,
    pub(crate) ticks: Arc<Ticks>,
    guests: Mutex<Option<tokio::runtime::Runtime>>,
    guest_handle: tokio::runtime::Handle,
    /// The renders' own runtime (kn-dev spec p6/12 C21): `KN_RENDER_SLOTS + KN_PREVIEW_SLOTS`
    /// threads, apart from the hooks'.
    renderers: Mutex<Option<tokio::runtime::Runtime>>,
    render_handle: tokio::runtime::Handle,
    pub(crate) render_slots: Arc<crate::render::RenderSlots>,
    /// The flow scripts' own runtime and share (kn-dev spec p8/42 R14): a script never holds a
    /// write hook's thread, place, fuel or memory.
    scripts: Mutex<Option<tokio::runtime::Runtime>>,
    script_handle: tokio::runtime::Handle,
    pub(crate) script_shares: Arc<Shares>,
    compilers: Mutex<Option<mpsc::Sender<Job>>>,
    stop: Arc<AtomicBool>,
    /// The JavaScript engine, compiled when the first bundle needs it.
    pub(crate) js: crate::js::EngineSlot,
}

impl std::fmt::Debug for Sandbox {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Sandbox")
            .field("slots", &self.slots)
            .finish_non_exhaustive()
    }
}

impl Sandbox {
    /// Builds the engine, its pool, the guest runtime, the compile pool and the epoch thread.
    ///
    /// # Errors
    ///
    /// [`StartError`]: a value out of range, or the engine could not be built.
    pub fn start(bootstrap: &Bootstrap) -> Result<Arc<Self>, StartError> {
        Self::start_with(bootstrap, Epoch::Thread, Arc::new(SystemClock::default()))
    }

    /// [`Sandbox::start`] with the epoch and the fuel buckets' clock chosen: tests drive both.
    ///
    /// # Errors
    ///
    /// As [`Sandbox::start`].
    pub fn start_with(bootstrap: &Bootstrap, epoch: Epoch, clock: Arc<dyn Clock>) -> Result<Arc<Self>, StartError> {
        bootstrap.validate()?;
        let failed = |error: &dyn std::fmt::Display| StartError::Engine(error.to_string());
        // The vendored JavaScript engine is the pinned one, or the process does not start.
        crate::js::check_engine().map_err(|e| failed(&e))?;
        let engine = Engine::new(&config(bootstrap.total_slots())).map_err(|e| failed(&e))?;
        let linker = crate::linker::linker(&engine).map_err(|e| failed(&e))?;

        let mut hasher = Sha256::new();
        for (name, value) in settings() {
            hasher.update(name.as_bytes());
            hasher.update([0]);
            hasher.update(value.as_bytes());
            hasher.update([0]);
        }

        let guests = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(bootstrap.threads)
            .thread_name("kn-wasm-guest")
            .enable_time()
            .build()
            .map_err(|e| failed(&e))?;
        let renderers = tokio::runtime::Builder::new_multi_thread()
            .worker_threads((bootstrap.render_slots + bootstrap.preview_slots) as usize)
            .thread_name("kn-wasm-render")
            .enable_time()
            .build()
            .map_err(|e| failed(&e))?;

        let scripts = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(bootstrap.threads)
            .thread_name("kn-wasm-script")
            .enable_time()
            .build()
            .map_err(|e| failed(&e))?;

        let (jobs, queue) = mpsc::channel::<Job>();
        let queue = Arc::new(Mutex::new(queue));
        for n in 0..bootstrap.compile_threads {
            let queue = Arc::clone(&queue);
            std::thread::Builder::new()
                .name(format!("kn-wasm-compile-{n}"))
                .spawn(move || {
                    loop {
                        let job = queue.lock().unwrap_or_else(PoisonError::into_inner).recv();
                        match job {
                            Ok(job) => job(),
                            Err(_) => return,
                        }
                    }
                })
                .map_err(|e| failed(&e))?;
        }

        let ticks = Arc::new(Ticks::default());
        let stop = Arc::new(AtomicBool::new(false));
        if epoch == Epoch::Thread {
            let (engine, ticks, stop) = (engine.clone(), Arc::clone(&ticks), Arc::clone(&stop));
            std::thread::Builder::new()
                .name("kn-wasm-epoch".to_owned())
                .spawn(move || {
                    while !stop.load(Ordering::Relaxed) {
                        std::thread::sleep(Duration::from_millis(caps::EPOCH_TICK_MS));
                        ticks.advance();
                        engine.increment_epoch();
                    }
                })
                .map_err(|e| failed(&e))?;
        }

        let memory = usize::try_from(bootstrap.memory_mib << 20).unwrap_or(usize::MAX);
        Ok(Arc::new(Self {
            fingerprint: hasher.finalize().into(),
            slots: bootstrap.pool_slots,
            shares: Shares::new(bootstrap.pool_slots, memory, Arc::clone(&clock)),
            ticks,
            guest_handle: guests.handle().clone(),
            guests: Mutex::new(Some(guests)),
            render_handle: renderers.handle().clone(),
            renderers: Mutex::new(Some(renderers)),
            render_slots: crate::render::RenderSlots::new(
                bootstrap.render_slots,
                bootstrap.preview_slots,
                usize::try_from(bootstrap.render_memory_mib << 20).unwrap_or(usize::MAX),
            ),
            script_handle: scripts.handle().clone(),
            scripts: Mutex::new(Some(scripts)),
            script_shares: Shares::halved(bootstrap.script_slots, clock),
            compilers: Mutex::new(Some(jobs)),
            stop,
            engine,
            linker,
            js: crate::js::EngineSlot::default(),
        }))
    }

    pub(crate) fn engine(&self) -> &Engine {
        &self.engine
    }

    pub(crate) fn linker(&self) -> &Linker<State> {
        &self.linker
    }

    pub(crate) fn guests(&self) -> &tokio::runtime::Handle {
        &self.guest_handle
    }

    pub(crate) fn renderers(&self) -> &tokio::runtime::Handle {
        &self.render_handle
    }

    pub(crate) fn scripts(&self) -> &tokio::runtime::Handle {
        &self.script_handle
    }

    /// Flow scripts running now.
    #[must_use]
    pub fn scripts_in_use(&self) -> u32 {
        self.script_shares.in_use()
    }

    /// The engine config's fingerprint: part of every compiled-cache key.
    #[must_use]
    pub fn fingerprint(&self) -> &Digest {
        &self.fingerprint
    }

    /// The pool's slots.
    #[must_use]
    pub fn slots(&self) -> u32 {
        self.slots
    }

    /// Instances running now (`kn.wasm.pool.in_use`).
    #[must_use]
    pub fn in_use(&self) -> u32 {
        self.shares.in_use()
    }

    /// Guest memory held by running stores now, in bytes.
    #[must_use]
    pub fn memory_in_use(&self) -> usize {
        self.shares.memory()
    }

    /// Advances the epoch by one tick. The epoch thread does this; with [`Epoch::Manual`], only
    /// the caller does.
    pub fn tick(&self) {
        self.ticks.advance();
        self.engine.increment_epoch();
    }

    /// Times a guest gave its worker thread back at an epoch tick, since the process started.
    #[must_use]
    pub fn yields(&self) -> u64 {
        self.ticks.yields()
    }

    /// Runs `job` on the compile pool and answers when it is done. `None`: the pool is gone.
    pub async fn on_compile_pool<T: Send + 'static>(&self, job: impl FnOnce() -> T + Send + 'static) -> Option<T> {
        let (done, result) = tokio::sync::oneshot::channel();
        let job: Job = Box::new(move || {
            // A waiter that gave up is no error: the compile still fills the cache.
            let _ = done.send(job());
        });
        self.compilers
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_ref()?
            .send(job)
            .ok()?;
        result.await.ok()
    }
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        // The compile threads end when their queue closes.
        self.compilers.lock().unwrap_or_else(PoisonError::into_inner).take();
        // A runtime may not be dropped inside another runtime's worker.
        if let Some(guests) = self.guests.lock().unwrap_or_else(PoisonError::into_inner).take() {
            guests.shutdown_background();
        }
        if let Some(renderers) = self.renderers.lock().unwrap_or_else(PoisonError::into_inner).take() {
            renderers.shutdown_background();
        }
        if let Some(scripts) = self.scripts.lock().unwrap_or_else(PoisonError::into_inner).take() {
            scripts.shutdown_background();
        }
    }
}
