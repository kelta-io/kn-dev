//! `UiCore` (kn-dev spec p2/46 R8–R19, R36–R43): sessions, the watch and admission of each view,
//! the answers to effects, renderer events and realtime frames, and one patch per session per
//! call.

use std::collections::BTreeMap;
use std::sync::Arc;

use serde_json::{Map, Value};

use crate::admission::{ServedCatalog, refusals};
use crate::check::{DEFAULT_LIMITS, Limits, limits_of, source_refs};
use crate::controller::drafts::Drafts;
use crate::controller::{Controller, Env, Held};
use crate::daterange::view_time_zone;
use crate::diff::diff_node;
use crate::egress::Request;
use crate::format::{FixtureLocale, Locale};
use crate::io::{
    ACK_TIMEOUT_MS, Failure, HttpCont, Io, Job, PendingKind, READMIT_BACKOFF_MS, READMIT_BOUND_MS,
    REQUEST_TIMEOUT_MS, Reply, TimerCont,
};
use crate::json::{as_f64, empty_object, members, object, str_of, text_of};
use crate::project::{STATE_INPUTS, project, project_holds};
use crate::theme;

const ROOT: &str = "$root";
/// The one node of a component target (R37).
const PAGE: &str = "page";
/// The size class that narrows a layout (R39).
const COMPACT: &str = "compact";
/// `ui.manifest.recheck-seconds`: its default and the ceiling a view's re-admission keeps
/// (kn-shell `realtime/viewGate.ts`).
const RECHECK_DEFAULT_SECONDS: f64 = 60.0;
const RECHECK_CEILING_SECONDS: f64 = 300.0;

/// What one `handle` call answers: at most one patch per session, then the effects in order.
#[derive(Debug, Clone, PartialEq)]
pub struct Output {
    /// `render-patch.v1` documents.
    pub patches: Vec<Value>,
    /// `core-effect.v1` documents.
    pub effects: Vec<Value>,
}

impl Output {
    /// The output as one JSON document, `{patches, effects}`.
    pub fn to_json(&self) -> Value {
        object([
            ("patches", Value::Array(self.patches.clone())),
            ("effects", Value::Array(self.effects.clone())),
        ])
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Phase {
    Watching,
    Reading,
    Open,
    NotFound,
    Error,
}

struct Admitted {
    name: String,
    content_hash: String,
}

/// A drawn view's re-admission timers, by effect id (R37, R40): at most one of `tick` (safe mode
/// and setup only) and `reread` runs; `bound` runs while the admission is uncertain, and only a
/// `200` clears it.
#[derive(Default)]
struct Readmit {
    tick: Option<u64>,
    reread: Option<u64>,
    bound: Option<u64>,
    delay: u64,
}

/// A component target's definition: its one node, with empty state, sources and actions.
fn component_page(node: Value) -> Value {
    object([
        ("schemaVersion", Value::from(1)),
        ("nodes", Value::Array(vec![node])),
        ("state", object([])),
        ("sources", object([])),
        ("actions", object([])),
    ])
}

/// What a `reportPage` target opens.
#[derive(Debug, Clone)]
enum ReportTarget {
    /// A saved report by its id.
    Saved(String),
    /// A draft of the caller by its id (kn-dev spec p11/03 R41).
    Draft(String),
    /// `{page, id | definition, parameters?}`: a page the host was given (R7).
    Given(Value),
    /// A saved report on another page (kn-dev spec p11/07 R1): `{id, parameters, blocks?,
    /// compact?, inputs?, maxAgeSeconds?}`.
    Embed(Value),
}

impl ReportTarget {
    /// `{id}`, `{draft}`, `{embed}` or `{given}`.
    fn of(target: &Value) -> Option<Self> {
        let named = |name: &str| {
            str_of(target, name)
                .filter(|id| !id.is_empty())
                .map(str::to_owned)
        };
        if let Some(id) = named("id") {
            return Some(Self::Saved(id));
        }
        if let Some(draft) = named("draft") {
            return Some(Self::Draft(draft));
        }
        if let Some(embed) = target
            .get("embed")
            .filter(|embed| str_of(embed, "id").is_some_and(|id| !id.is_empty()))
        {
            return Some(Self::Embed(embed.clone()));
        }
        target
            .get("given")
            .filter(|given| given["page"].is_object())
            .map(|given| Self::Given(given.clone()))
    }
}

struct Session {
    number: u64,
    view: String,
    params: Map<String, Value>,
    query: Map<String, Value>,
    /// `open`'s target carried a `query`: the session has an address of its own (kn-dev spec p8/28
    /// R14a), so its drawers write `routeQuery` effects.
    addressed: bool,
    setup: bool,
    /// The render's area is `portal` (kn-dev spec p5/10 C16): a `PORTAL` caller's view.
    portal: bool,
    preview: bool,
    /// The view is the page (kn-dev spec p8/35 R7), not a part of one: its content gets a frame.
    page: bool,
    /// A read-only session (kn-dev spec p8/10 R14, `read_only.rs`): it never writes.
    read_only: bool,
    generation: u64,
    phase: Phase,
    subscription: Option<String>,
    acked: bool,
    admitted: Option<Admitted>,
    controller: Option<Controller>,
    shown: bool,
    holds: BTreeMap<String, Vec<String>>,
    tree: Option<Value>,
    /// The session's size class (R39, p2/44 R2): `compact`, `regular` or `wide`.
    size_class: String,
    /// A local target (R37), a component, a definition or a record page: admitted here, with no
    /// render read and no watch.
    local: bool,
    /// A `recordPage` target's collection (`record_view.rs`): its definition is read, the default
    /// record page built from it and opened as a local definition. A failed read is retryable.
    record_page: Option<String>,
    /// A `reportPage` target's report (kn-dev specs p11/02 R34, p11/03 R7, R41): it is read and
    /// its page opened as a local definition. A failed read is retryable.
    report_page: Option<ReportTarget>,
    /// A create form's collection and component target (kn-dev spec p8/32 R4b): its definition
    /// is read before the form opens.
    create_form: Option<(String, Value)>,
    /// That read's definition resource, primed into the session's controller as its shared
    /// `collection:<name>` catalog, so the page reads it once.
    prime: Option<Value>,
    /// Safe mode (R10, kn-dev spec p2/41): the package's render path, no watch, a re-admission
    /// every `ui.manifest.recheck-seconds`.
    safe: bool,
    readmit: Readmit,
    /// The wait before the next watch after a `view.unavailable` (R40): 500 ms, doubling up to
    /// 10 s, back to 500 ms at an ack, so a server that keeps refusing is not asked in a loop.
    rewatch_delay: u64,
    /// What the user typed in the tree that closed, for the next one admitted (R40a). A denial
    /// drops it; it goes with the session.
    drafts: Option<Drafts>,
}

impl Session {
    fn id(&self) -> String {
        format!("s{}", self.number)
    }

    /// Whether a tree is drawn that an uncertain admission may keep (R40).
    fn drawn(&self) -> bool {
        self.phase == Phase::Open && self.controller.is_some()
    }

    /// Whether the view reads its render only behind an acknowledged watch (annex §5): every app
    /// view, never a setup or a safe-mode one.
    fn watched(&self) -> bool {
        !self.setup && !self.safe
    }

    /// Whether a root `VIEW_UNAVAILABLE` may answer next time: a read failed (a view's, or a
    /// record page's definition read); a component's or a draft's refusal is its own.
    fn retryable(&self) -> bool {
        !self.local || self.record_page.is_some() || self.report_page.is_some()
    }
}

/// The shared UI core: metadata plus data in, a platform-neutral render tree out. Sans-I/O: every
/// request, timer and message is an effect the host carries out and answers.
pub struct UiCore {
    catalog: BTreeMap<String, Value>,
    served: ServedCatalog,
    manifest: Value,
    context: Value,
    time_zone: String,
    week_start: i64,
    now: String,
    io: Io,
    sessions: Vec<Session>,
    next_session: u64,
    /// The host's `format` and `plural` (R11).
    locale: Box<dyn Locale + Send + Sync>,
    /// The cell texts already formatted (R58).
    cells: crate::models::data_table::CellMemo,
    /// The look last resolved (R50), which `theme.apply` sends again when it changes.
    theme: Value,
    /// A manifest re-read is out (R40); `manifest_again`: a `manifest.changed` came during it.
    manifest_reading: bool,
    manifest_again: bool,
}

/// The effect owner of the core's own requests (no session is numbered 0).
const CORE_OWNER: u64 = 0;

/// The runtime manifest from a `GET /api/ui/manifest` document (`ui-manifest.v1`): its
/// attributes, and each relationship as the attributes of the `included` rows it names (a to-one
/// as one row or null, a to-many as a list). The message catalog is not in it, so `messages`
/// stays the installed one's. Any other document is installed as it is (the fixtures' flattened
/// manifests).
fn runtime_manifest(document: &Value, installed: &Value) -> Value {
    let data = &document["data"];
    if str_of(data, "type") != Some("ui-manifests") {
        // A flat manifest is installed as it is, and keeps the installed copy unless it has its
        // own, as a served one does.
        let mut manifest = document.clone();
        if let (Some(map), Some(messages)) = (manifest.as_object_mut(), installed.get("messages")) {
            map.entry("messages").or_insert_with(|| messages.clone());
        }
        return manifest;
    }
    let included: Vec<&Value> = document["included"]
        .as_array()
        .into_iter()
        .flatten()
        .collect();
    let row = |identifier: &Value| -> Value {
        included
            .iter()
            .find(|row| {
                row["type"] == identifier["type"]
                    && row["id"] == identifier["id"]
                    && row["id"].is_string()
            })
            .map_or(Value::Null, |row| row["attributes"].clone())
    };
    let mut manifest = data["attributes"].as_object().cloned().unwrap_or_default();
    for (name, relationship) in members(data.get("relationships")) {
        let value = match &relationship["data"] {
            Value::Array(identifiers) => Value::Array(
                identifiers
                    .iter()
                    .map(row)
                    .filter(|row| !row.is_null())
                    .collect(),
            ),
            Value::Object(_) => row(&relationship["data"]),
            _ => Value::Null,
        };
        manifest.insert(name.clone(), value);
    }
    if let Some(messages) = installed.get("messages") {
        manifest.insert("messages".to_owned(), messages.clone());
    }
    Value::Object(manifest)
}

struct Shared<'a> {
    catalog: &'a BTreeMap<String, Value>,
    manifest: &'a Value,
    context: &'a Value,
    time_zone: &'a str,
    week_start: i64,
    now: &'a str,
    locale: &'a dyn Locale,
    cells: &'a crate::models::data_table::CellMemo,
}

impl Shared<'_> {
    /// The values a session's controller reads: the host's, and the session's own (`held`).
    fn env_for<'b>(&'b self, held: &'b Held) -> Env<'b> {
        Env {
            messages: held.messages.as_deref(),
            currencies: &held.currencies,
            read_only: held.read_only,
            compact: held.compact,
            catalog: self.catalog,
            manifest: self.manifest,
            now: self.now,
            time_zone: self.time_zone,
            week_start: self.week_start,
            slug: str_of(self.context, "slug").unwrap_or_default(),
            context: self.context,
            locale: self.locale,
            cells: self.cells,
        }
    }

    fn renderer(&self) -> &str {
        str_of(self.context, "renderer").unwrap_or_default()
    }
}

fn controller_of(sessions: &mut [Session], id: u64) -> Option<&mut Controller> {
    sessions.iter_mut().find_map(|session| {
        session
            .controller
            .as_mut()
            .filter(|controller| controller.id == id)
    })
}

impl UiCore {
    /// A core for one catalog (the compiled component table), one UI manifest and the host's
    /// context (R10), formatting with the fixture locale (R52): for tests and fixtures.
    pub fn new(catalog: &Value, manifest: Value, context: Value) -> Self {
        Self::with_locale(catalog, manifest, context, Box::new(FixtureLocale))
    }

    /// A core that formats through the host's `locale` (R11, R33).
    pub fn with_locale(
        catalog: &Value,
        manifest: Value,
        context: Value,
        locale: Box<dyn Locale + Send + Sync>,
    ) -> Self {
        let catalog = catalog
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|entry| Some((str_of(entry, "key")?.to_owned(), entry.clone())))
            .collect();
        let served = ServedCatalog::new(&catalog);
        // A `GET /api/ui/manifest` document is flattened as a `manifest` input's is; a flat one
        // stays as it is.
        let manifest = runtime_manifest(&manifest, &Value::Null);
        let mut core = Self {
            catalog,
            served,
            manifest,
            context: Value::Null,
            time_zone: String::new(),
            week_start: 1,
            now: String::new(),
            io: Io::default(),
            sessions: Vec::new(),
            next_session: 0,
            locale,
            cells: Default::default(),
            theme: Value::Null,
            manifest_reading: false,
            manifest_again: false,
        };
        // Only the first context's seed counts.
        core.io.seed(str_of(&context, "seed"));
        core.set_context(context);
        core.theme = theme::resolve(&core.manifest, core.context.get("appearance"));
        core
    }

    fn set_context(&mut self, context: Value) {
        self.time_zone = view_time_zone(&[None, str_of(&context, "timeZone")]);
        self.week_start = context
            .get("weekStart")
            .and_then(Value::as_i64)
            .filter(|day| (1..=7).contains(day))
            .unwrap_or(1);
        self.now = str_of(&context, "now").unwrap_or_default().to_owned();
        self.context = context;
    }

    /// The workspace's look (R50, `theme.apply`'s `resolved`): what a host draws at start; a
    /// `manifest` or `context` input that changes it emits `theme.apply`.
    pub fn theme(&self) -> &Value {
        &self.theme
    }

    /// A web path (`/{slug}/…`) to `{route, params}` by the manifest's route table, or
    /// `{notFound: true}` (R36, p8/02 R50; kn-shell's router rules, `ui/conformance/routes/`).
    pub fn match_route(&self, path: &str) -> Value {
        crate::routes::match_route(
            &self.manifest,
            str_of(&self.context, "slug").unwrap_or_default(),
            path,
        )
    }

    /// Pasted HTML as a canonical `rich-text.v1` document (R49): what a rich-text editor inserts
    /// at its cursor. Pure; it touches no session.
    pub fn import_html(&self, html: &str) -> Value {
        crate::rich_text::import_html(html)
    }

    /// The session's current tree (`render-tree.v1`), as last sent.
    pub fn tree(&self, session: &str) -> Option<&Value> {
        self.sessions
            .iter()
            .find(|s| s.id() == session)
            .and_then(|s| s.tree.as_ref())
    }

    /// One input (`core-input.v1`) at `now`: the patches and effects it causes.
    pub fn handle(&mut self, input: &Value, now: Option<&str>) -> Output {
        self.now = now.map_or_else(
            || str_of(&self.context, "now").unwrap_or_default().to_owned(),
            str::to_owned,
        );
        self.io.effects.clear();
        let before: BTreeMap<u64, u64> = self
            .sessions
            .iter()
            .map(|s| (s.number, s.generation))
            .collect();
        self.apply(input);
        let look = theme::resolve(&self.manifest, self.context.get("appearance"));
        if look != self.theme {
            self.theme = look.clone();
            self.io.effects.push(object([
                ("kind", Value::from("theme.apply")),
                ("resolved", look),
            ]));
        }
        self.settle();
        self.keep_writes();
        let mut patches = Vec::new();
        let shared = Shared {
            catalog: &self.catalog,
            manifest: &self.manifest,
            context: &self.context,
            time_zone: &self.time_zone,
            week_start: self.week_start,
            now: &self.now,
            locale: &*self.locale,
            cells: &self.cells,
        };
        for session in &mut self.sessions {
            let tree = tree_of(session, &shared);
            let mut ops = Vec::new();
            let mut view = None;
            match (&session.tree, before.get(&session.number)) {
                (Some(old), Some(generation)) if *generation == session.generation => {
                    diff_node(&old["root"], &tree["root"], &mut ops);
                }
                _ => {
                    ops.push(object([
                        ("op", Value::from("replace")),
                        ("id", Value::from(ROOT)),
                        ("node", tree["root"].clone()),
                    ]));
                    view = Some(tree["view"].clone());
                }
            }
            if !ops.is_empty() {
                let mut patch = object([
                    ("session", Value::from(session.id())),
                    ("generation", Value::from(session.generation.to_string())),
                    ("ops", Value::Array(ops)),
                ]);
                if let (Some(view), Some(map)) = (view, patch.as_object_mut()) {
                    map.insert("view".to_owned(), view);
                }
                patches.push(patch);
            }
            session.tree = Some(tree);
        }
        Output {
            patches,
            effects: std::mem::take(&mut self.io.effects),
        }
    }

    /// What the sessions wrote that outlives them: each keeps its query for a rebuild, and a
    /// stored client setting becomes the core's until the host supplies newer ones (p8/34 R7).
    fn keep_writes(&mut self) {
        let mut stored = Vec::new();
        for session in &mut self.sessions {
            if let Some(controller) = session.controller.as_mut() {
                session.query.clone_from(&controller.query);
                stored.append(&mut controller.take_stored_settings());
            }
        }
        for (key, value) in stored {
            if !self.manifest.is_object() {
                self.manifest = empty_object();
            }
            if let Some(manifest) = self.manifest.as_object_mut() {
                let settings = manifest.entry("settings").or_insert_with(empty_object);
                if let Some(settings) = settings.as_object_mut() {
                    settings.insert(key, value);
                }
            }
        }
    }

    fn apply(&mut self, input: &Value) {
        match str_of(input, "kind") {
            Some("open") => self.open(input),
            Some("answer") => {
                let id = str_of(input, "id")
                    .and_then(|id| id.strip_prefix('e'))
                    .and_then(|n| n.parse::<u64>().ok());
                if let Some(id) = id {
                    self.answer(id, input.get("result").unwrap_or(&Value::Null));
                }
            }
            Some("event") => self.event(input),
            Some("routeQuery") => self.route_query(input),
            Some("realtime") => self.realtime(input.get("frame").unwrap_or(&Value::Null)),
            Some("close") => {
                let target = str_of(input, "session").unwrap_or_default().to_owned();
                if let Some(index) = self.sessions.iter().position(|s| s.id() == target) {
                    self.halt(index, true);
                    self.sessions.remove(index);
                }
            }
            Some("reportDefinition") => self.report_definition(input),
            Some("resize") => {
                // A report page and its pivots draw by it (kn-dev spec p11/02 R38).
                let target = str_of(input, "session").unwrap_or_default();
                let class = str_of(input, "sizeClass")
                    .filter(|class| matches!(*class, "compact" | "regular" | "wide"));
                if let (Some(session), Some(class)) =
                    (self.sessions.iter_mut().find(|s| s.id() == target), class)
                {
                    session.size_class = class.to_owned();
                    let compact = class == COMPACT;
                    if let Some(controller) = session
                        .controller
                        .as_mut()
                        .filter(|controller| controller.compact != compact)
                    {
                        controller.compact = compact;
                        controller.touched(&mut self.io);
                    }
                }
            }
            Some("context") => {
                if let Some(context) = input.get("context").filter(|c| c.is_object()) {
                    self.set_context(context.clone());
                    for index in 0..self.sessions.len() {
                        self.touch(index);
                    }
                }
            }
            Some("manifest") => {
                if let Some(document) = input.get("document").filter(|d| d.is_object()) {
                    self.install_manifest(document);
                }
            }
            Some("messages") => {
                // The host's message catalog (`GET /api/ui/messages`, R36): it replaces the
                // installed one, which a later manifest keeps.
                if let Some(messages) = input.get("messages").filter(|m| m.is_object()) {
                    if !self.manifest.is_object() {
                        self.manifest = empty_object();
                    }
                    if let Some(map) = self.manifest.as_object_mut() {
                        map.insert("messages".to_owned(), messages.clone());
                    }
                    for index in 0..self.sessions.len() {
                        self.touch(index);
                    }
                }
            }
            _ => {}
        }
    }

    fn install_manifest(&mut self, document: &Value) {
        self.manifest = runtime_manifest(document, &self.manifest);
        for index in 0..self.sessions.len() {
            self.touch(index);
        }
    }

    /// `manifest.changed` (R40): one re-read at a time; a change during it reads once more.
    fn read_manifest(&mut self) {
        if self.manifest_reading {
            self.manifest_again = true;
            return;
        }
        let request = Request::get(
            "/api/ui/manifest".to_owned(),
            Vec::new(),
            REQUEST_TIMEOUT_MS,
        );
        self.manifest_reading = self
            .io
            .http(CORE_OWNER, request, HttpCont::Manifest)
            .is_some();
    }

    fn manifest_answered(&mut self, reply: &Reply) {
        self.manifest_reading = false;
        // A failed read keeps the installed manifest: it is presentation, and every API still
        // authorizes each call (the shell's watcher, kn-shell `router/manifest.ts`).
        if let Some(document) = reply.ok_body().filter(|body| body["data"].is_object()) {
            let document = document.clone();
            self.install_manifest(&document);
        }
        if std::mem::take(&mut self.manifest_again) {
            self.read_manifest();
        }
    }

    /// The session's controller reconciles against changed host values.
    fn touch(&mut self, index: usize) {
        if let Some(controller) = self.sessions[index].controller.as_mut() {
            controller.touched(&mut self.io);
        }
    }

    fn open(&mut self, input: &Value) {
        let target = input.get("target").unwrap_or(&Value::Null);
        self.next_session += 1;
        let view = str_of(target, "view");
        let mut component = target.get("component").filter(|c| c.is_object()).cloned();
        let definition = target.get("definition").filter(|d| d.is_object()).cloned();
        let record_page = target
            .get("recordPage")
            .and_then(|page| str_of(page, "collection"))
            .filter(|collection| !collection.is_empty())
            .map(str::to_owned);
        let report_page = target
            .get("reportPage")
            .or_else(|| {
                // A route row names the page as a component (kn-dev spec p11/02 R34).
                let component = component.as_ref()?;
                (str_of(component, "key") == Some(crate::models::report_page::KEY))
                    .then(|| &component["props"])
            })
            .and_then(ReportTarget::of);
        if report_page.is_some() {
            component = None;
        }
        let local = component.is_some()
            || definition.is_some()
            || record_page.is_some()
            || report_page.is_some();
        // A definition target's area is its own, else the open's (default `app`).
        let area = str_of(target, "area").or_else(|| str_of(input, "area"));
        let session = Session {
            number: self.next_session,
            // A record page's name is the one the web's default page had, so a section's
            // collapse keys stay.
            view: view
                .or_else(|| str_of(target, "name").filter(|_| definition.is_some()))
                .map(str::to_owned)
                .or_else(|| {
                    record_page
                        .as_ref()
                        .map(|collection| format!("default.record.{collection}"))
                })
                .or_else(|| report_page.as_ref().map(|_| "report".to_owned()))
                .unwrap_or_default(),
            params: target
                .get("params")
                .and_then(Value::as_object)
                .cloned()
                .unwrap_or_default(),
            query: target
                .get("query")
                .and_then(Value::as_object)
                .cloned()
                .unwrap_or_default(),
            addressed: target.get("query").is_some_and(Value::is_object),
            setup: area == Some("setup"),
            portal: false,
            preview: input.get("preview") == Some(&Value::Bool(true)),
            page: input.get("page") == Some(&Value::Bool(true)),
            read_only: input.get("readOnly") == Some(&Value::Bool(true)),
            generation: 1,
            phase: if view.is_some() || local {
                Phase::Watching
            } else {
                Phase::NotFound
            },
            subscription: None,
            acked: false,
            admitted: None,
            controller: None,
            shown: false,
            holds: BTreeMap::new(),
            tree: None,
            size_class: str_of(input, "sizeClass").unwrap_or("regular").to_owned(),
            local,
            record_page: record_page.clone(),
            report_page: report_page.clone(),
            create_form: None,
            prime: None,
            safe: self.context.get("safeMode") == Some(&Value::Bool(true)),
            readmit: Readmit {
                delay: READMIT_BACKOFF_MS,
                ..Readmit::default()
            },
            rewatch_delay: READMIT_BACKOFF_MS,
            drafts: None,
        };
        if session.read_only {
            self.io.read_only.insert(session.number);
        }
        self.sessions.push(session);
        let index = self.sessions.len() - 1;
        if let Some(definition) = definition {
            let messages = target
                .get("messages")
                .and_then(Value::as_object)
                .map(|messages| Arc::new(messages.clone()));
            self.open_definition(index, definition, messages);
        } else if let Some(component) = component {
            match self.create_form(index, &component) {
                Some(collection) => {
                    self.sessions[index].create_form = Some((collection, component));
                    self.read_create_page(index);
                }
                None => self.open_component(index, &component),
            }
        } else if record_page.is_some() {
            self.read_record_page(index);
        } else if report_page.is_some() {
            self.read_report_page(index);
        } else if view.is_some() {
            self.admit(index);
        }
    }

    /// A component target (R37): a definition of one top-level node `page` with the target's
    /// literal props and empty state, sources and actions. The route row was authorized by the
    /// manifest, so nothing is read and nothing watched.
    fn open_component(&mut self, index: usize, component: &Value) {
        let definition = component_page(self.component_node(component));
        self.open_definition(index, definition, None);
    }

    /// The node `page` of a component target.
    fn component_node(&self, component: &Value) -> Value {
        let key = str_of(component, "key").unwrap_or_default();
        let props = component
            .get("props")
            .filter(|props| props.is_object())
            .cloned()
            .unwrap_or_else(empty_object);
        // A route row names a key only: the node takes the served version (a key the catalog
        // lacks draws its unknown-key status whatever it says).
        let version = self
            .catalog
            .get(key)
            .and_then(|entry| entry.get("version"))
            .filter(|version| version.is_string())
            .cloned()
            .unwrap_or_else(|| Value::from("1.0.0"));
        object([
            ("id", Value::from(PAGE)),
            ("componentVersion", version),
            ("kind", Value::from("component")),
            ("type", Value::from(key)),
            ("props", props),
            ("slots", empty_object()),
            ("events", empty_object()),
        ])
    }

    /// The collection of a component target that is a create form which may hold draft grids
    /// (kn-dev spec p8/32 R4b): `kn.record-form` with no `id`, in a catalog whose form has the
    /// `lines` slot.
    fn create_form(&self, index: usize, component: &Value) -> Option<String> {
        if str_of(component, "key") != Some(crate::models::record_form::KEY) {
            return None;
        }
        let lines = self.catalog.get(crate::models::record_form::KEY)?["slots"]
            .as_array()?
            .iter()
            .any(|slot| str_of(slot, "name") == Some("lines"));
        let props = &component["props"];
        if !lines || props.get("id").is_some_and(|id| !id.is_null()) {
            return None;
        }
        match &props["collection"] {
            Value::String(name) => Some(name.clone()),
            bound => str_of(bound, "$route")
                .and_then(|name| self.sessions[index].params.get(name))
                .and_then(Value::as_str)
                .map(str::to_owned),
        }
        .filter(|collection| !collection.is_empty())
    }

    /// A create form's read of its collection's definition (R4b).
    fn read_create_page(&mut self, index: usize) {
        let session = &mut self.sessions[index];
        let Some((collection, _)) = &session.create_form else {
            return;
        };
        session.phase = Phase::Reading;
        let path = format!(
            "/api/collection-definitions/{}",
            crate::controller::encode_component(collection)
        );
        let request = Request::get(path, Vec::new(), REQUEST_TIMEOUT_MS);
        let (number, generation) = (session.number, session.generation);
        let cont = HttpCont::RecordPage {
            session: number,
            generation,
        };
        if self.io.http(number, request, cont).is_none() {
            self.record_page_answered(number, generation, &Reply::Failed(Failure::Network));
        }
    }

    /// The create form's definition answered: with draft grids when it marks related lists,
    /// else (and after any failed read) the single node, which reads for itself.
    fn create_page_answered(&mut self, index: usize, component: &Value, reply: &Reply) {
        let node = self.component_node(component);
        let resource = reply.ok_body().map(|body| &body["data"]);
        let built = resource.and_then(|resource| {
            let attributes = &resource["attributes"];
            crate::record_view::create_page_node(attributes, node.clone(), &self.catalog)
        });
        if let Some(resource) = resource.filter(|resource| resource["attributes"].is_object()) {
            self.sessions[index].prime = Some(resource.clone());
        }
        let definition = component_page(built.unwrap_or(node));
        self.open_definition(index, definition, None);
    }

    /// A local definition (R37: a component target's, or a draft the builder previews, p2/35
    /// R15): admitted as a render's definition is, against the served catalog with the default
    /// limits; a refusal is the root's `VIEW_UNAVAILABLE`. `messages` lie over the manifest's for
    /// this session only (an author's unsaved copy).
    fn open_definition(
        &mut self,
        index: usize,
        definition: Value,
        messages: Option<Arc<Map<String, Value>>>,
    ) {
        let area = if self.sessions[index].setup {
            "setup"
        } else {
            "app"
        };
        if !refusals(&definition, area, &self.served, &DEFAULT_LIMITS, false).is_empty() {
            self.sessions[index].phase = Phase::Error;
            return;
        }
        self.mount(index, definition, DEFAULT_LIMITS, None, messages, None);
    }

    /// A `reportPage` target's read (kn-dev spec p11/02 R34): `GET /api/reports/{id}`.
    /// A draft is read from its own route, and a given page not at all.
    fn read_report_page(&mut self, index: usize) {
        let session = &mut self.sessions[index];
        let path = match &session.report_page {
            Some(ReportTarget::Saved(id)) => {
                // What a report takes may be changed from its own page (kn-dev spec p11/07 R7).
                self.io.kept_reports.clear();
                crate::models::report_page::report_path(id)
            }
            Some(ReportTarget::Draft(id)) => crate::models::report_draft::draft_path(id),
            Some(ReportTarget::Embed(embed)) => {
                crate::models::report_page::report_path(str_of(embed, "id").unwrap_or_default())
            }
            Some(ReportTarget::Given(given)) => {
                let given = given.clone();
                self.open_report(index, |catalog, env| {
                    crate::report::given(&given, catalog, env)
                });
                return;
            }
            None => return,
        };
        session.phase = Phase::Reading;
        let request = Request::get(path, Vec::new(), REQUEST_TIMEOUT_MS);
        let (number, generation) = (session.number, session.generation);
        let cont = HttpCont::RecordPage {
            session: number,
            generation,
        };
        if self.io.http(number, request, cont).is_none() {
            self.record_page_answered(number, generation, &Reply::Failed(Failure::Network));
        }
    }

    /// The report answered: its layout and an input per parameter open as a local definition
    /// (`report.rs`), judged as a report's own.
    fn open_report(
        &mut self,
        index: usize,
        open: impl FnOnce(
            &BTreeMap<String, Value>,
            &Env<'_>,
        ) -> Option<(Value, crate::report::ReportState)>,
    ) {
        match self.admitted_report(index, open) {
            Some((definition, report)) => {
                self.mount(index, definition, DEFAULT_LIMITS, None, None, Some(report));
            }
            None => self.sessions[index].phase = Phase::Error,
        }
    }

    /// `reportDefinition` (kn-dev spec p11/04 R20): a given page as its author changed it. The
    /// values a reader chose and the state of the blocks that are still there stay, and so do the
    /// figures when only the page changed. A page that cannot be drawn changes nothing.
    fn report_definition(&mut self, input: &Value) {
        let target = str_of(input, "session").unwrap_or_default();
        let Some(index) = self.sessions.iter().position(|s| s.id() == target) else {
            return;
        };
        if !matches!(
            self.sessions[index].report_page,
            Some(ReportTarget::Given(_))
        ) {
            return;
        }
        let given = object([
            ("page", input["page"].clone()),
            ("definition", input["definition"].clone()),
        ]);
        let Some((definition, mut report)) = self.admitted_report(index, |catalog, env| {
            crate::report::given(&given, catalog, env)
        }) else {
            return;
        };
        let session = &mut self.sessions[index];
        session.report_page = Some(ReportTarget::Given(given));
        let kept = session.controller.as_mut().map(|controller| {
            report.first = crate::models::report_page::chosen(controller);
            if let Some(before) = controller.report.take() {
                report.keep(before);
            }
            controller.take_locals()
        });
        self.halt(index, true);
        self.sessions[index].generation += 1;
        self.mount(index, definition, DEFAULT_LIMITS, None, None, Some(report));
        if let (Some(kept), Some(controller)) = (kept, self.sessions[index].controller.as_mut()) {
            controller.give_locals(kept);
        }
    }

    fn admitted_report(
        &self,
        index: usize,
        open: impl FnOnce(
            &BTreeMap<String, Value>,
            &Env<'_>,
        ) -> Option<(Value, crate::report::ReportState)>,
    ) -> Option<(Value, crate::report::ReportState)> {
        let held = Held {
            read_only: self.sessions[index].read_only,
            ..Held::default()
        };
        let shared = Shared {
            catalog: &self.catalog,
            manifest: &self.manifest,
            context: &self.context,
            time_zone: &self.time_zone,
            week_start: self.week_start,
            now: &self.now,
            locale: &*self.locale,
            cells: &self.cells,
        };
        open(&self.catalog, &shared.env_for(&held)).filter(|(definition, _)| {
            refusals(definition, "app", &self.served, &DEFAULT_LIMITS, true).is_empty()
        })
    }

    /// Opens a draft's page from its resource (kn-dev spec p11/03 R41).
    fn open_draft(&mut self, index: usize, resource: &Value) {
        self.open_report(index, |catalog, env| {
            crate::models::report_draft::open(resource, catalog, env)
        });
    }

    /// The drafts that ended while they were shown open their pages in place, with what the reader
    /// typed meanwhile. True when one did.
    fn drafts_ended(&mut self) -> bool {
        let mut opened = false;
        for index in 0..self.sessions.len() {
            let ended = self.sessions[index]
                .controller
                .as_mut()
                .and_then(|controller| {
                    let next = controller.report.as_mut()?.next.take()?;
                    let node = crate::models::report_page::node_of(controller)?;
                    Some((next, crate::models::report_ask::text(controller, &node)))
                });
            let Some((resource, typed)) = ended else {
                continue;
            };
            self.halt(index, true);
            self.sessions[index].generation += 1;
            self.open_draft(index, &resource);
            if let Some(controller) = self.sessions[index].controller.as_mut()
                && let Some(node) = crate::models::report_page::node_of(controller)
                && !typed.is_empty()
            {
                crate::models::report_ask::typed(controller, &mut self.io, &node, &typed);
            }
            opened = true;
        }
        opened
    }

    /// Sends the runs of reports on other pages, [`AT_ONCE`] at a time over every session, the one
    /// that waited longest first (kn-dev spec p11/07 R4). A closed session holds no place. True
    /// when it sent one.
    fn embeds_sent(&mut self) -> bool {
        use crate::models::report_block::{AT_ONCE, running, send, turn};
        let controllers = || self.sessions.iter().filter_map(|it| it.controller.as_ref());
        if controllers().filter(|it| running(it)).count() >= AT_ONCE {
            return false;
        }
        let next = controllers()
            .filter_map(|it| Some((turn(it)?, it.id)))
            .min();
        let Some((_, id)) = next else {
            return false;
        };
        let shared = Shared {
            catalog: &self.catalog,
            manifest: &self.manifest,
            context: &self.context,
            time_zone: &self.time_zone,
            week_start: self.week_start,
            now: &self.now,
            locale: &*self.locale,
            cells: &self.cells,
        };
        if let Some(controller) = controller_of(&mut self.sessions, id) {
            let held = controller.held();
            send(controller, &mut self.io, &shared.env_for(&held));
        }
        true
    }

    /// A `recordPage` target's read (ops/ui-ledger R23): `GET /api/collection-definitions/{name}`
    /// with its guard timer, as any read.
    fn read_record_page(&mut self, index: usize) {
        let session = &mut self.sessions[index];
        let Some(collection) = session.record_page.as_deref() else {
            return;
        };
        session.phase = Phase::Reading;
        let path = format!(
            "/api/collection-definitions/{}",
            crate::controller::encode_component(collection)
        );
        let request = Request::get(path, Vec::new(), REQUEST_TIMEOUT_MS);
        let (number, generation) = (session.number, session.generation);
        let cont = HttpCont::RecordPage {
            session: number,
            generation,
        };
        if self.io.http(number, request, cont).is_none() {
            self.record_page_answered(number, generation, &Reply::Failed(Failure::Network));
        }
    }

    /// The definition answered: the default record page of it (its `generated` body: the
    /// detail's own field list) opens as a local definition, with the definition primed as the
    /// page's shared catalog. A `404` is the root's not-found; any other failure, a timeout or a
    /// page the core cannot build is `VIEW_UNAVAILABLE`, which `$retry` reads again.
    fn record_page_answered(&mut self, number: u64, generation: u64, reply: &Reply) {
        let Some(index) = self.index_of(number) else {
            return;
        };
        if self.sessions[index].generation != generation {
            return;
        }
        if let Some((_, component)) = self.sessions[index].create_form.clone() {
            if !matches!(reply, Reply::Failed(Failure::Cancelled)) {
                self.create_page_answered(index, &component, reply);
            }
            return;
        }
        let Some(body) = reply.ok_body() else {
            if matches!(reply, Reply::Failed(Failure::Cancelled)) {
                return;
            }
            // A draft whose content the caller may no longer see says so and takes a question.
            if let Some(ReportTarget::Draft(id)) = &self.sessions[index].report_page
                && crate::models::report_page::code_of(reply) == Some("REPORT_RESULT_OUTDATED")
            {
                let resource = crate::models::report_draft::outdated(id);
                self.open_draft(index, &resource);
                return;
            }
            // On another page a report the reader may not open is one that is not there.
            let embedded = matches!(
                self.sessions[index].report_page,
                Some(ReportTarget::Embed(_))
            );
            self.sessions[index].phase = match reply.error_status() {
                Some(404) => Phase::NotFound,
                Some(403) if embedded => Phase::NotFound,
                _ => Phase::Error,
            };
            return;
        };
        let resource = &body["data"];
        match &self.sessions[index].report_page {
            Some(ReportTarget::Draft(_)) => {
                self.open_draft(index, resource);
                return;
            }
            Some(ReportTarget::Embed(embed)) => {
                let embed = embed.clone();
                self.open_report(index, |catalog, env| {
                    crate::report::embedded(resource, &embed, catalog, env)
                });
                return;
            }
            Some(_) => {
                self.open_report(index, |catalog, env| {
                    crate::report::open(resource, catalog, env)
                });
                return;
            }
            None => {}
        }
        let built = Some(&resource["attributes"])
            .filter(|attributes| attributes.is_object())
            .and_then(|attributes| {
                crate::record_view::default_record_view(
                    attributes,
                    crate::record_view::Body::Generated,
                    &self.catalog,
                )
                .ok()
            });
        let Some(definition) = built else {
            self.sessions[index].phase = Phase::Error;
            return;
        };
        self.sessions[index].prime = Some(resource.clone());
        self.open_definition(index, definition, None);
    }

    /// The default record page of a collection definition (`attributes` of
    /// `/api/collection-definitions/{name}`) as a `view.v1` definition at the served catalog's
    /// versions (ops/ui-ledger R23; the page builder's start, spec p2/35 R16). Pure: it touches no
    /// session. `Err` names a key the catalog lacks.
    pub fn default_record_view(
        &self,
        definition: &Value,
        body: crate::record_view::Body,
    ) -> Result<Value, String> {
        crate::record_view::default_record_view(definition, body, &self.catalog)
    }

    /// Fills a view template (`view-template.v1`, kn-dev spec p8/33 R7) against a collection
    /// definition, at the served catalog's versions: `{definition, omitted}` or
    /// `{unavailable, omitted}`. Pure: it touches no session.
    pub fn fill_view_template(
        &self,
        template: &Value,
        kind: crate::view_template::Kind,
        collection: &Value,
    ) -> Value {
        crate::view_template::fill(template, kind, collection, &self.catalog)
    }

    /// A fresh watch; an app view reads its render after the ack, a setup one at once.
    fn admit(&mut self, index: usize) {
        if self.sessions[index].safe {
            // Safe mode's views are package content: no watch, so no ack (kn-dev spec p2/41).
            self.sessions[index].phase = Phase::Watching;
            self.read_render(index);
            return;
        }
        let uuid = self.io.uuid();
        let session = &mut self.sessions[index];
        session.subscription = Some(uuid.clone());
        session.acked = false;
        session.phase = Phase::Watching;
        let frame = object([
            ("type", Value::from("view.subscribe")),
            ("subscriptionId", Value::from(uuid)),
            ("view", Value::from(session.view.as_str())),
        ]);
        self.io.push(object([
            ("kind", Value::from("realtime.send")),
            ("frame", frame),
        ]));
        if session.setup {
            self.read_render(index);
            return;
        }
        let cont = TimerCont::Ack {
            session: session.number,
            generation: session.generation,
        };
        self.io.timer(session.number, ACK_TIMEOUT_MS, cont);
    }

    fn read_render(&mut self, index: usize) {
        let session = &mut self.sessions[index];
        // A re-admission keeps the drawn tree.
        if session.controller.is_none() {
            session.phase = Phase::Reading;
        }
        let path = if session.safe {
            format!("/api/ui/safe/views/{}", session.view)
        } else {
            format!("/api/ui-views/{}/render", session.view)
        };
        let request = Request::get(path, Vec::new(), REQUEST_TIMEOUT_MS);
        let (number, generation) = (session.number, session.generation);
        let cont = HttpCont::Render {
            session: number,
            generation,
        };
        if self.io.http(number, request, cont).is_none() {
            self.render_answered(number, generation, &Reply::Failed(Failure::Network));
        }
    }

    fn end_watch(&mut self, index: usize) {
        if let Some(subscription) = self.sessions[index].subscription.take() {
            let frame = object([
                ("type", Value::from("view.unsubscribe")),
                ("subscriptionId", Value::from(subscription)),
            ]);
            self.io.push(object([
                ("kind", Value::from("realtime.send")),
                ("frame", frame),
            ]));
        }
    }

    fn fail(&mut self, index: usize, phase: Phase) {
        self.end_watch(index);
        self.closed(index, phase);
    }

    /// The closed session draws `phase`; one the caller may not see keeps no draft (R40a).
    fn closed(&mut self, index: usize, phase: Phase) {
        let session = &mut self.sessions[index];
        session.phase = phase;
        if phase == Phase::NotFound {
            session.drafts = None;
        }
    }

    /// Ends the session's generation: its watch, its reads and its tree. What the user typed waits
    /// for the next one.
    fn halt(&mut self, index: usize, unsubscribe: bool) {
        if unsubscribe {
            self.end_watch(index);
        } else {
            self.sessions[index].subscription = None;
        }
        let session = &mut self.sessions[index];
        let holds = std::mem::take(&mut session.holds);
        if let Some(mut controller) = session.controller.take() {
            for names in holds.values() {
                controller.release(&mut self.io, names);
            }
            session.drafts = Some(controller.take_drafts()).filter(|drafts| !drafts.is_empty());
            controller.stop(&mut self.io);
        }
        session.admitted = None;
        session.shown = false;
        let number = session.number;
        let ids: Vec<u64> = self
            .io
            .pending
            .iter()
            .filter(|(_, pending)| {
                pending.session == number && !matches!(pending.kind, PendingKind::Timer(_))
            })
            .map(|(id, _)| *id)
            .collect();
        for id in ids {
            self.io.cancel(id);
        }
    }

    fn index_of(&self, number: u64) -> Option<usize> {
        self.sessions
            .iter()
            .position(|session| session.number == number)
    }

    fn answer(&mut self, id: u64, result: &Value) {
        // A late answer to a cancelled or unknown id is dropped (R12).
        let Some(pending) = self.io.pending.remove(&id) else {
            return;
        };
        match pending.kind {
            PendingKind::Http(cont) => {
                let reply = reply_of(result);
                if matches!(reply, Reply::Answer { status: 401, .. }) {
                    self.sign_out();
                    return;
                }
                self.http_answered(cont, &reply);
            }
            PendingKind::Upload(cont) => self.http_answered(cont, &reply_of(result)),
            PendingKind::Pick {
                controller,
                node,
                step,
            } => {
                let files = result
                    .get("files")
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default();
                let shared = Shared {
                    catalog: &self.catalog,
                    manifest: &self.manifest,
                    context: &self.context,
                    time_zone: &self.time_zone,
                    week_start: self.week_start,
                    now: &self.now,
                    locale: &*self.locale,
                    cells: &self.cells,
                };
                if let Some(controller) = controller_of(&mut self.sessions, controller) {
                    let held = controller.held();
                    let env = shared.env_for(&held);
                    controller.block_picked(&mut self.io, &env, &node, &step, &files);
                }
            }
            PendingKind::Device {
                controller,
                node,
                step,
            } => {
                // `{value}`; a `{failure}` (the host cancelled or failed) is a cancel.
                let value = result.get("value").cloned().unwrap_or(Value::Null);
                let shared = Shared {
                    catalog: &self.catalog,
                    manifest: &self.manifest,
                    context: &self.context,
                    time_zone: &self.time_zone,
                    week_start: self.week_start,
                    now: &self.now,
                    locale: &*self.locale,
                    cells: &self.cells,
                };
                if let Some(controller) = controller_of(&mut self.sessions, controller) {
                    let held = controller.held();
                    let env = shared.env_for(&held);
                    controller.block_device_answered(&mut self.io, &env, &node, &step, &value);
                }
            }
            PendingKind::Confirm {
                controller,
                run,
                record,
                input,
            } => {
                self.io.confirm_open = false;
                let yes = result.get("confirmed") == Some(&Value::Bool(true));
                let shared = Shared {
                    catalog: &self.catalog,
                    manifest: &self.manifest,
                    context: &self.context,
                    time_zone: &self.time_zone,
                    week_start: self.week_start,
                    now: &self.now,
                    locale: &*self.locale,
                    cells: &self.cells,
                };
                if let Some(controller) = controller_of(&mut self.sessions, controller) {
                    let held = controller.held();
                    let env = shared.env_for(&held);
                    controller.confirmed(&mut self.io, &env, run, yes, record, input);
                }
            }
            PendingKind::Timer(TimerCont::Ack {
                session,
                generation,
            }) => {
                if let Some(index) = self.index_of(session) {
                    let session = &mut self.sessions[index];
                    if session.generation == generation && session.phase == Phase::Watching {
                        session.phase = Phase::Error;
                    }
                }
            }
            PendingKind::Timer(TimerCont::Readmit { session }) => self.readmit_fired(id, session),
            PendingKind::Timer(TimerCont::Rewatch {
                session,
                generation,
            }) => {
                if let Some(index) = self.index_of(session) {
                    let session = &self.sessions[index];
                    if session.generation != generation {
                        // A later generation has its own watch.
                    } else if session.phase == Phase::Watching {
                        self.admit(index);
                    } else if session.drawn() && session.subscription.is_none() {
                        // A drawn view asks for its watch again and re-reads in place.
                        self.admit(index);
                        self.sessions[index].phase = Phase::Open;
                    }
                }
            }
            PendingKind::Timer(TimerCont::Block {
                controller,
                node,
                step,
            }) => {
                let shared = Shared {
                    catalog: &self.catalog,
                    manifest: &self.manifest,
                    context: &self.context,
                    time_zone: &self.time_zone,
                    week_start: self.week_start,
                    now: &self.now,
                    locale: &*self.locale,
                    cells: &self.cells,
                };
                if let Some(controller) = controller_of(&mut self.sessions, controller) {
                    let held = controller.held();
                    let env = shared.env_for(&held);
                    controller.block_fired(&mut self.io, &env, &node, &step);
                }
            }
            PendingKind::Timer(TimerCont::Guard { http }) => {
                if let Some(guarded) = self.io.pending.remove(&http) {
                    self.io.push_cancel(http);
                    if let PendingKind::Http(cont) | PendingKind::Upload(cont) = guarded.kind {
                        self.http_answered(cont, &Reply::Failed(Failure::Timeout));
                    }
                }
            }
        }
    }

    fn http_answered(&mut self, cont: HttpCont, reply: &Reply) {
        match cont {
            HttpCont::Manifest => self.manifest_answered(reply),
            HttpCont::Render {
                session,
                generation,
            } => self.render_answered(session, generation, reply),
            HttpCont::RecordPage {
                session,
                generation,
            } => self.record_page_answered(session, generation, reply),
            HttpCont::Source { controller, serial } => {
                if let Some(controller) = controller_of(&mut self.sessions, controller) {
                    controller.source_answered(&mut self.io, serial, reply, &*self.locale);
                }
            }
            HttpCont::LoadMore {
                controller,
                serial,
                module,
            } => {
                if let Some(controller) = controller_of(&mut self.sessions, controller) {
                    controller.page_answered(&mut self.io, serial, module.is_some(), reply);
                }
            }
            HttpCont::Adapter {
                controller,
                run,
                step,
            } => {
                if let Some(controller) = controller_of(&mut self.sessions, controller) {
                    controller.adapter_answered(&mut self.io, run, step, reply);
                }
            }
            HttpCont::Block {
                controller,
                node,
                step,
            } => {
                let shared = Shared {
                    catalog: &self.catalog,
                    manifest: &self.manifest,
                    context: &self.context,
                    time_zone: &self.time_zone,
                    week_start: self.week_start,
                    now: &self.now,
                    locale: &*self.locale,
                    cells: &self.cells,
                };
                if let Some(controller) = controller_of(&mut self.sessions, controller) {
                    let held = controller.held();
                    let env = shared.env_for(&held);
                    controller.block_answered(&mut self.io, &env, &node, &step, reply);
                }
            }
            HttpCont::Catalog { controller, key } => {
                let shared = Shared {
                    catalog: &self.catalog,
                    manifest: &self.manifest,
                    context: &self.context,
                    time_zone: &self.time_zone,
                    week_start: self.week_start,
                    now: &self.now,
                    locale: &*self.locale,
                    cells: &self.cells,
                };
                if let Some(controller) = controller_of(&mut self.sessions, controller) {
                    let held = controller.held();
                    let env = shared.env_for(&held);
                    controller.catalog_answered(&mut self.io, &env, &key, reply);
                }
            }
        }
    }

    fn render_answered(&mut self, number: u64, generation: u64, reply: &Reply) {
        let Some(index) = self.index_of(number) else {
            return;
        };
        if self.sessions[index].generation != generation {
            return;
        }
        // A drawn view's re-admission: its tree stays while the answer decides (R37, R40).
        let recheck = self.sessions[index].controller.is_some();
        let Some(body) = reply.ok_body() else {
            if matches!(reply, Reply::Failed(Failure::Cancelled)) {
                return;
            }
            if recheck {
                self.readmit_failed(index, reply);
                return;
            }
            let phase = if reply.error_status() == Some(404) {
                Phase::NotFound
            } else {
                Phase::Error
            };
            self.fail(index, phase);
            return;
        };
        let Some(view) = admitted_view(body, &self.sessions[index].view, &self.served) else {
            if recheck {
                self.refuse(index, Phase::Error);
            } else {
                self.fail(index, Phase::Error);
            }
            return;
        };
        if recheck {
            // A `200`: the admission is certain again; an equal hash changes nothing.
            let session = &mut self.sessions[index];
            session.readmit.bound = None;
            session.readmit.delay = READMIT_BACKOFF_MS;
            let same = session
                .admitted
                .as_ref()
                .is_some_and(|admitted| admitted.content_hash == view.content_hash);
            let watched = session.watched();
            if let Some(controller) = session.controller.as_mut().filter(|_| same) {
                // The same definition under limits that may have moved.
                controller.limits = view.limits;
            } else {
                // An app view's watch is the one this answer was read behind: it goes on.
                let watch = session.subscription.take().filter(|_| watched);
                self.halt(index, false);
                self.sessions[index].subscription = watch;
                self.sessions[index].generation += 1;
                self.sessions[index].portal = view.portal;
                self.mount(
                    index,
                    view.definition,
                    view.limits,
                    Some(view.content_hash),
                    None,
                    None,
                );
            }
            if !watched {
                self.schedule_tick(index);
            }
            return;
        }
        let rechecked = self.sessions[index].safe || self.sessions[index].setup;
        self.sessions[index].portal = view.portal;
        self.mount(
            index,
            view.definition,
            view.limits,
            Some(view.content_hash),
            None,
            None,
        );
        if rechecked {
            self.schedule_tick(index);
        }
    }

    /// Starts the session's controller over an admitted definition; `content_hash` is the render
    /// read's (a component target has none, so its `view` stays null).
    fn mount(
        &mut self,
        index: usize,
        definition: Value,
        limits: Limits,
        content_hash: Option<String>,
        messages: Option<Arc<Map<String, Value>>>,
        report: Option<crate::report::ReportState>,
    ) {
        let number = self.sessions[index].number;
        let shared = Shared {
            catalog: &self.catalog,
            manifest: &self.manifest,
            context: &self.context,
            time_zone: &self.time_zone,
            week_start: self.week_start,
            now: &self.now,
            locale: &*self.locale,
            cells: &self.cells,
        };
        let held = Held {
            messages: messages.clone(),
            read_only: self.sessions[index].read_only,
            compact: self.sessions[index].size_class == COMPACT,
            ..Held::default()
        };
        let env = shared.env_for(&held);
        let session = &mut self.sessions[index];
        session.phase = Phase::Open;
        session.admitted = content_hash.map(|content_hash| Admitted {
            name: session.view.clone(),
            content_hash,
        });
        let mut controller = Controller::new(
            &mut self.io,
            number,
            definition,
            limits,
            session.params.clone(),
            session.preview,
            &env,
        );
        if let Some(drafts) = session.drafts.take() {
            controller.give_drafts(drafts);
        }
        if let Some(resource) = session.prime.take() {
            controller.prime_collection(&resource);
        }
        controller.set_read_only(session.read_only);
        controller.framed = session.page;
        controller.area = if session.setup {
            "setup"
        } else if session.portal {
            "portal"
        } else {
            "app"
        };
        controller.query = session.query.clone();
        controller.addressed = session.addressed;
        controller.address_opened(&mut self.io);
        controller.view = session.view.clone();
        controller.messages = messages;
        controller.compact = held.compact;
        if report.is_some() {
            controller.report = report;
            crate::models::report_page::take_address(&mut controller, &mut self.io, &env);
        }
        controller.start(&mut self.io);
        session.controller = Some(controller);
    }

    /// The tick of `ui.manifest.recheck-seconds`, a manifest setting, at most its ceiling (kn-shell
    /// `viewGate.ts`'s `recheckMs`).
    fn recheck_ms(&self) -> u64 {
        let seconds = self
            .manifest
            .get("settings")
            .and_then(|settings| settings.get("ui.manifest.recheck-seconds"))
            .and_then(Value::as_f64)
            .filter(|seconds| seconds.is_finite() && *seconds > 0.0)
            .unwrap_or(RECHECK_DEFAULT_SECONDS);
        (seconds.min(RECHECK_CEILING_SECONDS) * 1000.0) as u64
    }

    fn schedule_tick(&mut self, index: usize) {
        let after = self.recheck_ms();
        let number = self.sessions[index].number;
        let cont = TimerCont::Readmit { session: number };
        self.sessions[index].readmit.tick = Some(self.io.timer(number, after, cont));
    }

    /// A re-admission that did not answer `200`: a `404` is not-found, a `503`, timeout or
    /// network failure reads again after a backoff within the bound, anything else is the error.
    fn readmit_failed(&mut self, index: usize, reply: &Reply) {
        let status = reply.error_status();
        let phase = match status {
            Some(404) => Some(Phase::NotFound),
            Some(503) => None,
            _ => (!matches!(reply, Reply::Failed(_))).then_some(Phase::Error),
        };
        if let Some(phase) = phase {
            self.refuse(index, phase);
            return;
        }
        self.bound(index);
        let number = self.sessions[index].number;
        let delay = self.sessions[index].readmit.delay;
        self.sessions[index].readmit.delay = (delay * 2).min(READMIT_BOUND_MS);
        let cont = TimerCont::Readmit { session: number };
        self.sessions[index].readmit.reread = Some(self.io.timer(number, delay, cont));
    }

    /// The admission is uncertain: the bound runs from the first such event, never restarted.
    fn bound(&mut self, index: usize) {
        let session = &mut self.sessions[index];
        if session.readmit.bound.is_none() {
            let number = session.number;
            let cont = TimerCont::Readmit { session: number };
            session.readmit.bound = Some(self.io.timer(number, READMIT_BOUND_MS, cont));
        }
    }

    /// A drawn view's admission became uncertain (R40): it asks for a fresh watch and admission
    /// with its tree in place. A render read already out was asked before the event, so its answer
    /// proves nothing and is withdrawn.
    fn readmit(&mut self, index: usize, host: bool) {
        // The event ended the watch, but for one asked for since: a lost socket is told once per
        // watch of the tab, and that one may still be queued in the host.
        let session = &mut self.sessions[index];
        if !host || session.acked {
            session.subscription = None;
        }
        self.end_watch(index);
        self.withdraw_render(index);
        if self.sessions[index].watched() {
            self.bound(index);
        }
        self.admit(index);
        self.sessions[index].phase = Phase::Open;
    }

    fn withdraw_render(&mut self, index: usize) {
        let session = &mut self.sessions[index];
        session.readmit.reread = None;
        let number = session.number;
        let reads: Vec<u64> = self
            .io
            .pending
            .iter()
            .filter(|(_, pending)| {
                matches!(&pending.kind, PendingKind::Http(HttpCont::Render { session, .. })
                    if *session == number)
            })
            .map(|(id, _)| *id)
            .collect();
        for id in reads {
            self.io.cancel(id);
        }
    }

    /// The bound ran out with no `200` (R40): an app view closes. One still waiting for its watch's
    /// ack, or to ask for a watch again, keeps doing so and opens when that answers; one whose
    /// render read keeps failing waits for its Retry.
    fn bound_over(&mut self, index: usize) {
        if !self.sessions[index].watched() {
            self.close_as(index, Phase::Error);
            return;
        }
        let session = &mut self.sessions[index];
        let refused = session.subscription.is_none();
        let waiting = session.subscription.take_if(|_| !session.acked);
        self.end_watch(index);
        self.close_as(index, Phase::Error);
        self.sessions[index].subscription = waiting;
        if refused {
            self.sessions[index].phase = Phase::Watching;
            self.rewatch(index);
        }
    }

    /// The next watch, after the session's backoff (500 ms, doubling to 10 s, reset by an ack),
    /// never at once.
    fn rewatch(&mut self, index: usize) {
        let session = &mut self.sessions[index];
        let delay = session.rewatch_delay;
        session.rewatch_delay = (delay * 2).min(READMIT_BOUND_MS);
        let number = session.number;
        let cont = TimerCont::Rewatch {
            session: number,
            generation: session.generation,
        };
        self.io.timer(number, delay, cont);
    }

    /// One of a drawn view's timers fired: the bound closes it; a tick or a backoff reads the
    /// render again.
    fn readmit_fired(&mut self, id: u64, number: u64) {
        let Some(index) = self.index_of(number) else {
            return;
        };
        let session = &mut self.sessions[index];
        if session.phase != Phase::Open {
            return;
        }
        let readmit = &mut session.readmit;
        if readmit.bound == Some(id) {
            self.bound_over(index);
            return;
        }
        if readmit.tick == Some(id) {
            readmit.tick = None;
        } else if readmit.reread == Some(id) {
            readmit.reread = None;
        } else {
            return;
        }
        // A setup view whose watch was refused asks for one again at its tick, and stays drawn:
        // the re-read beside the new watch decides, as at any tick.
        if session.setup && !session.safe && session.subscription.is_none() {
            self.admit(index);
            self.sessions[index].phase = Phase::Open;
            return;
        }
        self.read_render(index);
    }

    /// Opens a closed view again: a new generation, fresh backoffs, and a new admission.
    fn reopen(&mut self, index: usize) {
        self.halt(index, true);
        let session = &mut self.sessions[index];
        session.readmit = Readmit {
            delay: READMIT_BACKOFF_MS,
            ..Readmit::default()
        };
        session.rewatch_delay = READMIT_BACKOFF_MS;
        session.generation += 1;
        if session.record_page.is_some() {
            self.read_record_page(index);
        } else if session.report_page.is_some() {
            self.read_report_page(index);
        } else {
            self.admit(index);
        }
    }

    /// A re-admission's own refusal: the drawn view closes at once, an app view's watch with it.
    fn refuse(&mut self, index: usize, phase: Phase) {
        if self.sessions[index].watched() {
            self.end_watch(index);
        }
        self.close_as(index, phase);
    }

    /// Unmounts a drawn view: its reads and controller end, a new generation draws `phase`.
    fn close_as(&mut self, index: usize, phase: Phase) {
        self.halt(index, false);
        let session = &mut self.sessions[index];
        session.readmit = Readmit {
            delay: READMIT_BACKOFF_MS,
            ..Readmit::default()
        };
        session.generation += 1;
        self.closed(index, phase);
    }

    /// R43: an answered `401` ends every session; nothing is retried.
    fn sign_out(&mut self) {
        for index in 0..self.sessions.len() {
            self.halt(index, false);
        }
        self.sessions.clear();
        self.io.kept_reports.clear();
        self.io.push(object([("kind", Value::from("signedOut"))]));
    }

    fn realtime(&mut self, frame: &Value) {
        let kind = str_of(frame, "type").unwrap_or_default();
        if kind == "manifest.changed" {
            self.read_manifest();
            return;
        }
        if kind == "record.changed" || kind == "resync" {
            // R40: a held collection changed; each block holding it reads again what it shows.
            let collection = str_of(frame, "collection").filter(|_| kind == "record.changed");
            let record = str_of(frame, "recordId");
            let shared = Shared {
                catalog: &self.catalog,
                manifest: &self.manifest,
                context: &self.context,
                time_zone: &self.time_zone,
                week_start: self.week_start,
                now: &self.now,
                locale: &*self.locale,
                cells: &self.cells,
            };
            for session in &mut self.sessions {
                if let Some(controller) = session.controller.as_mut() {
                    let held = controller.held();
                    let env = shared.env_for(&held);
                    controller.collection_changed(&mut self.io, &env, collection, record);
                }
            }
            if kind == "record.changed" {
                return;
            }
        }
        let host = kind == "disconnected" || kind == "credentialsLost";
        for index in 0..self.sessions.len() {
            let session = &mut self.sessions[index];
            let ours = session.subscription.is_some()
                && frame.get("subscriptionId").and_then(Value::as_str)
                    == session.subscription.as_deref();
            if !host && !ours {
                continue;
            }
            if session.local || session.safe {
                // No watch: the host's socket events change nothing (R37).
                continue;
            }
            if kind == "view.subscribed" {
                if session.acked {
                    continue;
                }
                session.acked = true;
                session.rewatch_delay = READMIT_BACKOFF_MS;
                // A drawn app view that is uncertain reads behind its new watch, as a first one does.
                let uncertain = session.drawn() && session.readmit.bound.is_some();
                let waits = matches!(session.phase, Phase::Watching | Phase::Error);
                if !session.setup && (waits || uncertain) {
                    self.read_render(index);
                }
                continue;
            }
            if kind == "view.denied" {
                self.halt(index, !host);
                self.sessions[index].generation += 1;
                self.closed(index, Phase::NotFound);
                continue;
            }
            if !host && kind == "view.unavailable" {
                // The server cannot watch the view now: ask again after the backoff, never at
                // once. A drawn view keeps its tree meanwhile (an app view within the bound), and
                // so does a setup view still reading, which paints on its read alone (kn-dev spec
                // p2/41 R28).
                if session.setup {
                    session.subscription = None;
                } else if session.drawn() {
                    session.subscription = None;
                    self.withdraw_render(index);
                    self.bound(index);
                } else {
                    self.halt(index, true);
                    let session = &mut self.sessions[index];
                    session.generation += 1;
                    session.phase = Phase::Watching;
                }
                self.rewatch(index);
                continue;
            }
            // A lost socket or token, a changed definition and a replica's lost proof say nothing
            // about this caller's access: the drawn tree stays while a fresh admission decides
            // (R40). `access` and every other reason unmount first.
            let uncertain = host
                || (kind == "view.invalidated"
                    && matches!(str_of(frame, "reason"), Some("refresh" | "resync")));
            if uncertain && session.drawn() {
                self.readmit(index, host);
                continue;
            }
            if host || matches!(kind, "view.invalidated" | "resync") {
                self.halt(index, !host);
                self.sessions[index].generation += 1;
                self.admit(index);
            }
        }
    }

    /// An address change the core did not cause (kn-dev spec p8/34 R3): the session takes the
    /// query and each of its lists reads its URL state again.
    fn route_query(&mut self, input: &Value) {
        let target = str_of(input, "session").unwrap_or_default();
        let Some(index) = self.sessions.iter().position(|s| s.id() == target) else {
            return;
        };
        let Some(query) = input.get("query").and_then(Value::as_object) else {
            return;
        };
        let shared = Shared {
            catalog: &self.catalog,
            manifest: &self.manifest,
            context: &self.context,
            time_zone: &self.time_zone,
            week_start: self.week_start,
            now: &self.now,
            locale: &*self.locale,
            cells: &self.cells,
        };
        let session = &mut self.sessions[index];
        session.query = query.clone();
        let Some(controller) = session.controller.as_mut() else {
            return;
        };
        controller.query = query.clone();
        let held = controller.held();
        let env = shared.env_for(&held);
        controller.address_changed(&mut self.io, &env);
        if controller.report.is_some() {
            crate::models::report_page::take_address(controller, &mut self.io, &env);
        }
        for (node, props) in controller.list_nodes() {
            crate::models::record_list_views::route_changed(
                controller,
                &mut self.io,
                &env,
                &node,
                &props,
            );
        }
    }

    fn event(&mut self, input: &Value) {
        let target = str_of(input, "session").unwrap_or_default();
        let Some(index) = self.sessions.iter().position(|s| s.id() == target) else {
            return;
        };
        // A view that could not be drawn (`VIEW_UNAVAILABLE`) is opened again by its Retry, under a
        // fresh watch (kn-dev spec p2/41 → Socket down or watch unavailable).
        let session = &self.sessions[index];
        if str_of(input, "node") == Some(ROOT)
            && str_of(input, "name") == Some("$retry")
            && input["payload"].get("source").is_none()
            && session.phase == Phase::Error
            && session.retryable()
            && str_of(input, "generation") == Some(session.generation.to_string().as_str())
        {
            self.reopen(index);
            return;
        }
        let shared = Shared {
            catalog: &self.catalog,
            manifest: &self.manifest,
            context: &self.context,
            time_zone: &self.time_zone,
            week_start: self.week_start,
            now: &self.now,
            locale: &*self.locale,
            cells: &self.cells,
        };
        let io = &mut self.io;
        let session = &mut self.sessions[index];
        if str_of(input, "generation") != Some(session.generation.to_string().as_str()) {
            return;
        }
        let Some(controller) = session.controller.as_mut() else {
            return;
        };
        let held = controller.held();
        let env = shared.env_for(&held);
        let id = str_of(input, "node").unwrap_or_default();
        let name = str_of(input, "name").unwrap_or_default();
        let payload = input.get("payload").cloned().unwrap_or_else(empty_object);
        if id == ROOT {
            if let (true, Some(source)) = (name == "$retry", str_of(&payload, "source")) {
                controller.retry_source(io, source);
            }
            return;
        }
        // Borrowed: the node carries its whole model, such as a table's every row.
        let Some(shaped) = session
            .tree
            .as_ref()
            .and_then(|tree| find_node(&tree["root"], id))
        else {
            return;
        };
        let Some(definition) = controller.node(id).cloned() else {
            return;
        };
        match name {
            "$retry" => {
                if str_of(shaped, "status") == Some("error") {
                    for source in controller.sources_of(&definition) {
                        controller.retry_source(io, &source);
                    }
                } else if shaped.get("failure").is_some() {
                    controller.retry_action(io, &env, id);
                } else if shaped["model"]["search"]["status"] == "error" {
                    let key = str_of(&definition, "type").unwrap_or_default().to_owned();
                    let props = shaped["props"].as_object().cloned().unwrap_or_default();
                    crate::models::blocks::event(
                        controller,
                        io,
                        &env,
                        id,
                        &key,
                        &props,
                        "retrySearch",
                        &Value::Null,
                    );
                } else if crate::models::blocks::restarts(
                    str_of(&definition, "type").unwrap_or_default(),
                ) && (shaped["model"]["data"] == "error"
                    || shaped["model"]["status"] == "error")
                {
                    let key = str_of(&definition, "type").unwrap_or_default().to_owned();
                    controller.restart_block(io, &env, id, &key);
                } else if shaped["model"]["data"] == "error" {
                    // A block's own source failed (R25): its retry reads that source again.
                    let key = str_of(&definition, "type").unwrap_or_default();
                    let names = env
                        .catalog
                        .get(key)
                        .map(|entry| source_refs(&definition, entry, controller.source_map()))
                        .unwrap_or_default();
                    for source in names {
                        controller.retry_source(io, &source);
                    }
                }
                return;
            }
            // Kn-dev spec p11/02 R36: a block of a report that took too long.
            "$background" => {
                if shaped["report"]["stopped"]["action"].is_string() {
                    crate::models::report_page::background(controller, io, &env);
                }
                return;
            }
            "$dismiss" => return controller.dismiss_failure(io, id),
            "$close" => return controller.user_close(io, &env, id),
            _ => {}
        }
        if str_of(shaped, "status") != Some("ready")
            || str_of(&definition, "kind") != Some("component")
        {
            return;
        }
        let key = str_of(&definition, "type").unwrap_or_default();
        // An event the core raises itself is never a renderer's (kn-dev spec p8/16 R21, p2/46
        // R29): dropped, as an event the node does not wire.
        if crate::models::blocks::core_raised(key, name) {
            return;
        }
        if name == "change" && STATE_INPUTS.contains(&key) {
            if let (Some(state), Some(value)) = (
                shaped["props"].get("state").and_then(Value::as_str),
                payload.get("value"),
            ) {
                // "No choice" on an entry that refuses null is the empty string (today's web).
                if !controller.write_state(io, state, value.clone())
                    && key == "kn.choice-input"
                    && value.is_null()
                {
                    controller.write_state(io, state, Value::from(""));
                }
            }
            return;
        }
        if key == "kn.html-document"
            && let Some(props) = shaped["props"].as_object()
            && crate::models::html_document::html_document_event(controller, io, id, props, name)
        {
            return;
        }
        if key == "kn.date-range-input"
            && let Some(props) = shaped["props"].as_object()
            && crate::models::date_range::date_range_event(
                controller, io, &env, id, props, name, &payload,
            )
        {
            return;
        }
        if crate::models::blocks::has_reads(key)
            && let Some(props) = shaped["props"].as_object()
            && crate::models::blocks::event(
                controller,
                io,
                &env,
                id,
                key,
                &crate::models::record_detail::with_page_fallbacks(
                    &env,
                    controller.area,
                    key,
                    props,
                ),
                name,
                &payload,
            )
        {
            return;
        }
        if name == "selectRow" && matches!(key, "kn.data-table" | "kn.interval-tree") {
            // Only a key of a row the core projected is written (R29: row events name it by key).
            let chosen = shaped["model"]["rows"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|row| row.get("key").filter(|key| key.is_string()))
                .find(|key| payload.get("key") == Some(*key));
            if let (Some(state), Some(chosen)) = (
                shaped["props"].get("select").and_then(Value::as_str),
                chosen,
            ) {
                controller.write_state(io, state, chosen.clone());
            }
            return;
        }
        if name == "select" && key == "kn.chart" {
            // A drill-through (p2/43 R20): the chosen x value's raw key goes to `selectState`, or
            // null for the empty key or the key already chosen; then the wired actions run. Only
            // a key the model lists is taken.
            let Some(chosen) = shaped["model"]["xValues"]
                .as_array()
                .into_iter()
                .flatten()
                .find(|x| payload.get("key").unwrap_or(&Value::Null) == &x["key"])
            else {
                return;
            };
            if let Some(state) = shaped["props"].get("selectState").and_then(Value::as_str) {
                let key = match &chosen["key"] {
                    Value::Null => None,
                    Value::String(text) => Some(text.clone()),
                    other => Some(text_of(Some(other))),
                };
                let value = match key {
                    Some(key)
                        if controller.state_value(state) != Some(&Value::from(key.as_str())) =>
                    {
                        Value::from(key)
                    }
                    _ => Value::Null,
                };
                controller.write_state(io, state, value);
            }
            if definition
                .get("events")
                .and_then(|events| events.get(name))
                .is_some()
            {
                controller.dispatch(io, &env, id, name);
            }
            return;
        }
        if name == "loadMore" {
            let names = env
                .catalog
                .get(key)
                .map(|entry| source_refs(&definition, entry, controller.source_map()))
                .unwrap_or_default();
            for source in names {
                controller.load_more(io, &env, &source);
            }
            return;
        }
        if definition
            .get("events")
            .and_then(|events| events.get(name))
            .is_some()
        {
            controller.dispatch(io, &env, id, name);
        }
    }

    /// Runs what the last input set going, until nothing moves: queued work, the holds of mounted
    /// nodes, and the first tree once every control source has answered or failed (R37).
    /// The settle loop, with a read-only session's refused writes answered locally in it (kn-dev
    /// spec p8/10 R14): a refused request never left the core, so its answer is the core's own.
    fn settle(&mut self) {
        for _ in 0..200 {
            self.settle_jobs();
            if self.drafts_ended() || self.embeds_sent() {
                continue;
            }
            let refused = std::mem::take(&mut self.io.refused);
            if refused.is_empty() {
                return;
            }
            for id in refused {
                self.answer(id, &crate::read_only::refusal());
            }
        }
    }

    fn settle_jobs(&mut self) {
        let shared = Shared {
            catalog: &self.catalog,
            manifest: &self.manifest,
            context: &self.context,
            time_zone: &self.time_zone,
            week_start: self.week_start,
            now: &self.now,
            locale: &*self.locale,
            cells: &self.cells,
        };
        let io = &mut self.io;
        for _ in 0..200 {
            while let Some(job) = io.jobs.pop_front() {
                match job {
                    Job::Reconcile { controller } => {
                        if let Some(controller) = controller_of(&mut self.sessions, controller) {
                            let held = controller.held();
                            let env = shared.env_for(&held);
                            controller.reconcile(io, &env);
                        }
                    }
                    Job::Resume {
                        controller,
                        run,
                        outcome,
                    } => {
                        if let Some(controller) = controller_of(&mut self.sessions, controller) {
                            let held = controller.held();
                            let env = shared.env_for(&held);
                            controller.resume(io, &env, run, outcome);
                        }
                    }
                    Job::ReadFailed {
                        controller,
                        serial,
                        module,
                    } => {
                        if let Some(controller) = controller_of(&mut self.sessions, controller) {
                            controller.read_failed(io, serial, module);
                        }
                    }
                    Job::PageFailed { controller, serial } => {
                        if let Some(controller) = controller_of(&mut self.sessions, controller) {
                            controller.page_failed(io, serial);
                        }
                    }
                }
            }
            let mut moved = false;
            for session in &mut self.sessions {
                let Some(controller) = session.controller.as_mut() else {
                    continue;
                };
                let held = controller.held();
                let env = shared.env_for(&held);
                let projection = project_holds(controller, &env, shared.renderer(), session.setup);
                let stale: Vec<String> = session
                    .holds
                    .iter()
                    .filter(|(id, names)| projection.holds.get(*id) != Some(*names))
                    .map(|(id, _)| id.clone())
                    .collect();
                for id in stale {
                    if let Some(names) = session.holds.remove(&id) {
                        controller.release(io, &names);
                        moved = true;
                    }
                }
                if controller.mount_blocks(io, &env, &projection.blocks) {
                    moved = true;
                }
                for (id, names) in projection.holds {
                    if let std::collections::btree_map::Entry::Vacant(e) = session.holds.entry(id) {
                        controller.hold(io, &names);
                        e.insert(names);
                        moved = true;
                    }
                }
                if !session.shown && controller.controls_settled() {
                    session.shown = true;
                    session.generation += 1;
                    moved = true;
                }
            }
            if !moved && io.jobs.is_empty() {
                return;
            }
        }
    }
}

fn tree_of(session: &Session, shared: &Shared<'_>) -> Value {
    let view = match (&session.admitted, session.shown) {
        (Some(admitted), true) => object([
            ("name", Value::from(admitted.name.as_str())),
            ("contentHash", Value::from(admitted.content_hash.as_str())),
        ]),
        _ => object([("name", Value::Null), ("contentHash", Value::Null)]),
    };
    let root = |status: &str, children: Vec<Value>, control_errors: Vec<Value>| {
        object([
            ("id", Value::from(ROOT)),
            ("kind", Value::from("root")),
            ("status", Value::from(status)),
            ("slots", object([("children", Value::Array(children))])),
            (
                "model",
                object([("controlErrors", Value::Array(control_errors))]),
            ),
            ("testId", Value::from("view-runtime")),
        ])
    };
    let root = match (session.phase, &session.controller) {
        (Phase::NotFound | Phase::Error, _) => {
            let mut root = root("error", Vec::new(), Vec::new());
            let code = if session.phase == Phase::NotFound {
                "VIEW_NOT_FOUND"
            } else {
                "VIEW_UNAVAILABLE"
            };
            if let Some(map) = root.as_object_mut() {
                map.insert(
                    "error".to_owned(),
                    object([
                        ("code", Value::from(code)),
                        // A read that failed may answer next time; a local target's refusal is its own.
                        (
                            "retryable",
                            Value::Bool(session.phase == Phase::Error && session.retryable()),
                        ),
                    ]),
                );
            }
            root
        }
        (_, Some(controller)) if session.shown => {
            let held = controller.held();
            let env = shared.env_for(&held);
            let projection = project(controller, &env, shared.renderer(), session.setup);
            let errors = controller
                .failed_controls()
                .into_iter()
                .map(Value::String)
                .collect();
            root("ready", projection.children, errors)
        }
        _ => root("pending", Vec::new(), Vec::new()),
    };
    object([
        ("contractVersion", Value::from(1)),
        ("session", Value::from(session.id())),
        ("generation", Value::from(session.generation.to_string())),
        ("view", view),
        ("root", root),
    ])
}

fn find_node<'a>(node: &'a Value, id: &str) -> Option<&'a Value> {
    if str_of(node, "id") == Some(id) {
        return Some(node);
    }
    members(node.get("slots"))
        .flat_map(|(_, children)| children.as_array().into_iter().flatten())
        .find_map(|child| find_node(child, id))
}

fn reply_of(result: &Value) -> Reply {
    if let Some(failure) = str_of(result, "failure") {
        return Reply::Failed(match failure {
            "cancelled" => Failure::Cancelled,
            "timeout" => Failure::Timeout,
            _ => Failure::Network,
        });
    }
    Reply::Answer {
        status: as_f64(result.get("status").unwrap_or(&Value::Null))
            .map_or(0, |status| status as u64),
        headers: result
            .get("headers")
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default(),
        body: result.get("body").cloned(),
    }
}

struct AdmittedView {
    content_hash: String,
    definition: Value,
    limits: Limits,
    /// The render's area is `portal` (kn-dev spec p5/10 C16).
    portal: bool,
}

const MAX_COUNTER: &str = "9223372036854775807";

fn counter(value: Option<&Value>, zero: bool) -> bool {
    let Some(text) = value.and_then(Value::as_str) else {
        return false;
    };
    let digits = text.len() <= 19 && !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit());
    let form = if text == "0" {
        zero
    } else {
        !text.starts_with('0')
    };
    digits && form && (text.len() < MAX_COUNTER.len() || text <= MAX_COUNTER)
}

/// The checked render document's parts (`viewRenderProblems`): its envelope, its stamp, its
/// limits, then the definition against the structure checks and those limits.
fn admitted_view(document: &Value, name: &str, served: &ServedCatalog) -> Option<AdmittedView> {
    let data = document.get("data").filter(|data| data.is_object())?;
    let attributes = data.get("attributes").filter(|a| a.is_object())?;
    let meta = data.get("meta").filter(|m| m.is_object())?;
    if str_of(data, "type") != Some("view-renders") || str_of(data, "id") != Some(name) {
        return None;
    }
    if attributes.get("contractVersion").and_then(Value::as_f64) != Some(1.0) {
        return None;
    }
    let hash = str_of(attributes, "contentHash")?;
    let area = str_of(attributes, "area");
    let hash_ok = hash.len() == 64
        && hash
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b));
    let stamp = meta.get("viewStamp").filter(|s| s.is_object())?;
    let stamp_ok = counter(stamp.get("authzRevision"), true)
        && counter(stamp.get("catalogGeneration"), false)
        && counter(stamp.get("limitGeneration"), false)
        && counter(stamp.get("globalGeneration"), false)
        && stamp.get("subjectId").is_some_and(Value::is_string)
        && stamp.get("tenantId").is_some_and(Value::is_string);
    // Kn-dev spec p5/10 C16: a `PORTAL` caller renders `portal` views, admitted as such.
    if !matches!(area, Some("app" | "setup" | "portal")) || !hash_ok || !stamp_ok {
        return None;
    }
    let limits = limits_of(meta.get("effectiveLimits")?)?;
    let definition = attributes.get("definition").cloned().unwrap_or(Value::Null);
    if !refusals(
        &definition,
        area.unwrap_or_default(),
        served,
        &limits,
        false,
    )
    .is_empty()
    {
        return None;
    }
    Some(AdmittedView {
        content_hash: hash.to_owned(),
        definition,
        limits,
        portal: area == Some("portal"),
    })
}

#[cfg(test)]
mod manifest_tests {
    use serde_json::json;

    use super::UiCore;

    /// Kn-dev spec p5/10 C16: a `PORTAL` caller's view is a render of area `portal`; it is
    /// admitted as one and drawn, never refused as `VIEW_UNAVAILABLE`.
    #[test]
    fn a_portal_render_is_admitted_and_drawn() {
        let catalog = json!([{"bundle": null, "events": [], "key": "kn.page-header",
            "props": {"additionalProperties": false, "properties": {"title": {"type": "string", "x-kn-bindable": true}}, "required": ["title"], "type": "object"},
            "renderers": ["web"], "slots": [], "surface": "runtime", "version": "1.1.0", "a11y": {"pattern": "heading"}}]);
        let context = json!({"now": "2026-03-31T12:00:00Z", "timeZone": "UTC", "locale": "x-fixture", "renderer": "web", "slug": "acme"});
        let mut core = UiCore::new(&catalog, json!({}), context);
        core.handle(
            &json!({"kind": "open", "target": {"view": "acme.portal"}}),
            None,
        );
        let out = core.handle(
            &json!({"kind": "realtime", "frame": {"type": "view.subscribed", "subscriptionId": "00000000-0000-4000-8000-000000000001",
                "watchGeneration": "0190a0c0-0000-7000-8000-0000000000aa", "sequence": "1"}}),
            None,
        );
        let read = out
            .effects
            .iter()
            .find(|effect| effect["kind"] == "http")
            .expect("the render read");
        assert_eq!(read["path"], "/api/ui-views/acme.portal/render");
        let render = json!({"jsonapi": {"version": "1.1"}, "data": {"type": "view-renders", "id": "acme.portal",
            "attributes": {"contractVersion": 1, "viewVersion": 1, "area": "portal",
                "contentHash": "2e5940d5f03b452625d35408d133adc544e92a39d6f692247c2a91213ba632b0",
                "definition": {"schemaVersion": 1, "state": {}, "sources": {}, "actions": {}, "nodes": [{"kind": "component", "id": "title",
                    "type": "kn.page-header", "componentVersion": "1.1.0", "props": {"title": "Portal"}, "slots": {}, "events": {}}]}},
            "meta": {"viewStamp": {"authzRevision": "1", "catalogGeneration": "1", "limitGeneration": "1", "globalGeneration": "1",
                    "subjectId": "0190a0c0-0000-7000-8000-000000000001", "tenantId": "0190a0c0-0000-7000-8000-000000000002"},
                "effectiveLimits": {"maxBytes": 262144, "maxNodes": 500, "maxDepth": 32, "maxSources": 12, "maxActions": 64,
                    "maxSourceConcurrency": 4, "maxSourcePageSize": 200, "maxBindingSegments": 16, "sourceTimeoutMs": 5000, "maxActionsPerEvent": 8}}}});
        core.handle(
            &json!({"kind": "answer", "id": read["id"], "result": {"status": 200, "body": render}}),
            None,
        );
        let tree = core.tree("s1").expect("the session's tree");
        assert_eq!(tree["root"]["status"], "ready", "{tree}");
        assert_eq!(tree["view"]["name"], "acme.portal");
        let controller = core.sessions[0].controller.as_ref().expect("mounted");
        assert_eq!(controller.area, "portal");
    }

    #[test]
    fn a_served_manifest_is_flattened_and_its_routes_match() {
        let context = json!({"now": "2026-03-31T12:00:00Z", "timeZone": "UTC", "locale": "x-fixture", "renderer": "web", "slug": "acme"});
        let mut core = UiCore::new(&json!([]), json!({"messages": {"a": "A"}}), context);
        let id = "019a3d6e-1111-7c3a-9b1e-4d2f8a6c0101";
        let document = json!({"jsonapi": {"version": "1.1"}, "data": {"type": "ui-manifests", "id": "019a3d6e-1111-7c3a-9b1e-4d2f8a6c0001",
            "attributes": {"version": "2", "home": "core.app"},
            "relationships": {"routes": {"data": [{"type": "ui-routes", "id": id}, {"type": "ui-routes", "id": "missing"}]}, "theme": {"data": null}}},
            "included": [{"type": "ui-routes", "id": id, "attributes": {"name": "core.app.items", "path": "/items/:id"}}]});
        core.handle(&json!({"kind": "manifest", "document": document}), None);
        assert_eq!(
            core.match_route("/acme/items/r1"),
            json!({"route": "core.app.items", "params": {"id": "r1"}})
        );
        assert_eq!(core.match_route("/acme/other"), json!({"notFound": true}));
        assert_eq!(core.theme()["tokens"], serde_json::Value::Null);
    }

    /// The constructor takes the served document too (R36): its attributes are read, so a
    /// safe-mode view's tick is the manifest's `ui.manifest.recheck-seconds`.
    #[test]
    fn the_constructor_flattens_a_served_manifest() {
        let context = json!({"now": "2026-03-31T12:00:00Z", "timeZone": "UTC", "locale": "x-fixture", "renderer": "web", "slug": "acme", "safeMode": true});
        let document = json!({"jsonapi": {"version": "1.1"}, "data": {"type": "ui-manifests", "id": "019a3d6e-1111-7c3a-9b1e-4d2f8a6c0001",
            "attributes": {"version": "2", "settings": {"ui.manifest.recheck-seconds": 45}}}});
        let mut core = UiCore::new(&json!([]), document, context);
        assert_eq!(core.recheck_ms(), 45_000);
        let out = core.handle(
            &json!({"kind": "open", "target": {"view": "acme.page"}}),
            None,
        );
        assert_eq!(out.effects[0]["path"], "/api/ui/safe/views/acme.page");
        let flat = UiCore::new(
            &json!([]),
            json!({"settings": {"ui.manifest.recheck-seconds": 20}}),
            json!({}),
        );
        assert_eq!(flat.recheck_ms(), 20_000);
        core.handle(&json!({"kind": "messages", "messages": {"a": "A"}}), None);
        assert_eq!(core.manifest["messages"], json!({"a": "A"}));
    }

    /// A record page's read is a `GET`, so a read-only or preview session reads it too (kn-dev
    /// spec ops/ui-ledger R23, p8/10 R14); a definition the core cannot build a page from (no
    /// catalog) is the retryable `VIEW_UNAVAILABLE`, and the name is the web's.
    #[test]
    fn a_record_page_reads_in_a_read_only_preview_session() {
        let context = json!({"now": "2026-03-31T12:00:00Z", "timeZone": "UTC", "locale": "x-fixture", "renderer": "web", "slug": "acme"});
        let mut core = UiCore::new(&json!([]), json!({}), context);
        let out = core.handle(
            &json!({"kind": "open", "readOnly": true, "preview": true, "target": {"recordPage": {"collection": "a b"}, "params": {"collection": "a b", "id": "r1"}}}),
            None,
        );
        assert_eq!(out.effects[0]["method"], "GET");
        assert_eq!(out.effects[0]["path"], "/api/collection-definitions/a%20b");
        assert_eq!(core.sessions[0].view, "default.record.a b");
        let definition = json!({"data": {"type": "collection-definitions", "id": "a b", "attributes": {"name": "a b", "fields": []}}});
        core.handle(
            &json!({"kind": "answer", "id": "e1", "result": {"status": 200, "body": definition}}),
            None,
        );
        assert_eq!(
            core.tree("s1").map(|tree| tree["root"]["error"].clone()),
            Some(json!({"code": "VIEW_UNAVAILABLE", "retryable": true}))
        );
    }
}

#[cfg(test)]
mod draft_tests;
