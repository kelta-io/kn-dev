//! The fallback: QuickJS (rquickjs) in-process, one fresh `Runtime` + `Context` per invocation,
//! with QuickJS's own interrupt handler (wall-clock deadline), memory limit and stack limit.
//! It runs the same `runner/core.js` as the Wasm engine, so only the isolation differs.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::{Duration, Instant};

use kn_script_api::{
    DEFAULT_TIMEOUT_SECONDS, RUNNER_CORE_JS, ScriptBackend, ScriptRequest, ScriptResult,
    effective_timeout, messages, outcome_to_result, parse_runner_response, runner_request_json,
    source_is_blank,
};
use rquickjs::context::EvalOptions;
use rquickjs::{Context, Ctx, Function, Object, Persistent, Runtime, Value};

#[derive(Debug, Clone)]
pub struct QuickJsConfig {
    pub memory_limit_bytes: usize,
    pub max_stack_bytes: usize,
    pub log_cap_bytes: usize,
    pub default_timeout_seconds: u32,
}

impl Default for QuickJsConfig {
    fn default() -> Self {
        Self {
            memory_limit_bytes: 64 * 1024 * 1024,
            max_stack_bytes: 1024 * 1024,
            log_cap_bytes: 64 * 1024,
            default_timeout_seconds: DEFAULT_TIMEOUT_SECONDS,
        }
    }
}

/// A runtime + context with the runner core already evaluated, used once.
pub struct Prepared {
    // Field order matters: the saved functions and the context must drop before the runtime.
    start: Persistent<Function<'static>>,
    finish: Persistent<Function<'static>>,
    context: Context,
    runtime: Runtime,
    logs: Rc<RefCell<String>>,
    deadline: Rc<Cell<Option<Instant>>>,
    timed_out: Rc<Cell<bool>>,
}

#[derive(Debug, Clone, Default)]
pub struct QuickJsEngine {
    pub config: QuickJsConfig,
}

impl QuickJsEngine {
    pub fn new(config: QuickJsConfig) -> Self {
        Self { config }
    }

    /// Creates the runtime and context and evaluates the runner core (the part a pool of
    /// pre-initialized instances would do ahead of the request).
    pub fn prepare(&self) -> Result<Prepared, String> {
        let runtime = Runtime::new().map_err(|e| e.to_string())?;
        runtime.set_memory_limit(self.config.memory_limit_bytes);
        runtime.set_max_stack_size(self.config.max_stack_bytes);
        let deadline: Rc<Cell<Option<Instant>>> = Rc::new(Cell::new(None));
        let timed_out = Rc::new(Cell::new(false));
        {
            let deadline = Rc::clone(&deadline);
            let timed_out = Rc::clone(&timed_out);
            runtime.set_interrupt_handler(Some(Box::new(move || match deadline.get() {
                Some(d) if Instant::now() >= d => {
                    timed_out.set(true);
                    true
                }
                _ => false,
            })));
        }
        let context = Context::full(&runtime).map_err(|e| e.to_string())?;
        let logs = Rc::new(RefCell::new(String::new()));
        let log_cap = self.config.log_cap_bytes;
        let sink = Rc::clone(&logs);
        type Saved = (Persistent<Function<'static>>, Persistent<Function<'static>>);
        let (start, finish) = context.with(|ctx| -> Result<Saved, String> {
            let core: Function = ctx
                .eval_with_options(RUNNER_CORE_JS, global_sloppy())
                .map_err(|e| describe(&ctx, e))?;
            let write_log = Function::new(ctx.clone(), move |s: String| {
                let mut l = sink.borrow_mut();
                if l.len() + s.len() <= log_cap {
                    l.push_str(&s);
                }
            })
            .map_err(|e| describe(&ctx, e))?;
            let api: Object = core
                .call((ctx.globals(), write_log))
                .map_err(|e| describe(&ctx, e))?;
            let start: Function = api.get("start").map_err(|e| describe(&ctx, e))?;
            let finish: Function = api.get("finish").map_err(|e| describe(&ctx, e))?;
            Ok((
                Persistent::save(&ctx, start),
                Persistent::save(&ctx, finish),
            ))
        })?;
        Ok(Prepared {
            start,
            finish,
            context,
            runtime,
            logs,
            deadline,
            timed_out,
        })
    }

    pub fn execute(&self, request: &ScriptRequest) -> ScriptResult {
        let start = Instant::now();
        if source_is_blank(request.source.as_deref()) {
            return ScriptResult::failure(messages::SOURCE_REQUIRED.to_owned(), 0, String::new());
        }
        match self.prepare() {
            Ok(p) => self.run_prepared(p, request, start),
            Err(e) => ScriptResult::failure(
                format!("{}{e}", messages::EXECUTION_ERROR),
                0,
                String::new(),
            ),
        }
    }

    pub fn run_prepared(
        &self,
        p: Prepared,
        request: &ScriptRequest,
        start: Instant,
    ) -> ScriptResult {
        if source_is_blank(request.source.as_deref()) {
            return ScriptResult::failure(messages::SOURCE_REQUIRED.to_owned(), 0, String::new());
        }
        let timeout = effective_timeout(request, self.config.default_timeout_seconds);
        let input = runner_request_json(request);
        p.deadline.set(Some(
            Instant::now() + Duration::from_secs(u64::from(timeout)),
        ));
        // start() evaluates the script; then every pending promise job runs (GraalJS drains the
        // queue inside eval, before the result is converted); then finish() converts.
        let (start_fn, finish_fn) = (p.start.clone(), p.finish.clone());
        let started: Result<(), String> = p.context.with(|ctx| {
            let f = start_fn.restore(&ctx).map_err(|e| describe(&ctx, e))?;
            f.call::<_, ()>((input,)).map_err(|e| describe(&ctx, e))
        });
        if started.is_ok() {
            // A job that throws only rejects its promise; Err here means the interrupt fired.
            while let Ok(true) = p.runtime.execute_pending_job() {}
        }
        let outcome: Result<String, String> = started.and_then(|()| {
            p.context.with(|ctx| {
                let f = finish_fn.restore(&ctx).map_err(|e| describe(&ctx, e))?;
                f.call::<_, String>(()).map_err(|e| describe(&ctx, e))
            })
        });
        let ms = start.elapsed().as_millis() as u64;
        let log_text = p.logs.borrow().clone();
        if p.timed_out.get() {
            return ScriptResult::failure(messages::timed_out(timeout), ms, log_text);
        }
        let usage = p.runtime.memory_usage();
        let near_limit = usage.malloc_limit > 0
            && usage.malloc_size as f64 >= 0.9 * self.config.memory_limit_bytes as f64;
        match outcome {
            Ok(text) => match parse_runner_response(&text) {
                Ok(o) => {
                    let r = outcome_to_result(o, ms, log_text);
                    // QuickJS throws `InternalError: out of memory`, or `null` when it cannot
                    // even allocate the error. A failed script still holding memory near the
                    // cap ran out of it, whatever the thrown value says.
                    let oom = !r.success
                        && (near_limit
                            || r.error_message
                                .as_deref()
                                .is_some_and(|m| m.contains("out of memory")));
                    if oom {
                        return ScriptResult::failure(
                            messages::memory_limit(self.config.memory_limit_bytes),
                            ms,
                            r.logs,
                        );
                    }
                    r
                }
                Err(bad) => ScriptResult::failure(
                    format!("{}{bad}", messages::EXECUTION_ERROR),
                    ms,
                    log_text,
                ),
            },
            Err(e) if e.contains("out of memory") || near_limit => ScriptResult::failure(
                messages::memory_limit(self.config.memory_limit_bytes),
                ms,
                log_text,
            ),
            Err(e) => {
                ScriptResult::failure(format!("{}{e}", messages::EXECUTION_ERROR), ms, log_text)
            }
        }
    }
}

fn global_sloppy() -> EvalOptions {
    let mut o = EvalOptions::default();
    o.global = true;
    o.strict = false;
    o
}

fn describe(ctx: &Ctx<'_>, e: rquickjs::Error) -> String {
    if matches!(e, rquickjs::Error::Exception) {
        let v: Value = ctx.catch();
        if let Some(obj) = v.as_object() {
            let name: Option<String> = obj.get("name").ok();
            let message: Option<String> = obj.get("message").ok();
            return format!(
                "{}: {}",
                name.unwrap_or_else(|| "Error".into()),
                message.unwrap_or_default()
            );
        }
        if let Some(s) = v.as_string() {
            return s.to_string().unwrap_or_default();
        }
        return format!("{v:?}");
    }
    e.to_string()
}

impl ScriptBackend for QuickJsEngine {
    fn name(&self) -> &'static str {
        "rquickjs"
    }

    fn execute(&self, request: &ScriptRequest) -> ScriptResult {
        QuickJsEngine::execute(self, request)
    }
}
