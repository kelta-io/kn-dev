//! `view_open` (kn-dev spec p8/37 R16–R19d; a security path): a view's first reads in one call.
//! kn-mcp runs the UI core the View runs ([`UiCore`]), sends the reads it asks for as the relay
//! would, feeds each answer back, and answers what it sent, until the core asks for nothing more
//! or a bound is met. The session and all it held are dropped with the call.
//!
//! The input is the caller's, whatever the View meant to send: `origin` picks the checks and
//! grants nothing, the permissions are the catalog's, and every read is admitted as
//! `view_request` admits it. The definition's check and the core's steps run on blocking threads,
//! at most `mcp.max-view-cores` at once ([`ViewCores`]).

use std::collections::{BTreeSet, VecDeque};
use std::sync::{Arc, LazyLock, Mutex, PoisonError};
use std::time::Duration;

use futures::StreamExt;
use futures::stream::FuturesUnordered;
use http::StatusCode;
use kn_module::Slot;
use kn_ui_core::UiCore;
use serde_json::{Map, Value, json};
use tokio::time::Instant;

use crate::catalog::Catalog;
use crate::metrics::{Metrics, ViewOpenOutcome, ViewRequestOutcome};
use crate::operations::Operations;
use crate::parts::Definitions;
use crate::platform::{Api, ApiError};
use crate::schema_deref;
use crate::tools::{ToolResult, invalid, problems};
use crate::transport::Settings;
use crate::view::{self, Check, Checking, Problem, VIEW_URI};

/// `view_open`.
pub const VIEW_OPEN: &str = "view_open";
/// The result's `contractVersion`.
pub const CONTRACT_VERSION: u64 = 1;
/// A step of the core that did not end (R17a): the View falls back to its relays.
pub const VIEW_OPEN_FAILED: &str = "VIEW_OPEN_FAILED";
/// The whole text content (R19c): the answers are in `structuredContent` only.
pub const TEXT: &str = "The first reads of a Kelta view, for the view app.";
/// The bound of an admin-written definition, and of `params`, `routes` and `context` together
/// (R16a): the most `max-view-bytes` can be.
pub const MAX_INPUT_BYTES: usize = 262_144;

/// The contract, kn-protocol `schemas/mcp/view-open.v1` (rule 9).
pub const SCHEMA: &str = include_str!("../mcp-schemas/view-open.v1.schema.json");
/// The View's compiled catalog and client settings (C7), written by the `@kn/mcp-view` build.
const CORE_CATALOG: &str = include_str!("../view-catalog/core-catalog.json");

const OPEN_FILE: &str = "view-open.v1.schema.json";
const RESULT_FILE: &str = "view-result.v1.schema.json";

fn parsed(text: &str) -> Value {
    serde_json::from_str(text).unwrap_or(Value::Null)
}

static DOCUMENTS: LazyLock<[(&'static str, Value); 2]> = LazyLock::new(|| {
    [
        (OPEN_FILE, parsed(SCHEMA)),
        (RESULT_FILE, parsed(view::RESULT_SCHEMA)),
    ]
});

/// `view_open`'s input schema, dereferenced once per process.
pub static INPUT: LazyLock<Value> = LazyLock::new(|| {
    let input = DOCUMENTS
        .first()
        .and_then(|(_, document)| document.pointer("/$defs/input"));
    input
        .and_then(|input| {
            schema_deref::inline(
                input,
                OPEN_FILE,
                &schema_deref::Files(&*DOCUMENTS),
                schema_deref::Options {
                    open_cycles: true,
                    drop_identifiers: true,
                },
            )
        })
        .unwrap_or(Value::Null)
});

static CORE: LazyLock<Value> = LazyLock::new(|| parsed(CORE_CATALOG));

/// `tools/list`'s `view_open` (R16): offered to the View, never to the model.
pub fn tool() -> Value {
    json!({
        "name": VIEW_OPEN,
        "title": "View open",
        "description": "Used by the Kelta view app only. The first reads of a view, as you, in one call. Call the named tools instead.",
        "inputSchema": INPUT.clone(),
        "annotations": {"readOnlyHint": true, "openWorldHint": false},
        "_meta": {"ui": {"resourceUri": VIEW_URI, "visibility": ["app"]}},
    })
}

// ---------------------------------------------------------------------------------------------
// The places a core steps in (R17a)
// ---------------------------------------------------------------------------------------------

/// Why a job on a blocking thread gave nothing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Halt {
    /// The call's time bound came first.
    Late,
    /// The job panicked.
    Failed,
}

/// The process's places for a definition's check and a core's step, `mcp.max-view-cores` of them.
/// A step cannot be interrupted, so its place is its own until it ends, whatever became of the
/// call.
#[derive(Clone, Debug)]
pub struct ViewCores {
    limit: tokio::sync::watch::Receiver<usize>,
    running: Arc<Mutex<usize>>,
    freed: Arc<tokio::sync::Notify>,
}

impl Default for ViewCores {
    fn default() -> Self {
        Self::new(tokio::sync::watch::channel(crate::settings::DEFAULT_MAX_VIEW_CORES as usize).1)
    }
}

/// One held place.
struct Place(ViewCores);

impl Drop for Place {
    fn drop(&mut self) {
        let mut running = self.0.running();
        *running = running.saturating_sub(1);
        drop(running);
        self.0.freed.notify_waiters();
    }
}

impl ViewCores {
    /// Places whose count follows `limit`.
    pub fn new(limit: tokio::sync::watch::Receiver<usize>) -> Self {
        Self {
            limit,
            running: Arc::default(),
            freed: Arc::default(),
        }
    }

    fn running(&self) -> std::sync::MutexGuard<'_, usize> {
        self.running.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn try_place(&self) -> Option<Place> {
        let limit = (*self.limit.borrow()).max(1);
        let mut running = self.running();
        if *running >= limit {
            return None;
        }
        *running += 1;
        drop(running);
        Some(Place(self.clone()))
    }

    /// A place, once one is free before `until`.
    async fn place(&self, until: Instant) -> Option<Place> {
        let mut limit = self.limit.clone();
        loop {
            let freed = self.freed.notified();
            tokio::pin!(freed);
            // Listening before looking: a place freed between the two is not missed.
            freed.as_mut().enable();
            if let Some(place) = self.try_place() {
                return Some(place);
            }
            let raised = async {
                if limit.changed().await.is_err() {
                    std::future::pending::<()>().await;
                }
            };
            tokio::select! {
                () = freed => {}
                () = raised => {}
                () = tokio::time::sleep_until(until) => return None,
            }
        }
    }

    /// `job` on a blocking thread, in a place taken before `until`.
    ///
    /// # Errors
    /// [`Halt`].
    pub async fn run<T: Send + 'static>(
        &self,
        until: Instant,
        job: impl FnOnce() -> T + Send + 'static,
    ) -> Result<T, Halt> {
        if Instant::now() >= until {
            return Err(Halt::Late);
        }
        let place = self.place(until).await.ok_or(Halt::Late)?;
        let step = tokio::task::spawn_blocking(move || {
            let _place = place;
            job()
        });
        match tokio::time::timeout_at(until, step).await {
            Ok(Ok(done)) => Ok(done),
            Ok(Err(_)) => Err(Halt::Failed),
            Err(_) => Err(Halt::Late),
        }
    }
}

// ---------------------------------------------------------------------------------------------
// The call
// ---------------------------------------------------------------------------------------------

/// Takes one more in-flight slot of the caller's and the process's, without waiting (R19d).
pub type Slots<'a> = Box<dyn Fn() -> Option<Slot> + Send + Sync + 'a>;

/// What a `view_open` runs with beside its arguments.
pub struct Opening<'a> {
    /// The install's settings, and the workspace's slug.
    pub settings: &'a Settings,
    /// When the call began.
    pub began: Instant,
    /// The route's deadline.
    pub deadline: Option<Instant>,
    /// The process's places.
    pub cores: &'a ViewCores,
    /// The slots of the further reads; `None` in a process without a limiter.
    pub slots: Option<&'a Slots<'a>>,
}

impl Opening<'_> {
    /// When the call stops (R19): `view-open-wait-ms` since it began, or the deadline less 2 s.
    fn until(&self) -> Instant {
        let wait = self.began + Duration::from_millis(self.settings.view_open_wait_ms);
        self.deadline.map_or(wait, |deadline| {
            wait.min(
                deadline
                    .checked_sub(view::DEADLINE_MARGIN)
                    .unwrap_or(deadline),
            )
        })
    }

    fn slot(&self) -> Option<Slot> {
        self.slots
            .map_or_else(|| Some(Slot::unbounded()), |slot| slot())
    }
}

/// The core as [`open`] drives it: `core-input.v1` in, `core-effect.v1` out.
trait Core: Send + 'static {
    fn step(&mut self, input: &Value) -> Vec<Value>;
}

impl Core for UiCore {
    fn step(&mut self, input: &Value) -> Vec<Value> {
        self.handle(input, None).effects
    }
}

/// A checked input.
#[derive(Debug)]
struct Input {
    definition: Value,
    params: Value,
    routes: Vec<Value>,
    context: Value,
    check: Check,
}

fn size_of(value: Option<&Value>) -> usize {
    value.map_or(0, |value| {
        serde_json::to_vec(value).map_or(usize::MAX, |bytes| bytes.len())
    })
}

/// R16, R16a: `arguments` measured, then checked against the contract.
#[allow(clippy::result_large_err)]
fn input_of(arguments: &Value, max_view_bytes: usize) -> Result<Input, ToolResult> {
    let origin = arguments.get("origin").and_then(Value::as_str);
    let written_by_admin = matches!(origin, Some("saved" | "record"));
    let most = if written_by_admin {
        MAX_INPUT_BYTES
    } else {
        max_view_bytes
    };
    if size_of(arguments.get("definition")) > most {
        return Err(invalid(
            "/definition",
            format!("The definition is over {most} bytes"),
        ));
    }
    let rest = ["params", "routes", "context"]
        .iter()
        .fold(0_usize, |sum, name| {
            sum.saturating_add(size_of(arguments.get(*name)))
        });
    if rest > MAX_INPUT_BYTES {
        return Err(invalid(
            "",
            format!("params, routes and context are over {MAX_INPUT_BYTES} bytes together"),
        ));
    }
    if let Some((pointer, detail)) = problems(&INPUT, arguments).into_iter().next() {
        return Err(invalid(&pointer, detail));
    }
    let member = |name: &str| arguments.get(name).cloned().unwrap_or(Value::Null);
    let context = member("context");
    let text = |name: &str| {
        context
            .get(name)
            .and_then(Value::as_str)
            .unwrap_or_default()
    };
    if jiff_tzdb::get(text("timeZone")).is_none() {
        return Err(invalid("/context/timeZone", "not a known time zone"));
    }
    if text("now").parse::<jiff::Timestamp>().is_err() {
        return Err(invalid("/context/now", "not an RFC 3339 instant"));
    }
    let routes = member("routes").as_array().cloned().unwrap_or_default();
    let mut names: BTreeSet<String> = routes
        .iter()
        .filter_map(|route| route.get("name")?.as_str().map(str::to_owned))
        .collect();
    if origin == Some("draft") {
        // A draft's result names no route (p8/17 R21), though `show_record` checked its links:
        // the ones it navigates to are taken as they are. No link is followed here.
        route_ids(
            arguments.get("definition").unwrap_or(&Value::Null),
            &mut names,
        );
    }
    let check = match origin {
        Some("saved" | "record") => Check::Saved(names),
        Some("draft") => Check::Draft(names),
        _ => Check::Agent,
    };
    Ok(Input {
        definition: member("definition"),
        params: member("params"),
        // As the View: a model-written view or draft never links into the workspace (p8/10 Q4).
        routes: if written_by_admin { routes } else { Vec::new() },
        context,
        check,
    })
}

fn route_ids(node: &Value, names: &mut BTreeSet<String>) {
    match node {
        Value::Object(members) => {
            if let Some(route) = members.get("routeId").and_then(Value::as_str) {
                names.insert(route.to_owned());
            }
            members.values().for_each(|value| route_ids(value, names));
        }
        Value::Array(items) => items.iter().for_each(|item| route_ids(item, names)),
        _ => {}
    }
}

/// The problems of `input`'s definition (R3), each check on a blocking thread; the first problem
/// is the refusal.
async fn problem_of(
    catalog: &Catalog,
    definitions: &dyn Definitions,
    input: &Input,
    cores: &ViewCores,
    until: Instant,
) -> Result<Result<Option<Problem>, Halt>, ApiError> {
    let mut catalog = catalog.clone();
    let mut checking = Checking::default();
    let definition = Arc::new(input.definition.clone());
    let mut found = None;
    while let Some(names) = checking.next(&catalog, &definition) {
        if names.as_ref().is_none_or(|names| !names.is_empty()) {
            match tokio::time::timeout_at(until, definitions.schemas(names)).await {
                Ok(schemas) => catalog.define(&schemas?),
                Err(_) => return Ok(Err(Halt::Late)),
            }
        }
        let (definition, check, whole) = (definition.clone(), input.check.clone(), catalog.clone());
        let checked = cores.run(until, move || {
            check.run(&whole, &definition).into_iter().next()
        });
        found = match checked.await {
            Ok(found) => found,
            Err(halt) => return Ok(Err(halt)),
        };
        if found.is_none() {
            break;
        }
    }
    Ok(Ok(found))
}

/// The View's core for `input` (R17, C7): its catalog, its settings' defaults, the caller's
/// permissions from the catalog, never from the input.
fn core_of(permissions: &Value, input: &Input, slug: &str) -> UiCore {
    let maps = permissions
        .pointer("/data/attributes")
        .unwrap_or(permissions);
    let map = |name: &str| maps.get(name).cloned().unwrap_or_else(|| json!({}));
    let manifest = json!({
        "routes": input.routes,
        "menus": [],
        "slotAssignments": [],
        "adapters": {},
        "settings": CORE.get("settings").cloned().unwrap_or_else(|| json!({})),
        "principal": {"permissions": {
            "systemPermissions": map("systemPermissions"),
            "objectPermissions": map("objectPermissions"),
            "fieldPermissions": map("fieldPermissions"),
        }},
    });
    let value = |name: &str| input.context.get(name).cloned().unwrap_or(Value::Null);
    let context = json!({
        "now": value("now"),
        "timeZone": value("timeZone"),
        "locale": value("locale"),
        "weekStart": value("weekStart"),
        "renderer": "web",
        "capabilities": [],
        "slug": slug,
        "appearance": {"mode": "light", "prefersDark": false},
    });
    UiCore::new(
        CORE.get("catalog").unwrap_or(&Value::Null),
        manifest,
        context,
    )
}

/// The View's first `open` input: a read-only session (p8/10 R14).
fn first_input(input: &Input) -> Value {
    json!({
        "kind": "open",
        "target": {
            "definition": input.definition,
            "name": "mcp-view",
            "area": "app",
            "params": input.params,
        },
        "area": "app",
        "preview": false,
        "readOnly": true,
        "sizeClass": input.context.get("sizeClass"),
    })
}

/// `view_open`: `catalog` is its narrow read, `held` whether it rests on a kept part.
///
/// # Errors
/// The platform's [`ApiError`] of a definitions read.
pub async fn open(
    catalog: &Catalog,
    definitions: &dyn Definitions,
    api: &dyn Api,
    arguments: &Value,
    opening: &Opening<'_>,
    held: &(dyn Fn() -> bool + Send + Sync),
    metrics: &Metrics,
) -> Result<ToolResult, ApiError> {
    let input = match input_of(arguments, opening.settings.max_view_bytes) {
        Ok(input) => input,
        Err(refused) => {
            metrics.view_open(ViewOpenOutcome::Refused);
            return Ok(refused);
        }
    };
    let until = opening.until();
    let checked = problem_of(catalog, definitions, &input, opening.cores, until).await;
    match checked.inspect_err(|_| metrics.view_open(ViewOpenOutcome::Failed))? {
        Ok(None) => {}
        Ok(Some(problem)) => {
            metrics.view_open(ViewOpenOutcome::Refused);
            let pointer = format!("/definition{}", problem.pointer);
            return Ok(invalid(&pointer, problem.message));
        }
        Err(halt) => return Ok(halted(halt, metrics)),
    }
    let permissions = catalog.permissions().clone();
    let slug = opening.settings.workspace.slug.clone();
    let start = move || {
        let core = core_of(&permissions, &input, &slug);
        (core, first_input(&input))
    };
    let reads = Reads {
        catalog,
        operations: Operations::of(catalog, &opening.settings.operations),
        api,
        opening,
        until,
        held,
        metrics,
    };
    Ok(reads.run(start).await)
}

/// The answer of a call whose definition's check or first step did not end.
fn halted(halt: Halt, metrics: &Metrics) -> ToolResult {
    match halt {
        Halt::Late => Answers::new(0).result(false, metrics),
        Halt::Failed => {
            metrics.view_open(ViewOpenOutcome::Failed);
            ToolResult::local(
                StatusCode::INTERNAL_SERVER_ERROR,
                VIEW_OPEN_FAILED,
                "The view did not open here; the view app reads it itself.".to_owned(),
                Map::new(),
            )
        }
    }
}

/// One read the core asked for.
#[derive(Clone, Debug)]
struct Read {
    id: Value,
    path: String,
    query: Vec<(String, String)>,
}

/// The `GET`s of `effects`, in order; every other effect is ignored (R17).
fn reads_of(effects: &[Value]) -> impl Iterator<Item = Read> + '_ {
    effects
        .iter()
        .filter(|effect| effect["kind"] == "http" && effect["method"] == "GET")
        .filter_map(|effect| {
            Some(Read {
                id: effect.get("id")?.clone(),
                path: effect.get("path")?.as_str()?.to_owned(),
                query: effect
                    .get("query")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                    .filter_map(|pair| {
                        Some((
                            pair.get(0)?.as_str()?.to_owned(),
                            pair.get(1)?.as_str()?.to_owned(),
                        ))
                    })
                    .collect(),
            })
        })
}

/// The answers so far and what they take of `max-result-bytes`.
struct Answers {
    answers: Vec<Value>,
    left: usize,
}

impl Answers {
    fn new(max_bytes: usize) -> Self {
        let empty = Self::document(Vec::new(), false).to_string().len();
        Self {
            answers: Vec::new(),
            left: max_bytes.saturating_sub(empty),
        }
    }

    fn document(answers: Vec<Value>, complete: bool) -> Value {
        json!({"contractVersion": CONTRACT_VERSION, "answers": answers, "complete": complete})
    }

    /// Keeps `answer` (a `relayResult`) of `read`, unless it does not fit.
    fn keep(&mut self, read: &Read, answer: &Value) -> bool {
        let kept = json!({
            "path": read.path,
            "query": read.query,
            "status": answer["status"],
            "headers": answer["headers"],
            "body": answer["body"],
        });
        let Some(left) = self
            .left
            .checked_sub(size_of(Some(&kept)).saturating_add(1))
        else {
            return false;
        };
        self.left = left;
        self.answers.push(kept);
        true
    }

    fn result(self, complete: bool, metrics: &Metrics) -> ToolResult {
        metrics.view_open(if complete {
            ViewOpenOutcome::Complete
        } else {
            ViewOpenOutcome::Partial
        });
        let mut result = ToolResult::ok(Self::document(self.answers, complete));
        result.text = Some(TEXT.to_owned());
        result
    }
}

/// The reads of one call.
struct Reads<'a> {
    catalog: &'a Catalog,
    operations: Operations,
    api: &'a dyn Api,
    opening: &'a Opening<'a>,
    until: Instant,
    held: &'a (dyn Fn() -> bool + Send + Sync),
    metrics: &'a Metrics,
}

/// What the call made of one read of its queue.
enum Begun<T> {
    /// It is not admitted: the relay's `403`, as the View would hand it to its core.
    Refused(Value),
    /// It is left to the View's own relay.
    Left,
    Sent(T),
}

impl Reads<'_> {
    /// R19: sends what the core `start` makes asks for, until it asks for nothing more or a bound
    /// is met.
    async fn run<C: Core>(
        &self,
        start: impl FnOnce() -> (C, Value) + Send + 'static,
    ) -> ToolResult {
        let settings = self.opening.settings;
        let cores = self.opening.cores;
        let first = cores.run(self.until, move || {
            let (mut core, input) = start();
            let effects = core.step(&input);
            (core, effects)
        });
        let (mut core, effects) = match first.await {
            Ok(stepped) => stepped,
            Err(halt) => return halted(halt, self.metrics),
        };
        let mut answers = Answers::new(settings.max_result_bytes);
        let mut waiting: VecDeque<Read> = reads_of(&effects).collect();
        let mut running = FuturesUnordered::new();
        // The call's own slot runs one read at a time; each other read has one of its own (R19d).
        let mut own_slot_busy = false;
        let mut begun = 0;
        let mut complete = true;
        // `max-result-bytes` or `max-view-open-reads` is met: what runs ends, nothing starts.
        let mut full = false;
        loop {
            let mut answered = None;
            while !full && running.len() < settings.view_relays_in_flight() {
                if waiting.is_empty() {
                    break;
                }
                if begun >= settings.max_view_open_reads {
                    full = true;
                    break;
                }
                let slot = if own_slot_busy {
                    match self.opening.slot() {
                        Some(slot) => Some(slot),
                        None => break,
                    }
                } else {
                    None
                };
                let Some(read) = waiting.pop_front() else {
                    break;
                };
                begun += 1;
                match self.begin(&read, answers.left) {
                    Begun::Refused(answer) => {
                        answered = Some((read, answer));
                        break;
                    }
                    Begun::Left => complete = false,
                    Begun::Sent(sent) => {
                        own_slot_busy |= slot.is_none();
                        running.push(async move { (read, sent.await, slot) });
                    }
                }
            }
            let (read, answer) = if let Some(refused) = answered {
                refused
            } else {
                let ended = tokio::select! {
                    ended = running.next() => ended,
                    () = tokio::time::sleep_until(self.until) => {
                        // R19: what still runs is cancelled as `running` is dropped.
                        complete = false;
                        break;
                    }
                };
                let Some((read, answer, slot)) = ended else {
                    break;
                };
                if slot.is_none() {
                    own_slot_busy = false;
                }
                drop(slot);
                match answer {
                    Ok(answer) if !left_to_the_view(&answer) => (read, answer),
                    answer => {
                        full |= matches!(answer, Err(ApiError::TooLarge));
                        complete = false;
                        continue;
                    }
                }
            };
            if !answers.keep(&read, &answer) {
                (full, complete) = (true, false);
                continue;
            }
            if full {
                continue;
            }
            let input = answer_input(&read, &answer);
            let step = cores.run(self.until, move || {
                let effects = core.step(&input);
                (core, effects)
            });
            match step.await {
                Ok((stepped, effects)) => {
                    core = stepped;
                    waiting.extend(reads_of(&effects));
                }
                Err(Halt::Late) => {
                    complete = false;
                    break;
                }
                Err(Halt::Failed) => return halted(Halt::Failed, self.metrics),
            }
        }
        answers.result(complete && waiting.is_empty(), self.metrics)
    }

    /// R18: `read` admitted as the relay admits it, and sent with at most `max_bytes` to answer.
    fn begin(
        &self,
        read: &Read,
        max_bytes: usize,
    ) -> Begun<impl Future<Output = Result<Value, ApiError>> + Send + use<'_>> {
        let admitted = view::admit(self.catalog, &self.operations, &read.path, &read.query);
        match admitted {
            Ok(admitted) => {
                self.metrics.view_request(ViewRequestOutcome::Sent);
                Begun::Sent(view::sent(
                    self.api,
                    admitted,
                    read.query.clone(),
                    max_bytes,
                    None,
                ))
            }
            // R10: a fresh part may admit it, so the relay decides it on one.
            Err(refusal) if refusal.rests_on_catalog && (self.held)() => Begun::Left,
            Err(refusal) => {
                self.metrics.view_request(refusal.reason);
                let errors = view::refused(&refusal).structured["errors"].take();
                Begun::Refused(json!({
                    "status": StatusCode::FORBIDDEN.as_u16(),
                    "headers": {},
                    "body": {"errors": errors},
                }))
            }
        }
    }
}

/// R19: a `401`, `429` or `503` is for the View's own relay to meet.
fn left_to_the_view(answer: &Value) -> bool {
    [401, 429, 503]
        .iter()
        .any(|status| answer["status"] == *status)
}

/// `answer` as the View hands it to its core (`host.ts` `relayAnswer`): no `body` for none.
fn answer_input(read: &Read, answer: &Value) -> Value {
    let mut result = answer.clone();
    if answer["body"].is_null()
        && let Some(members) = result.as_object_mut()
    {
        members.remove("body");
    }
    json!({"kind": "answer", "id": read.id, "result": result})
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use kn_module::{Answer, InFlight, InFlightLimits};

    use super::*;
    use crate::fixture::{self, Rows, Tenant, arguments, permissions, table_view};
    use crate::metrics::ToolOutcome;
    use crate::parts::{Needs, Source};
    use crate::platform::ApiCall;

    fn view(sources: Value, nodes: Value, actions: Value) -> Value {
        json!({"schemaVersion": 1, "state": {}, "actions": actions, "sources": sources, "nodes": nodes})
    }

    fn query(collection: &str, filter: Value) -> Value {
        json!({"kind": "query", "collection": collection, "select": ["name"], "pageSize": 20, "filter": filter})
    }

    fn text(id: &str, source: &str) -> Value {
        json!({"kind": "text", "id": id,
            "value": {"$source": source, "path": ["data", 0, "attributes", "name"]}})
    }

    fn opening_of(origin: &str, definition: Value) -> Value {
        let mut input = arguments(VIEW_OPEN);
        input["origin"] = json!(origin);
        input["definition"] = definition;
        input
    }

    /// `customers` and `orders`, one row each.
    fn rows() -> Rows {
        let mut rows = fixture::rows();
        let row = |kind: &str, id: &str| {
            Ok(
                json!({"data": [{"type": kind, "id": id, "attributes": {"name": "A", "title": "T"}}], "links": {}}),
            )
        };
        rows.answers.insert(
            "customers".to_owned(),
            row("customers", "cus_0000000000000000000001"),
        );
        rows.answers.insert(
            "orders".to_owned(),
            row("orders", "ord_0000000000000000000001"),
        );
        rows
    }

    #[derive(Default)]
    struct Setup {
        settings: Settings,
        cores: ViewCores,
        deadline: Option<Instant>,
        /// Whether the catalog rests on a kept part.
        held: bool,
    }

    impl Setup {
        fn cores(count: usize) -> ViewCores {
            ViewCores::new(tokio::sync::watch::channel(count).1)
        }

        /// `view_open` of `input`, and what it sent beside the catalog's reads.
        async fn open(&self, tenant: &Tenant, input: &Value) -> (ToolResult, Vec<String>) {
            let metrics = Metrics::global();
            let source = Source::new(
                tenant,
                self.settings.bounds(),
                self.settings.reach,
                &metrics,
            );
            let needs = crate::parts::needs(VIEW_OPEN).unwrap();
            let catalog = source.read(needs, None).await.unwrap().catalog;
            let result = open(
                &catalog,
                &source,
                tenant,
                input,
                &self.opening(None),
                &|| false,
                &metrics,
            )
            .await
            .unwrap();
            (result, tenant.take_parts().1)
        }

        fn opening<'a>(&'a self, slots: Option<&'a Slots<'a>>) -> Opening<'a> {
            Opening {
                settings: &self.settings,
                began: Instant::now(),
                deadline: self.deadline,
                cores: &self.cores,
                slots,
            }
        }

        /// The reads of `core`, sent to `api` as the caller of [`rows`].
        async fn drive(
            &self,
            api: &dyn Api,
            slots: Option<&Slots<'_>>,
            core: impl Core,
        ) -> ToolResult {
            let (metrics, tenant) = (Metrics::global(), Tenant::new(rows()));
            let source = Source::new(
                &tenant,
                self.settings.bounds(),
                self.settings.reach,
                &metrics,
            );
            let catalog = source.read(Needs::WHOLE, None).await.unwrap().catalog;
            // Before the clock starts: a slow machine's setup is not the call's time.
            let operations = Operations::of(&catalog, &self.settings.operations);
            let opening = Opening {
                settings: &self.settings,
                began: Instant::now(),
                deadline: self.deadline,
                cores: &self.cores,
                slots,
            };
            let reads = Reads {
                catalog: &catalog,
                operations,
                api,
                until: opening.until(),
                opening: &opening,
                held: &|| self.held,
                metrics: &metrics,
            };
            reads.run(move || (core, Value::Null)).await
        }
    }

    /// A core that asks for the next list of paths at each step.
    struct Script<F: FnMut() + Send + 'static> {
        steps: VecDeque<Vec<Value>>,
        on_step: F,
    }

    impl<F: FnMut() + Send + 'static> Core for Script<F> {
        fn step(&mut self, _input: &Value) -> Vec<Value> {
            (self.on_step)();
            self.steps.pop_front().unwrap_or_default()
        }
    }

    fn get(path: &str, n: usize) -> Value {
        json!({"kind": "http", "id": format!("e{n}"), "method": "GET", "path": path,
            "query": [["page[number]", (n + 1).to_string()]], "headers": {}, "timeoutMs": 30000})
    }

    fn orders(count: usize) -> Vec<Value> {
        (0..count).map(|n| get("/api/orders", n)).collect()
    }

    fn script(steps: Vec<Vec<Value>>) -> Script<impl FnMut() + Send + 'static> {
        Script {
            steps: steps.into(),
            on_step: || {},
        }
    }

    /// An [`Api`] that takes `delay` for each read and tracks how many run.
    struct Slow {
        delay: Duration,
        answer: Result<Value, ApiError>,
        running: AtomicUsize,
        most: AtomicUsize,
        sent: AtomicUsize,
        done: AtomicUsize,
        allowed: Mutex<Vec<usize>>,
    }

    impl Slow {
        fn new(delay: u64, answer: Result<Value, ApiError>) -> Self {
            Self {
                delay: Duration::from_millis(delay),
                answer,
                running: AtomicUsize::new(0),
                most: AtomicUsize::new(0),
                sent: AtomicUsize::new(0),
                done: AtomicUsize::new(0),
                allowed: Mutex::default(),
            }
        }

        fn counts(&self) -> (usize, usize, usize) {
            let count = |n: &AtomicUsize| n.load(Ordering::SeqCst);
            (count(&self.sent), count(&self.done), count(&self.most))
        }
    }

    struct Running<'a>(&'a AtomicUsize);
    impl Drop for Running<'_> {
        fn drop(&mut self) {
            self.0.fetch_sub(1, Ordering::SeqCst);
        }
    }

    impl Api for Slow {
        fn send<'a>(
            &'a self,
            _call: ApiCall,
        ) -> futures::future::BoxFuture<'a, Result<Value, ApiError>> {
            Box::pin(async move {
                self.sent.fetch_add(1, Ordering::SeqCst);
                let now = self.running.fetch_add(1, Ordering::SeqCst) + 1;
                let _running = Running(&self.running);
                self.most.fetch_max(now, Ordering::SeqCst);
                tokio::time::sleep(self.delay).await;
                self.done.fetch_add(1, Ordering::SeqCst);
                self.answer.clone()
            })
        }

        fn answer<'a>(
            &'a self,
            call: ApiCall,
            max_bytes: usize,
        ) -> futures::future::BoxFuture<'a, Result<Answer, ApiError>> {
            self.allowed.lock().unwrap().push(max_bytes);
            Box::pin(async move {
                let (status, body) = match self.send(call).await {
                    Ok(body) => (StatusCode::OK, body),
                    Err(ApiError::Api { status, .. }) => (status, Value::Null),
                    Err(other) => return Err(other),
                };
                if body.to_string().len() > max_bytes {
                    return Err(ApiError::TooLarge);
                }
                Ok(Answer {
                    status,
                    etag: None,
                    location: None,
                    content_type: None,
                    body: (!body.is_null()).then_some(body),
                })
            })
        }
    }

    fn paths(result: &ToolResult) -> Vec<String> {
        result.structured["answers"]
            .as_array()
            .unwrap()
            .iter()
            .map(|answer| format!("{} {}", answer["status"], answer["path"].as_str().unwrap()))
            .collect()
    }

    fn assert_invalid(result: &ToolResult, pointer: &str) {
        let error = &result.structured["errors"][0];
        assert!(result.is_error, "{:?}", result.structured);
        assert_eq!(error["code"], "INVALID_ARGUMENT", "{error}");
        assert_eq!(error["source"]["pointer"], pointer, "{error}");
    }

    // -- R16, R16a ----------------------------------------------------------------------------

    /// R16: the input's shape is the contract's; the permissions are never in it.
    #[tokio::test]
    async fn permissions_in_the_input_are_refused() {
        let tenant = Tenant::new(rows());
        let setup = Setup::default();
        let mut input = arguments(VIEW_OPEN);
        let (result, sent) = setup.open(&tenant, &input).await;
        assert_eq!(result.outcome, ToolOutcome::Ok, "{:?}", result.structured);
        assert_eq!(result.text.as_deref(), Some(TEXT));
        assert_eq!(result.structured["contractVersion"], 1);
        assert_eq!(result.structured["complete"], true);
        assert_eq!(sent, ["GET orders"]);
        input["permissions"] = permissions(&["VIEW_SETUP"], &[("salaries", [true; 4])]);
        let (result, sent) = setup.open(&tenant, &input).await;
        assert!(result.is_error);
        assert_eq!(result.structured["errors"][0]["code"], "INVALID_ARGUMENT");
        assert_eq!(sent, Vec::<String>::new());
    }

    /// R16: the checks of the origin, which grants nothing: a collection the caller cannot read is
    /// refused for each.
    #[tokio::test]
    async fn the_check_follows_the_origin() {
        let tenant = Tenant::new(rows());
        let setup = Setup::default();
        let mut linked = table_view("orders", &["title"]);
        linked["actions"] = json!({"open": {"kind": "navigate", "routeId": "core.app.record",
            "params": {"collection": "orders", "id": {"$route": "id"}}}});
        let routes = json!([{"name": "core.app.record", "path": "/app/o/:collection/:id"}]);
        let mut input = opening_of("saved", linked);
        input["params"] = json!({"id": "ord_0000000000000000000001"});
        for (origin, routes, pointer) in [
            ("saved", &routes, None),
            ("record", &routes, None),
            (
                "saved",
                &json!([]),
                Some("/definition/actions/open/routeId"),
            ),
            ("draft", &json!([]), None),
            // A model's view links nowhere, whatever routes the caller names.
            ("agent", &routes, Some("/definition/actions/open/routeId")),
        ] {
            input["origin"] = json!(origin);
            input["routes"] = routes.clone();
            let (result, sent) = setup.open(&tenant, &input).await;
            match pointer {
                None => {
                    assert!(!result.is_error, "{origin}: {:?}", result.structured);
                    assert_eq!(sent, ["GET orders"], "{origin}");
                }
                Some(pointer) => {
                    assert_invalid(&result, pointer);
                    assert_eq!(sent, Vec::<String>::new(), "{origin}");
                }
            }
        }
        // A draft page binds its record.
        let unbound = opening_of("draft", table_view("orders", &["title"]));
        assert!(setup.open(&tenant, &unbound).await.0.is_error);
        for origin in ["agent", "saved", "record"] {
            let hidden = opening_of(origin, table_view(fixture::HIDDEN, &["amount"]));
            let (result, sent) = setup.open(&tenant, &hidden).await;
            assert!(result.is_error, "{origin}");
            assert_eq!(sent, Vec::<String>::new(), "{origin}");
        }
    }

    /// A definition of about `bytes`.
    fn sized_view(bytes: usize) -> Value {
        let mut definition = table_view("orders", &["title"]);
        definition["nodes"][0]["props"]["label"] = json!("x".repeat(bytes));
        definition
    }

    /// R16a: `origin` is the caller's word, so an admin-written view has a bound too.
    #[tokio::test]
    async fn a_saved_origin_does_not_lift_the_size_bound() {
        let tenant = Tenant::new(rows());
        let setup = Setup::default();
        for origin in ["saved", "record", "agent", "draft"] {
            let (result, sent) = setup
                .open(&tenant, &opening_of(origin, sized_view(MAX_INPUT_BYTES)))
                .await;
            assert_invalid(&result, "/definition");
            assert_eq!(sent, Vec::<String>::new());
        }
        let over = setup.settings.max_view_bytes;
        for origin in ["agent", "draft"] {
            assert!(input_of(&opening_of(origin, sized_view(over)), over).is_err());
        }
        assert!(input_of(&opening_of("saved", sized_view(over)), over).is_ok());
    }

    /// R16a: each member of the input is bounded and well formed before a check or the core.
    #[test]
    fn every_input_member_is_bounded() {
        let large = "x".repeat(MAX_INPUT_BYTES);
        let half = "x".repeat(MAX_INPUT_BYTES / 2);
        let at = |pointer: &str, value: Value| {
            let mut input = arguments(VIEW_OPEN);
            *input.pointer_mut(pointer).unwrap() = value;
            input
        };
        assert!(input_of(&arguments(VIEW_OPEN), 65_536).is_ok());
        let mut together = at("/params", json!({"a": half}));
        together["routes"] = json!([{"name": half, "path": "/a"}]);
        for (input, pointer) in [
            (at("/params", json!({"a": large})), ""),
            (at("/routes", json!([{"name": large, "path": "/a"}])), ""),
            (at("/context/locale", json!(large)), ""),
            (together, ""),
            (
                at("/context/timeZone", json!("Mars/Olympus")),
                "/context/timeZone",
            ),
            (at("/context/now", json!("yesterday")), "/context/now"),
            (at("/context/locale", json!("en_US;x")), "/context/locale"),
            (at("/context/weekStart", json!(9)), "/context/weekStart"),
            (
                at("/context/sizeClass", json!("huge")),
                "/context/sizeClass",
            ),
            (at("/params", json!({"a": 1})), "/params/a"),
            (at("/origin", json!("admin")), "/origin"),
        ] {
            assert_invalid(&input_of(&input, 65_536).unwrap_err(), pointer);
        }
    }

    // -- R17 ----------------------------------------------------------------------------------

    /// R17: the real core: a source that binds another's answer is read after it.
    #[tokio::test]
    async fn reads_that_follow_an_answer_are_sent() {
        let tenant = Tenant::new(rows());
        let owner = json!({"id": {"eq": {"$source": "owner", "path": ["data", 0, "id"]}}});
        let mut second = query("orders", owner);
        second["select"] = json!(["title"]);
        let definition = view(
            json!({"owner": query("customers", json!({})), "items": second}),
            json!([text("a", "owner"), {"kind": "text", "id": "b",
                "value": {"$source": "items", "path": ["data", 0, "attributes", "title"]}}]),
            json!({}),
        );
        let (result, sent) = Setup::default()
            .open(&tenant, &opening_of("agent", definition))
            .await;
        assert_eq!(
            sent,
            ["GET customers", "GET orders"],
            "{:?}",
            result.structured
        );
        assert_eq!(paths(&result), ["200 /api/customers", "200 /api/orders"]);
        let query = result.structured["answers"][1]["query"].to_string();
        assert!(query.contains("cus_0000000000000000000001"), "{query}");
        assert_eq!(result.structured["complete"], true);
        let contract = schema_deref::inline(
            DOCUMENTS[0].1.pointer("/$defs/result").unwrap(),
            OPEN_FILE,
            &schema_deref::Files(&*DOCUMENTS),
            schema_deref::Options {
                open_cycles: true,
                drop_identifiers: true,
            },
        )
        .unwrap();
        let validator = jsonschema::validator_for(&contract).unwrap();
        assert!(
            validator.is_valid(&result.structured),
            "{:?}",
            result.structured
        );
    }

    /// R17: whatever the core asks for, only a `GET` leaves.
    #[tokio::test]
    async fn no_write_leaves_the_session() {
        let effects = ["POST", "PATCH", "DELETE", "PUT", "get"]
            .iter()
            .map(|method| {
                let mut effect = get("/api/orders", 1);
                effect["method"] = json!(method);
                effect
            })
            .chain([
                json!({"kind": "upload", "id": "e7", "path": "/api/orders", "method": "GET"}),
                json!({"kind": "navigate", "route": "x", "params": {}}),
                json!({"kind": "realtime.send", "frame": {}}),
                json!({"kind": "timer", "id": "e8", "afterMs": 1}),
            ])
            .collect();
        let api = Slow::new(0, Ok(json!({"data": []})));
        let result = Setup::default()
            .drive(&api, None, script(vec![effects]))
            .await;
        assert_eq!(api.counts().0, 0);
        assert_eq!(result.structured["complete"], true);
        assert_eq!(paths(&result), Vec::<String>::new());
    }

    /// R17: the native core asks for the reads the View's WASM asks for, in order, over the render
    /// corpus (`core-requests.json`, written by the `@kn/mcp-view` build).
    #[test]
    fn native_and_wasm_cores_ask_for_the_same_reads() {
        let protocol =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../kn-protocol");
        let read = |path: std::path::PathBuf| parsed(&std::fs::read_to_string(path).unwrap());
        let written = read(protocol.join("ui/mcp-view/core-requests.json"));
        let mut reads = 0;
        for (name, expected) in written.as_object().unwrap() {
            let fixture = read(protocol.join("ui/conformance/render").join(name));
            let mut core = UiCore::new(
                &fixture["catalog"],
                fixture["manifest"].clone(),
                fixture["context"].clone(),
            );
            let asked: Vec<Value> = fixture["steps"]
                .as_array()
                .unwrap()
                .iter()
                .map(|step| {
                    let effects = core.handle(&step["input"], step["now"].as_str()).effects;
                    reads_of(&effects)
                        .map(|read| json!([read.path, read.query]))
                        .collect()
                })
                .collect();
            reads += asked
                .iter()
                .filter_map(Value::as_array)
                .map(Vec::len)
                .sum::<usize>();
            assert_eq!(&Value::Array(asked), expected, "{name}");
        }
        assert!(reads > 100, "{reads}");
        assert!(!CORE["catalog"].as_array().unwrap().is_empty());
    }

    // -- R17a ---------------------------------------------------------------------------------

    /// R17a: the check and every step run off the async workers.
    #[tokio::test]
    async fn no_step_runs_on_an_async_worker() {
        let worker = std::thread::current().id();
        let steps = Arc::new(AtomicUsize::new(0));
        let counted = steps.clone();
        let core = Script {
            steps: vec![orders(2)].into(),
            on_step: move || {
                assert_ne!(std::thread::current().id(), worker);
                counted.fetch_add(1, Ordering::SeqCst);
            },
        };
        let api = Slow::new(0, Ok(json!({"data": []})));
        let result = Setup::default().drive(&api, None, core).await;
        assert!(!result.is_error);
        assert_eq!(steps.load(Ordering::SeqCst), 3);
        // The definition's check waits for a place like a step.
        let setup = Setup {
            cores: Setup::cores(1),
            settings: Settings {
                view_open_wait_ms: 100,
                ..Settings::default()
            },
            ..Setup::default()
        };
        let _held = setup.cores.try_place().unwrap();
        let tenant = Tenant::new(rows());
        let (result, sent) = setup.open(&tenant, &arguments(VIEW_OPEN)).await;
        assert_eq!(
            result.structured,
            json!({"contractVersion": 1, "answers": [], "complete": false})
        );
        assert_eq!(sent, Vec::<String>::new());
    }

    /// R17a: a step that outlives the call's bound is the session's last.
    #[tokio::test]
    async fn a_session_past_its_bound_is_not_stepped() {
        let steps = Arc::new(AtomicUsize::new(0));
        let counted = steps.clone();
        // The second step ends only when the test says so.
        let (release, released) = std::sync::mpsc::channel::<()>();
        let core = Script {
            steps: vec![orders(1), orders(1)].into(),
            on_step: move || {
                if counted.fetch_add(1, Ordering::SeqCst) == 1 {
                    let _ = released.recv();
                }
            },
        };
        let setup = Setup {
            settings: Settings {
                view_open_wait_ms: 1_000,
                ..Settings::default()
            },
            ..Setup::default()
        };
        let api = Slow::new(0, Ok(json!({"data": []})));
        // It answers while the step still runs.
        let result = setup.drive(&api, None, core).await;
        assert_eq!(result.structured["complete"], false);
        assert_eq!(paths(&result), ["200 /api/orders"]);
        assert_eq!(
            *setup.cores.running(),
            1,
            "the step holds its place until it ends"
        );
        release.send(()).unwrap();
        tokio::time::timeout(Duration::from_secs(10), async {
            while *setup.cores.running() != 0 {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("the place is freed");
        assert_eq!(steps.load(Ordering::SeqCst), 2);
        assert_eq!(api.counts().0, 1);
    }

    /// R17a: the process's places bound the steps of every call together.
    #[tokio::test]
    async fn no_more_steps_at_once_than_places() {
        let (limit, watched) = tokio::sync::watch::channel(2);
        let setup = Setup {
            cores: ViewCores::new(watched),
            settings: Settings {
                view_open_wait_ms: 5_000,
                ..Settings::default()
            },
            ..Setup::default()
        };
        let (running, most) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)));
        let core = || {
            let (running, most) = (running.clone(), most.clone());
            Script {
                steps: vec![orders(2)].into(),
                on_step: move || {
                    most.fetch_max(running.fetch_add(1, Ordering::SeqCst) + 1, Ordering::SeqCst);
                    std::thread::sleep(Duration::from_millis(10));
                    running.fetch_sub(1, Ordering::SeqCst);
                },
            }
        };
        let api = Slow::new(0, Ok(json!({"data": []})));
        for places in [2, 1] {
            limit.send_replace(places);
            most.store(0, Ordering::SeqCst);
            let calls = (0..6).map(|_| setup.drive(&api, None, core()));
            for result in futures::future::join_all(calls).await {
                assert_eq!(result.structured["complete"], true);
            }
            assert_eq!(most.load(Ordering::SeqCst), places);
        }
    }

    /// R17a: a panic ends its call as failed, frees its place and nothing else.
    #[tokio::test]
    async fn a_panicking_step_fails_one_call() {
        let setup = Setup {
            cores: Setup::cores(1),
            ..Setup::default()
        };
        let api = Slow::new(0, Ok(json!({"data": []})));
        for bad in [0, 1] {
            let mut step = 0;
            let core = Script {
                steps: vec![orders(1)].into(),
                on_step: move || {
                    step += 1;
                    assert!(step - 1 != bad, "a broken step");
                },
            };
            let result = setup.drive(&api, None, core).await;
            assert!(result.is_error);
            assert_eq!(result.structured["errors"][0]["code"], VIEW_OPEN_FAILED);
            assert_eq!(*setup.cores.running(), 0);
        }
        let result = setup.drive(&api, None, script(vec![orders(1)])).await;
        assert_eq!(result.structured["complete"], true);
    }

    /// The hostile view the check refuses.
    const OVER: &str = "patterns over the bound";

    /// Views written to cost the most within the size bounds: many blocks, many formulas, deep
    /// nesting, large patterns' subjects, and every source feeding every other.
    fn hostile_views() -> Vec<(&'static str, Value)> {
        let repeat = |bytes: usize, node: &dyn Fn(usize) -> Value| {
            let (mut nodes, mut size) = (Vec::new(), 0);
            // `core_views`' limits: 500 nodes in all.
            while size < bytes && nodes.len() < 500 {
                let next = node(nodes.len());
                size += next.to_string().len() + 1;
                nodes.push(next);
            }
            Value::Array(nodes)
        };
        let bytes = MAX_INPUT_BYTES - 8_192;
        let source = || json!({"rows": query("customers", json!({}))});
        let formula = |n: usize| {
            let inner = "UPPER(".repeat(30) + "name" + &" + 'x')".repeat(30);
            json!({"kind": "text", "id": format!("n{n}"), "value": {"$formula": inner,
                "inputs": {"name": {"$source": "rows", "path": ["data", 0, "attributes", "name"]}}}})
        };
        let mut nested = json!([text("leaf", "rows")]);
        for n in 0..24 {
            nested = json!([{"kind": "component", "id": format!("s{n}"), "type": "kn.stack",
                "componentVersion": "1.0.0", "props": {}, "slots": {"children": nested}, "events": {}}]);
        }
        let mut chain = Map::new();
        chain.insert("s0".to_owned(), query("customers", json!({})));
        for n in 1..12 {
            let previous = json!({"id": {"eq": {"$source": format!("s{}", n - 1), "path": ["data", 0, "id"]}}});
            chain.insert(format!("s{n}"), query("customers", previous));
        }
        // State entries that each have their own pattern: as many as the total takes, and as many as
        // the size takes, which the check refuses (R17b).
        let patterns = |most: usize, pattern: fn(usize) -> String| {
            let mut definition = view(source(), json!([text("a", "rows")]), json!({}));
            let mut size = 0;
            for n in 0..most {
                let entry = json!({"schema": {"type": "string", "maxLength": 40, "pattern": pattern(n)}, "default": ""});
                size += entry.to_string().len() + 10;
                if size > bytes {
                    break;
                }
                definition["state"][format!("s{n}")] = entry;
            }
            definition
        };
        vec![
            (
                "texts",
                view(
                    source(),
                    repeat(bytes, &|n| text(&format!("n{n}"), "rows")),
                    json!({}),
                ),
            ),
            (
                "formulas",
                view(source(), repeat(bytes, &formula), json!({})),
            ),
            ("nested", view(source(), nested, json!({}))),
            (
                "chain",
                view(Value::Object(chain), json!([text("a", "s11")]), json!({})),
            ),
            ("patterns", patterns(7, |n| format!(r"^(\w{{20}}|{n})?$"))),
            (
                OVER,
                patterns(usize::MAX, |n| format!(r"^(\w{{{}}})?$", 1_000 + n)),
            ),
        ]
    }

    /// R17a: while hostile views open, a request that shares the workers is answered at once. The
    /// worst step's time is printed for the spec's §9.
    #[tokio::test]
    async fn other_requests_answer_while_hostile_views_run() {
        let tenant = Tenant::new(rows());
        let setup = Setup {
            settings: Settings {
                view_open_wait_ms: 10_000,
                ..Settings::default()
            },
            ..Setup::default()
        };
        let views: Vec<(&str, Value)> = hostile_views()
            .into_iter()
            .map(|(name, definition)| (name, opening_of("saved", definition)))
            .collect();
        for (name, input) in &views {
            let read = std::time::Instant::now();
            let input =
                input_of(input, 65_536).unwrap_or_else(|e| panic!("{name}: {:?}", e.structured));
            let read = read.elapsed();
            let started = std::time::Instant::now();
            let mut core = core_of(&json!({}), &input, "acme");
            let made = started.elapsed();
            let mut waiting: VecDeque<Read> = reads_of(&core.step(&first_input(&input))).collect();
            let mut worst = started.elapsed() - made;
            let mut steps = 1;
            while let Some(read) = waiting.pop_front() {
                let answer = json!({"status": 200, "headers": {}, "body": rows().answers["customers"].clone().unwrap()});
                let step = std::time::Instant::now();
                waiting.extend(reads_of(&core.step(&answer_input(&read, &answer))));
                worst = worst.max(step.elapsed());
                steps += 1;
            }
            eprintln!(
                "{name}: input read in {read:?}, made {made:?}, worst of {steps} steps {worst:?}"
            );
        }
        let running = std::sync::atomic::AtomicBool::new(true);
        let opens = async {
            let calls = views.iter().map(|(_, input)| setup.open(&tenant, input));
            let results = futures::future::join_all(calls).await;
            running.store(false, Ordering::SeqCst);
            results
        };
        let pings = async {
            let mut late = Duration::ZERO;
            let mut turns = 0;
            while running.load(Ordering::SeqCst) {
                let asked = Instant::now();
                tokio::time::sleep(Duration::from_millis(1)).await;
                late = late.max(asked.elapsed());
                turns += 1;
            }
            (late, turns)
        };
        let (results, (late, turns)) = tokio::join!(opens, pings);
        eprintln!("{turns} other turns, the latest after {late:?}");
        assert!(turns > 1);
        for ((name, _), (result, _)) in views.iter().zip(&results) {
            assert_eq!(
                result.is_error,
                *name == OVER,
                "{name}: {:?}",
                result.structured
            );
        }
    }

    // -- R18, R19 -----------------------------------------------------------------------------

    /// R10, R18: on a kept catalog, a read a fresh one may admit is left to the relay; one that no
    /// catalog admits is answered, so the core goes on.
    #[tokio::test]
    async fn only_a_refusal_that_rests_on_a_kept_part_is_left_out() {
        for held in [false, true] {
            let setup = Setup {
                held,
                ..Setup::default()
            };
            for (path, rests) in [
                ("/api/users", false),
                ("/api/collection-definitions/users", false),
                ("/api/module-actions", false),
                ("/api/made_just_now", true),
                ("/api/made_just_now/abc", true),
                ("/api/collection-definitions/made_just_now", true),
            ] {
                let api = Slow::new(0, Ok(json!({"data": []})));
                let mut effect = get(path, 0);
                effect["query"] = json!([]);
                let opened = setup
                    .drive(&api, None, script(vec![vec![effect]]))
                    .await
                    .structured;
                let left = held && rests;
                assert_eq!(opened["complete"], !left, "{path}: {opened}");
                let status = opened["answers"][0]["status"].as_u64();
                assert_eq!(status, (!left).then_some(403), "{path}: {opened}");
            }
        }
    }

    /// R18: `view_open` reads what `view_request` reads, and records its `403` for the rest.
    #[tokio::test]
    async fn each_read_is_admitted_as_the_relay_admits_it() {
        let setup = Setup::default();
        let paths = [
            "/api/orders",
            "/api/orders/ord_0000000000000000000001",
            "/api/salaries",
            "/api/users",
            "/api/nowhere/at/all",
            "/api/orders/../salaries",
            "/api/admin/config/types",
            "/api/collection-definitions/orders",
            "https://elsewhere.example/api/orders",
        ];
        let metrics = Metrics::global();
        let (mut sent, mut refused) = (0, 0);
        for path in paths {
            let mut effect = get(path, 0);
            effect["query"] = json!([]);
            let api = Slow::new(0, Ok(json!({"data": []})));
            let opened = setup.drive(&api, None, script(vec![vec![effect]])).await;
            let tenant = Tenant::new(rows());
            let source = Source::new(
                &tenant,
                setup.settings.bounds(),
                setup.settings.reach,
                &metrics,
            );
            let catalog = source.read(Needs::WHOLE, None).await.unwrap().catalog;
            let operations = Operations::of(&catalog, &setup.settings.operations);
            let relayed = view::relay(
                &catalog,
                &operations,
                &Slow::new(0, Ok(json!({"data": []}))),
                &json!({"method": "GET", "path": path}),
                1_048_576,
                None,
                &metrics,
            )
            .await;
            let answer = &opened.structured["answers"][0];
            assert_eq!(opened.structured["complete"], true, "{path}");
            if relayed.is_error {
                refused += 1;
                assert_eq!(api.counts().0, 0, "{path}");
                assert_eq!(answer["status"], 403, "{path}");
                // The relay's input schema refuses a path of another shape before its checks.
                if relayed.structured["errors"][0]["code"] == view::VIEW_REQUEST_REFUSED {
                    assert_eq!(
                        answer["body"]["errors"], relayed.structured["errors"],
                        "{path}"
                    );
                }
            } else {
                sent += 1;
                assert_eq!(api.counts().0, 1, "{path}");
                assert_eq!(answer["status"], relayed.structured["status"], "{path}");
                assert_eq!(answer["body"], relayed.structured["body"], "{path}");
            }
        }
        assert!(sent >= 2 && refused >= 5, "{sent} sent, {refused} refused");
    }

    /// R19: each bound ends the call with what it has.
    #[tokio::test]
    async fn each_bound_stops_it_and_says_incomplete() {
        let page = json!({"data": ["x".repeat(1_000)]});
        let run = async |settings: Settings, deadline: Option<Instant>, delay: u64| {
            let setup = Setup {
                settings,
                deadline,
                ..Setup::default()
            };
            let api = Slow::new(delay, Ok(page.clone()));
            let result = setup.drive(&api, None, script(vec![orders(8)])).await;
            assert!(!result.is_error);
            (result, api)
        };
        let whole = Settings::default();
        let (all, api) = run(whole.clone(), None, 0).await;
        assert_eq!(
            (paths(&all).len(), all.structured["complete"].clone()),
            (8, json!(true))
        );
        assert_eq!(api.counts().2, 4, "max-view-relays-in-flight");
        // `max-view-open-reads`.
        let (some, api) = run(
            Settings {
                max_view_open_reads: 3,
                ..whole.clone()
            },
            None,
            0,
        )
        .await;
        assert_eq!(
            (paths(&some).len(), some.structured["complete"].clone()),
            (3, json!(false))
        );
        assert_eq!(api.counts().0, 3);
        // `view-open-wait-ms`: the first four arrive.
        let (some, _) = run(
            Settings {
                view_open_wait_ms: 900,
                ..whole.clone()
            },
            None,
            600,
        )
        .await;
        assert_eq!(
            (paths(&some).len(), some.structured["complete"].clone()),
            (4, json!(false))
        );
        // The route's deadline less 2 s.
        let deadline = Instant::now() + view::DEADLINE_MARGIN + Duration::from_millis(900);
        let (some, _) = run(whole.clone(), Some(deadline), 600).await;
        assert_eq!(
            (paths(&some).len(), some.structured["complete"].clone()),
            (4, json!(false))
        );
        // `max-result-bytes`: the document fits, and each read may take what is left of it.
        let bound = 3_500;
        let (some, api) = run(
            Settings {
                max_result_bytes: bound,
                ..whole
            },
            None,
            0,
        )
        .await;
        assert_eq!(
            (paths(&some).len(), some.structured["complete"].clone()),
            (3, json!(false))
        );
        assert!(some.structured.to_string().len() <= bound);
        assert!(api.counts().0 < 8, "no more reads are sent");
        assert!(
            api.allowed
                .lock()
                .unwrap()
                .iter()
                .all(|allowed| *allowed <= bound)
        );
    }

    /// R19: what still runs at the bound is dropped, not awaited.
    #[tokio::test]
    async fn running_reads_are_cancelled_at_the_bound() {
        let setup = Setup {
            settings: Settings {
                view_open_wait_ms: 100,
                ..Settings::default()
            },
            ..Setup::default()
        };
        let api = Slow::new(5_000, Ok(json!({"data": []})));
        let started = Instant::now();
        let result = setup.drive(&api, None, script(vec![orders(2)])).await;
        assert!(started.elapsed() < Duration::from_millis(4_000));
        assert_eq!(paths(&result), Vec::<String>::new());
        assert_eq!(result.structured["complete"], false);
        assert_eq!(api.running.load(Ordering::SeqCst), 0);
        assert_eq!(api.counts().1, 0, "none was finished");
    }

    /// R19: the View's own relay meets a `401`, `429` or `503`; any other status is an answer.
    #[tokio::test]
    async fn busy_and_signed_out_answers_are_left_out() {
        for status in [401_u16, 429, 503, 403, 404, 500] {
            let api = Slow::new(
                0,
                Err(ApiError::Api {
                    status: StatusCode::from_u16(status).unwrap(),
                    errors: Vec::new(),
                }),
            );
            let result = Setup::default()
                .drive(&api, None, script(vec![orders(1)]))
                .await;
            let left = [401, 429, 503].contains(&status);
            assert_eq!(paths(&result).len(), usize::from(!left), "{status}");
            assert_eq!(result.structured["complete"], !left, "{status}");
        }
        let api = Slow::new(0, Err(ApiError::Unavailable));
        let result = Setup::default()
            .drive(&api, None, script(vec![orders(1)]))
            .await;
        assert_eq!(result.structured["complete"], false);
    }

    // -- R19d ---------------------------------------------------------------------------------

    fn limiter(per_process: usize) -> InFlight {
        let limits = InFlightLimits {
            per_process: Some(per_process),
            per_caller: Some(8),
            wait: Duration::ZERO,
        };
        InFlight::new(tokio::sync::watch::channel(limits).1)
    }

    fn caller() -> Option<(uuid::Uuid, String)> {
        Some((uuid::Uuid::from_u128(1), "u-1".to_owned()))
    }

    /// R19d: the first read runs in the call's slot, each other one in its own, given back.
    #[tokio::test]
    async fn further_reads_take_slots_and_give_them_back() {
        let limiter = limiter(16);
        let call = limiter.acquire(caller(), Some(8)).await.unwrap();
        let most = AtomicUsize::new(0);
        let slots: Slots<'_> = Box::new(|| {
            let slot = limiter.try_acquire(caller(), Some(8));
            most.fetch_max(limiter.in_flight(), Ordering::SeqCst);
            slot
        });
        let api = Slow::new(20, Ok(json!({"data": []})));
        let result = Setup::default()
            .drive(&api, Some(&slots), script(vec![orders(8)]))
            .await;
        assert_eq!(paths(&result).len(), 8);
        assert_eq!(api.counts().2, 4);
        assert_eq!(
            most.load(Ordering::SeqCst),
            4,
            "the call's slot and three more"
        );
        assert_eq!(limiter.in_flight(), 1);
        drop(call);
        assert_eq!(limiter.in_flight(), 0);
        // A read cancelled at the bound gives its slot back too.
        let setup = Setup {
            settings: Settings {
                view_open_wait_ms: 50,
                ..Settings::default()
            },
            ..Setup::default()
        };
        let api = Slow::new(500, Ok(json!({"data": []})));
        setup
            .drive(&api, Some(&slots), script(vec![orders(4)]))
            .await;
        assert_eq!(limiter.in_flight(), 0);
    }

    /// R19d: with the process's or the caller's slots taken, the call reads one at a time.
    #[tokio::test]
    async fn with_no_free_slot_reads_run_one_at_a_time() {
        for (process, per_caller) in [(1, 8), (16, 1)] {
            let limiter = limiter(process);
            let _call = limiter.acquire(caller(), Some(per_caller)).await.unwrap();
            let slots: Slots<'_> = Box::new(|| limiter.try_acquire(caller(), Some(per_caller)));
            let api = Slow::new(5, Ok(json!({"data": []})));
            let result = Setup::default()
                .drive(&api, Some(&slots), script(vec![orders(5)]))
                .await;
            assert_eq!(paths(&result).len(), 5);
            assert_eq!(result.structured["complete"], true);
            assert_eq!(api.counts().2, 1);
        }
    }

    /// R19d: relays and the reads of an open of one caller are counted together.
    #[tokio::test]
    async fn opens_and_relays_share_one_caller_bound() {
        let limiter = limiter(16);
        let per_caller = Some(3);
        let _call = limiter.acquire(caller(), per_caller).await.unwrap();
        // One `view_request` of the same caller runs.
        let relay = limiter.acquire(caller(), per_caller).await.unwrap();
        let slots: Slots<'_> = Box::new(|| limiter.try_acquire(caller(), per_caller));
        let api = Slow::new(5, Ok(json!({"data": []})));
        let setup = Setup::default();
        setup
            .drive(&api, Some(&slots), script(vec![orders(6)]))
            .await;
        assert_eq!(api.counts().2, 2, "with the relay, three");
        drop(relay);
        let api = Slow::new(500, Ok(json!({"data": []})));
        let opened = setup.drive(&api, Some(&slots), script(vec![orders(6)]));
        let refused = async {
            tokio::time::sleep(Duration::from_millis(250)).await;
            limiter.acquire(caller(), per_caller).await.is_err()
        };
        let (_, refused) = tokio::join!(opened, refused);
        assert_eq!(api.counts().2, 3);
        assert!(refused, "a relay beside a full open is refused as busy");
        // Another caller has its own.
        let other = Some((uuid::Uuid::from_u128(1), "u-2".to_owned()));
        assert!(limiter.try_acquire(other, per_caller).is_some());
    }
}
