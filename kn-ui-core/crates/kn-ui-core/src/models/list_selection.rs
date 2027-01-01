//! A `kn.record-list`'s selection, its bulk bar and its Export (kn-dev spec p8/26 R1–R7, R9–R11,
//! R18, R26, R30): what a list does with many rows, once, in the core, for every renderer.
//!
//! - **Selection** (R1–R5): `selectable` on the list draws a leading column in table mode when
//!   there is something to do with it (a selection action the caller may press, or Export). The
//!   selection is a node-local entry, `ids` (at most `list.selection.max`) or `filter` (all N
//!   matching rows, held as the list's own query string). It survives paging, sorting and column
//!   changes and is cleared when the list's query changes ([`on_read`]: the filters, the search,
//!   the view or the group), by a successful action and by Clear. It is never in the address.
//! - **The bar and the run** (R9–R11, R18): the actions are the manifest's `scope: selection` rows
//!   ([`record_actions::selection_actions`]). A press opens one confirmation, a confirm sends one
//!   `POST /api/bulk-jobs` naming the action and the source, and the job is followed (realtime of
//!   `bulk-jobs`, and a poll as a backstop) until it ends: progress, Cancel, the failed rows by
//!   title with the code's message, Download results, Retry failed. A job over more than
//!   [`CHECK_FIRST_ABOVE`] rows offers **Check first** (`dryRun`).
//! - **Export** (R26): `files.save` of `GET /api/{collection}/_export` built from the list's own
//!   query and columns; the host saves the file, no byte enters the core.
//! - **Read-only and preview sessions** (R30): no column and no bar; Export and a press report
//!   the effect `inert` and send nothing.
//!
//! Kept per node (`Controller::local`): `sel`, `selNotice`, `selQuery`, `bulk`.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{Map, Value};

use crate::controller::{Controller, Env, JSON_API, encode_component};
use crate::display::message;
use crate::egress::{Request, SaveRequest};
use crate::fields::{chip_title, field_label, field_named, object_permission};
use crate::io::{Io, REQUEST_TIMEOUT_MS, Reply};
use crate::json::{object, str_of};
use crate::models::entry_form;
use crate::models::record_actions::{self, SelectionAction};
use crate::models::record_list::{
    self, collection_of, error_of, limit_of, phase, records_of, views_on,
};
use crate::models::{record_list_views, report_page};
use crate::report_from_list::report_from_list;

/// The events this module takes.
const EVENTS: [&str; 16] = [
    "select",
    "selectRange",
    "selectPage",
    "selectAllMatching",
    "clearSelection",
    "barAction",
    "confirmBulk",
    "cancelBulk",
    "cancelJob",
    "retryFailed",
    "dismissJob",
    "moreFailures",
    "downloadResults",
    "runForReal",
    "export",
    "report",
];

/// The job's create, read, cancel, results and title reads, and its poll timer: the list's block
/// steps.
const CREATE: &str = "bulk";
const JOB: &str = "jobRead";
const CANCEL: &str = "jobCancel";
const POLL: &str = "jobPoll";
const FAILS: &str = "jobFails";
const TITLES: &str = "jobTitles";
const SAVE: &str = "save";
const STEPS: [&str; 7] = [CREATE, JOB, CANCEL, POLL, FAILS, TITLES, SAVE];

/// The collection a job's realtime event is on (kn-dev spec p6/09 C9, C17).
const JOBS: &str = "bulk-jobs";
/// `list.selection.max` as the manifest does not list it: `bulk.max-rows`' seeded default.
const FALLBACK_MAX: u64 = 10_000;
/// R18: a job over this many rows offers a dry run first (a proposal of the spec).
const CHECK_FIRST_ABOVE: u64 = 25;
/// R9: the bar shows this many actions as buttons, the rest in a menu.
const BUTTONS: usize = 3;
/// R9: the confirmation names the first three records.
const NAMED: usize = 3;
/// How often a running job is read when no realtime event came.
const POLL_MS: u64 = 3_000;
/// The results route's page size, and how many pages are read at most.
const FAIL_PAGE: u64 = 100;
const FAIL_PAGES: u64 = 100;
/// The failed rows shown, and each "Show more".
const SHOWN: u64 = 20;
/// R26: `query.filter.in-max-values`, which bounds "Selected rows".
const IN_MAX: u64 = 200;

/// The count as the unsigned the model uses.
fn count_of(len: usize) -> u64 {
    u64::try_from(len).unwrap_or(u64::MAX)
}

pub(crate) fn owns_step(step: &str) -> bool {
    STEPS.contains(&step)
}

// ---- the selection's state ----

/// The selection: chosen ids, or every row matching the list's query.
#[derive(Clone, Default)]
struct Sel {
    /// `filter` mode: `total` rows matching `query`.
    filter: bool,
    ids: Vec<String>,
    /// The title of each chosen id as the list showed it.
    titles: BTreeMap<String, String>,
    total: u64,
    query: String,
}

impl Sel {
    fn count(&self) -> u64 {
        if self.filter {
            self.total
        } else {
            count_of(self.ids.len())
        }
    }

    fn holds(&self, id: &str) -> bool {
        self.filter || self.ids.iter().any(|each| each == id)
    }

    fn to_value(&self) -> Value {
        if self.count() == 0 {
            return Value::Null;
        }
        let titles: Map<String, Value> = self
            .titles
            .iter()
            .map(|(id, title)| (id.clone(), Value::from(title.as_str())))
            .collect();
        object([
            ("filter", Value::Bool(self.filter)),
            (
                "ids",
                Value::Array(self.ids.iter().map(|id| Value::from(id.as_str())).collect()),
            ),
            ("titles", Value::Object(titles)),
            ("total", Value::from(self.total)),
            ("query", Value::from(self.query.as_str())),
        ])
    }

    fn from_value(value: &Value) -> Self {
        Self {
            filter: value["filter"] == Value::Bool(true),
            ids: value["ids"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect(),
            titles: value["titles"]
                .as_object()
                .into_iter()
                .flatten()
                .filter_map(|(id, title)| Some((id.clone(), title.as_str()?.to_owned())))
                .collect(),
            total: value["total"].as_u64().unwrap_or(0),
            query: str_of(value, "query").unwrap_or_default().to_owned(),
        }
    }
}

fn load(controller: &Controller, node: &str) -> Sel {
    controller
        .local(node, "sel")
        .filter(|value| value.is_object())
        .map(Sel::from_value)
        .unwrap_or_default()
}

fn store(controller: &mut Controller, io: &mut Io, node: &str, sel: &Sel) {
    controller.set_local(io, node, "sel", sel.to_value());
}

fn notice_set(controller: &mut Controller, io: &mut Io, node: &str, notice: Option<(u64, u64)>) {
    controller.set_local(
        io,
        node,
        "selNotice",
        notice.map_or(Value::Null, |(count, limit)| {
            object([("count", Value::from(count)), ("limit", Value::from(limit))])
        }),
    );
}

/// The bulk state (confirmation or job), if any.
fn bulk_of(controller: &Controller, node: &str) -> Option<Map<String, Value>> {
    controller
        .local(node, "bulk")
        .and_then(Value::as_object)
        .cloned()
}

fn set_bulk(
    controller: &mut Controller,
    io: &mut Io,
    node: &str,
    bulk: Option<Map<String, Value>>,
) {
    controller.set_local(io, node, "bulk", bulk.map_or(Value::Null, Value::Object));
}

fn max_of(env: &Env<'_>) -> u64 {
    env.setting("list.selection.max")
        .and_then(Value::as_u64)
        .filter(|max| *max > 0)
        .unwrap_or(FALLBACK_MAX)
}

fn in_max(env: &Env<'_>) -> u64 {
    env.setting("query.filter.in-max-values")
        .and_then(Value::as_u64)
        .filter(|max| *max > 0)
        .unwrap_or(IN_MAX)
}

/// The rows on the page: `(id, title)` in order.
fn page_rows(controller: &Controller, node: &str, schema: &Value) -> Vec<(String, String)> {
    records_of(controller, node)
        .iter()
        .filter_map(|record| {
            Some((
                str_of(record, "id")?.to_owned(),
                chip_title(record, Some(schema)),
            ))
        })
        .collect()
}

/// `meta.page.total` of the page read, the N of "Select all N".
fn total_of(controller: &Controller, node: &str) -> Option<u64> {
    let meta = &controller.local(node, "list")?["meta"];
    meta["page"]["total"]
        .as_u64()
        .or_else(|| meta["totalCount"].as_u64())
}

fn query_string(pairs: &[(String, String)]) -> String {
    pairs
        .iter()
        .map(|(name, value)| format!("{}={}", encode_component(name), encode_component(value)))
        .collect::<Vec<_>>()
        .join("&")
}

fn pairs_of(value: &Value) -> Vec<(String, String)> {
    value
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|pair| Some((pair[0].as_str()?.to_owned(), pair[1].as_str()?.to_owned())))
        .collect()
}

// ---- the list's own query (R2) ----

/// What the list read now: the filters as sent (search, fixed and the view's, tokens bound), its
/// sort and columns, and a signature of everything a selection depends on.
pub(crate) struct ListQuery {
    /// Changes when the filters, the search, the view or the group changes; a page, a sort or a
    /// column change leaves it.
    pub(crate) signature: String,
    pub(crate) filters: Vec<(String, String)>,
    pub(crate) sort: Option<String>,
    pub(crate) columns: Vec<String>,
}

/// The list read: keep its query for the selection's source and Export, and clear the selection
/// when it is no longer the list the rows were chosen in (R2).
pub(crate) fn on_read(controller: &mut Controller, io: &mut Io, node: &str, query: &ListQuery) {
    let before = controller
        .local(node, "selQuery")
        .and_then(|kept| str_of(kept, "signature"))
        .map(str::to_owned);
    let pairs = |pairs: &[(String, String)]| {
        Value::Array(
            pairs
                .iter()
                .map(|(name, value)| {
                    Value::Array(vec![
                        Value::from(name.as_str()),
                        Value::from(value.as_str()),
                    ])
                })
                .collect(),
        )
    };
    controller.set_local(
        io,
        node,
        "selQuery",
        object([
            ("signature", Value::from(query.signature.as_str())),
            ("filters", pairs(&query.filters)),
            (
                "sort",
                query.sort.as_deref().map_or(Value::Null, Value::from),
            ),
            (
                "columns",
                Value::Array(
                    query
                        .columns
                        .iter()
                        .map(|name| Value::from(name.as_str()))
                        .collect(),
                ),
            ),
        ]),
    );
    if before.is_some_and(|before| before != query.signature) {
        clear(controller, io, node);
    }
}

/// Empties the selection, its notice and an open confirmation. A job in flight stays.
fn clear(controller: &mut Controller, io: &mut Io, node: &str) {
    store(controller, io, node, &Sel::default());
    notice_set(controller, io, node, None);
    if bulk_of(controller, node)
        .is_some_and(|bulk| str_of(&Value::Object(bulk), "phase") == Some("confirm"))
    {
        set_bulk(controller, io, node, None);
    }
}

// ---- gates ----

/// Whether `selectable` draws a column: set on the list, a session that writes, and something to
/// do with a selection (R1).
fn drawn(
    controller: &Controller,
    env: &Env<'_>,
    props: &Map<String, Value>,
    collection: &str,
) -> bool {
    props.get("selectable") == Some(&Value::Bool(true))
        && !env.read_only
        && (!record_actions::selection_actions(controller, env, collection).is_empty()
            || may_export(env, collection))
}

/// R21: the caller holds `EXPORT_RECORDS` and may read the collection.
fn may_export(env: &Env<'_>, collection: &str) -> bool {
    entry_form::holds(env, "EXPORT_RECORDS") && object_permission(env, collection).read
}

/// Starts the reads the bar waits on: the launchable flows of a selection `flow` action.
pub(crate) fn start(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    props: &Map<String, Value>,
) {
    let Some(collection) = collection_of(props) else {
        return;
    };
    if props.get("selectable") == Some(&Value::Bool(true))
        && !env.read_only
        && record_actions::selection_launches(env, collection)
    {
        let _ = controller.launchable_flows(io, node);
    }
}

// ---- events ----

/// An event of the selection, the bar or Export; `false` for any other.
pub(crate) fn event(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    props: &Map<String, Value>,
    name: &str,
    payload: &Value,
) -> bool {
    if !EVENTS.contains(&name) {
        return false;
    }
    if phase(controller, node) != "ready" {
        return true;
    }
    let Some(collection) = collection_of(props).map(str::to_owned) else {
        return true;
    };
    match name {
        "export" => export(controller, io, env, node, props, &collection, payload),
        "report" => report(controller, io, env, node, props, &collection),
        "select" | "selectRange" | "selectPage" | "selectAllMatching" | "clearSelection" => {
            selection_event(controller, io, env, node, props, &collection, name, payload);
        }
        _ => bulk_event(controller, io, env, node, props, &collection, name, payload),
    }
    true
}

#[allow(clippy::too_many_arguments)]
fn selection_event(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    props: &Map<String, Value>,
    collection: &str,
    name: &str,
    payload: &Value,
) {
    // A confirmation or a job panel holds the selection as it is.
    if !drawn(controller, env, props, collection)
        || bulk_of(controller, node).is_some()
        || !crate::models::record_list::table_mode(controller, env, node, props)
    {
        return;
    }
    let Some(schema) = controller.schema_of(collection).cloned() else {
        return;
    };
    let rows = page_rows(controller, node, &schema);
    let max = max_of(env);
    let mut sel = load(controller, node);
    let mut refused: Option<(u64, u64)> = None;
    let key = |name: &str| payload.get(name).and_then(Value::as_str);
    // The page's rows as the filter selection holds them, one by one.
    let to_ids = |sel: &mut Sel| {
        if sel.filter {
            *sel = Sel {
                ids: rows.iter().map(|(id, _)| id.clone()).collect(),
                titles: rows.iter().cloned().collect(),
                ..Sel::default()
            };
        }
    };
    // Adds every row of `chosen` that is missing, or refuses all of them over the cap.
    let add = |sel: &mut Sel, chosen: &[(String, String)]| -> Option<(u64, u64)> {
        let missing: Vec<&(String, String)> =
            chosen.iter().filter(|(id, _)| !sel.holds(id)).collect();
        let after = sel.count() + count_of(missing.len());
        if after > max {
            return Some((after, max));
        }
        for (id, title) in missing {
            sel.ids.push(id.clone());
            sel.titles.insert(id.clone(), title.clone());
        }
        None
    };
    match name {
        "select" => {
            let Some(row) = key("key").and_then(|id| rows.iter().find(|(each, _)| each == id))
            else {
                return;
            };
            to_ids(&mut sel);
            if sel.holds(&row.0) {
                sel.ids.retain(|id| *id != row.0);
                sel.titles.remove(&row.0);
            } else {
                refused = add(&mut sel, std::slice::from_ref(row));
            }
        }
        "selectRange" => {
            let at = |id: Option<&str>| rows.iter().position(|(each, _)| Some(each.as_str()) == id);
            let (Some(from), Some(to)) = (at(key("from")), at(key("to"))) else {
                return;
            };
            to_ids(&mut sel);
            refused = add(&mut sel, &rows[from.min(to)..=from.max(to)]);
        }
        "selectPage" => {
            let all = !rows.is_empty() && rows.iter().all(|(id, _)| sel.holds(id));
            let on = payload.get("on").and_then(Value::as_bool).unwrap_or(!all);
            if on {
                if !sel.filter {
                    refused = add(&mut sel, &rows);
                }
            } else if sel.filter {
                sel = Sel::default();
            } else {
                sel.ids.retain(|id| !rows.iter().any(|(row, _)| row == id));
                sel.titles.retain(|id, _| sel.ids.contains(id));
            }
        }
        "selectAllMatching" => {
            let all = !rows.is_empty() && rows.iter().all(|(id, _)| sel.holds(id));
            let total = total_of(controller, node).unwrap_or(0);
            if sel.filter || !all || total <= count_of(rows.len()) {
                return;
            }
            if total > max {
                refused = Some((total, max));
            } else {
                let filters = controller
                    .local(node, "selQuery")
                    .map(|kept| pairs_of(&kept["filters"]))
                    .unwrap_or_default();
                sel = Sel {
                    filter: true,
                    total,
                    query: query_string(&filters),
                    titles: sel.titles,
                    ..Sel::default()
                };
            }
        }
        _ => sel = Sel::default(),
    }
    notice_set(controller, io, node, refused);
    if refused.is_none() {
        store(controller, io, node, &sel);
    }
}

#[allow(clippy::too_many_arguments)]
fn bulk_event(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    props: &Map<String, Value>,
    collection: &str,
    name: &str,
    payload: &Value,
) {
    if matches!(
        name,
        "barAction" | "runForReal" | "retryFailed" | "confirmBulk"
    ) && controller.record_action_inert(io)
    {
        return;
    }
    let bulk = bulk_of(controller, node);
    let phase_of = |bulk: &Option<Map<String, Value>>| {
        bulk.as_ref()
            .and_then(|bulk| bulk.get("phase"))
            .and_then(Value::as_str)
            .map(str::to_owned)
    };
    match (name, phase_of(&bulk).as_deref()) {
        ("barAction", None) => {
            let Some(key) = payload.get("key").and_then(Value::as_str) else {
                return;
            };
            open_confirm(controller, io, env, node, props, collection, key);
        }
        ("confirmBulk", Some("confirm")) => {
            let dry = payload.get("dryRun") == Some(&Value::Bool(true));
            send_create(controller, io, env, node, bulk.unwrap_or_default(), dry);
        }
        ("cancelBulk", Some("confirm")) => set_bulk(controller, io, node, None),
        ("cancelJob", Some("job")) => cancel_job(controller, io, node, bulk.unwrap_or_default()),
        ("dismissJob", Some("job")) => dismiss(controller, io, node, props),
        ("runForReal", Some("job")) => {
            let Some(bulk) = bulk.filter(|bulk| bulk["job"]["dryRun"] == Value::Bool(true)) else {
                return;
            };
            if job_final(&Value::Object(bulk.clone())) {
                send_create(controller, io, env, node, bulk, false);
            }
        }
        ("retryFailed", Some("job")) => {
            let Some(bulk) = bulk else {
                return;
            };
            let key = str_of(&Value::Object(bulk.clone()), "action")
                .unwrap_or_default()
                .to_owned();
            if job_final(&Value::Object(bulk.clone())) && bulk["job"]["dryRun"] != Value::Bool(true)
            {
                set_bulk(controller, io, node, None);
                hold_jobs(controller, io, node, props, false);
                open_confirm(controller, io, env, node, props, collection, &key);
            }
        }
        ("moreFailures", Some("job")) => {
            more_failures(controller, io, env, node, props, bulk.unwrap_or_default())
        }
        ("downloadResults", Some("job")) => {
            download_results(controller, io, env, node, bulk.unwrap_or_default())
        }
        _ => {}
    }
}

/// Opens the confirmation of the selection action `key` (R9): the count, the first three titles.
fn open_confirm(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    props: &Map<String, Value>,
    collection: &str,
    key: &str,
) {
    let sel = load(controller, node);
    let max = max_of(env);
    if !drawn(controller, env, props, collection)
        || !record_actions::selection_actions(controller, env, collection)
            .iter()
            .any(|action| action.name == key)
    {
        return;
    }
    if sel.count() == 0 {
        return;
    }
    // R4: refused in the bar, before any request.
    if sel.count() > max {
        notice_set(controller, io, node, Some((sel.count(), max)));
        return;
    }
    let schema = controller
        .schema_of(collection)
        .cloned()
        .unwrap_or(Value::Null);
    let titles: Vec<Value> = if sel.filter {
        page_rows(controller, node, &schema)
            .into_iter()
            .take(NAMED)
            .map(|(_, title)| Value::from(title))
            .collect()
    } else {
        sel.ids
            .iter()
            .take(NAMED)
            .map(|id| Value::from(sel.titles.get(id).cloned().unwrap_or_else(|| id.clone())))
            .collect()
    };
    set_bulk(
        controller,
        io,
        node,
        Some(Map::from_iter([
            ("phase".to_owned(), Value::from("confirm")),
            ("action".to_owned(), Value::from(key)),
            ("count".to_owned(), Value::from(sel.count())),
            ("titles".to_owned(), Value::Array(titles)),
            ("error".to_owned(), Value::Null),
        ])),
    );
}

/// The one `POST /api/bulk-jobs` of a confirmed run (R10).
fn send_create(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    mut bulk: Map<String, Value>,
    dry: bool,
) {
    let _ = env;
    let sel = load(controller, node);
    let key = str_of(&Value::Object(bulk.clone()), "action")
        .unwrap_or_default()
        .to_owned();
    if sel.count() == 0 || key.is_empty() {
        return;
    }
    let source = if sel.filter {
        object([("query", Value::from(sel.query.as_str()))])
    } else {
        object([(
            "ids",
            Value::Array(sel.ids.iter().map(|id| Value::from(id.as_str())).collect()),
        )])
    };
    let mut attributes = Map::from_iter([
        ("action".to_owned(), Value::from(key)),
        ("source".to_owned(), source),
    ]);
    if dry {
        attributes.insert("dryRun".to_owned(), Value::Bool(true));
    }
    let mut request = Request::post(
        "/api/bulk-jobs",
        object([(
            "data",
            object([
                ("type", Value::from("bulk-jobs")),
                ("attributes", Value::Object(attributes)),
            ]),
        )]),
        REQUEST_TIMEOUT_MS,
    );
    for header in ["Content-Type", "Accept"] {
        request.headers.insert(header.into(), Value::from(JSON_API));
    }
    bulk.insert("phase".to_owned(), Value::from("creating"));
    bulk.insert("dryRun".to_owned(), Value::Bool(dry));
    bulk.insert("requested".to_owned(), Value::from(sel.count()));
    bulk.insert("error".to_owned(), Value::Null);
    bulk.insert("job".to_owned(), Value::Null);
    bulk.insert("failures".to_owned(), Value::Null);
    set_bulk(controller, io, node, Some(bulk.clone()));
    if !controller.block_http(io, node, CREATE, request) {
        bulk.insert("phase".to_owned(), Value::from("confirm"));
        bulk.insert(
            "error".to_owned(),
            object([("kind", Value::from("network"))]),
        );
        set_bulk(controller, io, node, Some(bulk));
    }
}

// ---- following the job ----

fn job_final(bulk: &Value) -> bool {
    matches!(
        bulk["job"]["status"].as_str(),
        Some("COMPLETED" | "FAILED" | "CANCELLED")
    )
}

/// The list holds `bulk-jobs` on the socket while a job runs (R11), and only its own collection
/// otherwise.
fn hold_jobs(
    controller: &mut Controller,
    io: &mut Io,
    node: &str,
    props: &Map<String, Value>,
    jobs: bool,
) {
    let Some(collection) = collection_of(props) else {
        return;
    };
    let mut held = BTreeSet::from([collection.to_owned()]);
    if jobs {
        held.insert(JOBS.to_owned());
    }
    controller.hold_collections(io, node, held);
}

fn job_path(bulk: &Map<String, Value>) -> Option<String> {
    let id = bulk.get("job")?.get("id")?.as_str()?;
    Some(format!("/api/bulk-jobs/{}", encode_component(id)))
}

fn read_job(controller: &mut Controller, io: &mut Io, node: &str, bulk: &Map<String, Value>) {
    let Some(path) = job_path(bulk) else {
        return;
    };
    controller.block_cancel(io, node, POLL);
    let request = Request::get(path, Vec::new(), REQUEST_TIMEOUT_MS);
    let _ = controller.block_http(io, node, JOB, request);
}

/// The job document's attributes into the bulk state; a job still running is followed.
fn apply_job(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    props: &Map<String, Value>,
    data: &Value,
) {
    let Some(mut bulk) = bulk_of(controller, node) else {
        return;
    };
    let attributes = &data["attributes"];
    let id = data
        .get("id")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .or_else(|| str_of(&bulk["job"], "id").map(str::to_owned));
    let Some(id) = id else {
        return;
    };
    let number = |name: &str| attributes.get(name).and_then(Value::as_u64).unwrap_or(0);
    let job = object([
        ("id", Value::from(id)),
        (
            "status",
            attributes
                .get("status")
                .cloned()
                .unwrap_or_else(|| Value::from("QUEUED")),
        ),
        (
            "errorCode",
            attributes.get("errorCode").cloned().unwrap_or(Value::Null),
        ),
        ("rowsTotal", Value::from(number("rowsTotal"))),
        ("rowsProcessed", Value::from(number("rowsProcessed"))),
        ("rowsSucceeded", Value::from(number("rowsSucceeded"))),
        ("rowsFailed", Value::from(number("rowsFailed"))),
        (
            "dryRun",
            Value::Bool(
                attributes.get("dryRun") == Some(&Value::Bool(true))
                    || bulk["dryRun"] == Value::Bool(true),
            ),
        ),
    ]);
    let was_final = job_final(&Value::Object(bulk.clone()));
    bulk.insert("phase".to_owned(), Value::from("job"));
    bulk.insert("job".to_owned(), job);
    bulk.insert("cancelling".to_owned(), Value::Bool(false));
    let now_final = job_final(&Value::Object(bulk.clone()));
    set_bulk(controller, io, node, Some(bulk.clone()));
    if !now_final {
        hold_jobs(controller, io, node, props, true);
        controller.block_timer(io, node, POLL, POLL_MS);
        return;
    }
    if was_final {
        return;
    }
    controller.block_cancel(io, node, POLL);
    hold_jobs(controller, io, node, props, false);
    finish(controller, io, env, node, props, bulk);
}

/// The job ended (R11): the list and what depends on it read again, and the failed rows are read
/// so they stay selected for a retry.
fn finish(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    _props: &Map<String, Value>,
    bulk: Map<String, Value>,
) {
    let value = Value::Object(bulk.clone());
    let dry = value["job"]["dryRun"] == Value::Bool(true);
    let failed = value["job"]["rowsFailed"].as_u64().unwrap_or(0);
    // The selected rows' titles outlive the selection: a row that is gone cannot be read for its own.
    let titles = load(controller, node).titles;
    if !dry {
        // The selection clears; the failed ids come back when their rows are read.
        store(controller, io, node, &Sel::default());
        notice_set(controller, io, node, None);
        controller.reread(io);
        controller.collection_changed(io, env, None, None);
    }
    if failed > 0 {
        let mut next = bulk;
        next.insert(
            "failures".to_owned(),
            object([
                ("status", Value::from("loading")),
                ("rows", Value::Array(Vec::new())),
                ("shown", Value::from(SHOWN)),
                (
                    "titles",
                    Value::Object(
                        titles
                            .into_iter()
                            .map(|(id, title)| (id, Value::from(title)))
                            .collect(),
                    ),
                ),
            ]),
        );
        set_bulk(controller, io, node, Some(next));
        read_failures(controller, io, node, 1);
    }
}

fn read_failures(controller: &mut Controller, io: &mut Io, node: &str, page: u64) {
    let Some(bulk) = bulk_of(controller, node) else {
        return;
    };
    let Some(path) = job_path(&bulk) else {
        return;
    };
    let query = vec![
        ("filter[outcome]".to_owned(), "FAILED".to_owned()),
        ("page[size]".to_owned(), FAIL_PAGE.to_string()),
        ("page[number]".to_owned(), page.to_string()),
    ];
    let request = Request::get(format!("{path}/results"), query, REQUEST_TIMEOUT_MS);
    if !controller.block_http(io, node, FAILS, request) {
        fail_failures(controller, io, node);
    }
}

fn fail_failures(controller: &mut Controller, io: &mut Io, node: &str) {
    if let Some(mut bulk) = bulk_of(controller, node)
        && bulk.get("failures").is_some_and(Value::is_object)
    {
        bulk["failures"]["status"] = Value::from("error");
        set_bulk(controller, io, node, Some(bulk));
    }
}

/// The job's cancel: `PATCH status` (p6/09 C14).
fn cancel_job(controller: &mut Controller, io: &mut Io, node: &str, mut bulk: Map<String, Value>) {
    if job_final(&Value::Object(bulk.clone())) || bulk.get("cancelling") == Some(&Value::Bool(true))
    {
        return;
    }
    let Some(path) = job_path(&bulk) else {
        return;
    };
    let id = str_of(&bulk["job"], "id").unwrap_or_default().to_owned();
    let mut request = Request::post(
        path,
        object([(
            "data",
            object([
                ("type", Value::from("bulk-jobs")),
                ("id", Value::from(id)),
                ("attributes", object([("status", Value::from("CANCELLED"))])),
            ]),
        )]),
        REQUEST_TIMEOUT_MS,
    );
    request.method = "PATCH";
    for header in ["Content-Type", "Accept"] {
        request.headers.insert(header.into(), Value::from(JSON_API));
    }
    bulk.insert("cancelling".to_owned(), Value::Bool(true));
    set_bulk(controller, io, node, Some(bulk));
    let _ = controller.block_http(io, node, CANCEL, request);
}

/// Closes the job panel; the selection stays as the run left it.
fn dismiss(controller: &mut Controller, io: &mut Io, node: &str, props: &Map<String, Value>) {
    for step in [JOB, POLL, CANCEL, FAILS, TITLES] {
        controller.block_cancel(io, node, step);
    }
    set_bulk(controller, io, node, None);
    hold_jobs(controller, io, node, props, false);
}

fn more_failures(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    props: &Map<String, Value>,
    mut bulk: Map<String, Value>,
) {
    let _ = env;
    if !bulk
        .get("failures")
        .is_some_and(|failures| failures["status"] == "ready")
    {
        return;
    }
    let shown = bulk["failures"]["shown"].as_u64().unwrap_or(SHOWN) + SHOWN;
    bulk["failures"]["shown"] = Value::from(shown);
    set_bulk(controller, io, node, Some(bulk));
    read_titles(controller, io, node, props);
}

/// The titles of the failed rows shown that the list has not named yet, one read.
fn read_titles(controller: &mut Controller, io: &mut Io, node: &str, props: &Map<String, Value>) {
    let (Some(bulk), Some(collection)) = (bulk_of(controller, node), collection_of(props)) else {
        return;
    };
    let Some(failures) = bulk.get("failures").filter(|failures| failures.is_object()) else {
        return;
    };
    let sel = load(controller, node);
    let shown = usize::try_from(failures["shown"].as_u64().unwrap_or(SHOWN)).unwrap_or(usize::MAX);
    let missing: Vec<String> = failures["rows"]
        .as_array()
        .into_iter()
        .flatten()
        .take(shown)
        .filter_map(|row| str_of(row, "recordId"))
        .filter(|id| !sel.titles.contains_key(*id) && failures["titles"].get(*id).is_none())
        .map(str::to_owned)
        .collect();
    if missing.is_empty() {
        return;
    }
    let query = vec![
        ("filter[id][in]".to_owned(), missing.join(",")),
        ("page[size]".to_owned(), count_of(missing.len()).to_string()),
    ];
    let request = Request::get(
        format!("/api/{}", encode_component(collection)),
        query,
        REQUEST_TIMEOUT_MS,
    );
    let _ = controller.block_http(io, node, TITLES, request);
}

fn download_results(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    bulk: Map<String, Value>,
) {
    let Some(path) = job_path(&bulk).map(|path| format!("{path}/results")) else {
        return;
    };
    let id = str_of(&bulk["job"], "id").unwrap_or_default();
    let name = format!("bulk-job-{id}-results.csv");
    let file = SaveRequest {
        path: &path,
        query: &[],
        accept: "text/csv",
        name: &name,
    };
    if !controller.block_save(io, node, SAVE, &file) {
        save_failed(io, env, None);
    }
}

fn toast(io: &mut Io, severity: &str, text: String) {
    io.push(object([
        ("kind", Value::from("toast")),
        ("severity", Value::from(severity)),
        ("text", Value::from(text)),
    ]));
}

fn save_failed(io: &mut Io, env: &Env<'_>, reply: Option<&Reply>) {
    let first = reply
        .and_then(|reply| match reply {
            Reply::Answer { body, .. } => body.as_ref(),
            Reply::Failed(_) => None,
        })
        .map(|body| body["errors"][0].clone())
        .unwrap_or(Value::Null);
    let text = if str_of(&first, "code") == Some("EXPORT_TOO_LARGE") {
        message(
            env,
            "blocks.export.tooLarge",
            &[
                ("count", first["meta"]["count"].clone()),
                ("limit", first["meta"]["limit"].clone()),
            ],
        )
    } else {
        str_of(&first, "detail")
            .map(str::to_owned)
            .unwrap_or_else(|| message(env, "blocks.export.failed", &[]))
    };
    toast(io, "error", text);
}

/// A step of the job, its results, its titles or a saved file answered.
pub(crate) fn answered(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    props: &Map<String, Value>,
    step: &str,
    reply: &Reply,
) {
    match step {
        CREATE => created(controller, io, env, node, props, reply),
        JOB => {
            if let Some(data) = reply.ok_body().map(|body| body["data"].clone())
                && data.is_object()
            {
                apply_job(controller, io, env, node, props, &data);
            } else if bulk_of(controller, node).is_some_and(|bulk| !job_final(&Value::Object(bulk)))
            {
                controller.block_timer(io, node, POLL, POLL_MS);
            }
        }
        CANCEL => {
            let Some(mut bulk) = bulk_of(controller, node) else {
                return;
            };
            bulk.insert("cancelling".to_owned(), Value::Bool(false));
            set_bulk(controller, io, node, Some(bulk.clone()));
            match reply.ok_body().map(|body| body["data"].clone()) {
                Some(data) if data.is_object() => {
                    apply_job(controller, io, env, node, props, &data)
                }
                _ => {
                    // A job that ended meanwhile is final (`409 BULK_JOB_FINAL`): read it.
                    if error_of(reply)["code"] == "BULK_JOB_FINAL" {
                        read_job(controller, io, node, &bulk);
                    } else {
                        let detail = str_of(&error_of(reply), "detail").map(str::to_owned);
                        toast(
                            io,
                            "error",
                            detail
                                .unwrap_or_else(|| message(env, "blocks.bulk.error.unknown", &[])),
                        );
                    }
                }
            }
        }
        FAILS => failures_page(controller, io, node, props, reply),
        TITLES => titles_answered(controller, io, node, props, reply),
        SAVE if reply.ok_body().is_none() => save_failed(io, env, Some(reply)),
        _ => {}
    }
}

fn created(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    props: &Map<String, Value>,
    reply: &Reply,
) {
    let Some(mut bulk) = bulk_of(controller, node) else {
        return;
    };
    if let Some(data) = reply.ok_body().map(|body| body["data"].clone())
        && data.is_object()
    {
        bulk.insert("rows".to_owned(), data["attributes"]["rowsTotal"].clone());
        set_bulk(controller, io, node, Some(bulk));
        apply_job(controller, io, env, node, props, &data);
        return;
    }
    // Back to the confirmation with the refusal (R4: the cap in the bar's words).
    let error = error_of(reply);
    let meta = match reply {
        Reply::Answer {
            body: Some(body), ..
        } => body["errors"][0]["meta"].clone(),
        _ => Value::Null,
    };
    let detail = match str_of(&error, "code") {
        Some("BULK_TOO_MANY_ROWS") => Some(message(
            env,
            "blocks.selection.overCap",
            &[
                ("count", meta["count"].clone()),
                ("limit", meta["limit"].clone()),
            ],
        )),
        Some("bulkSourceEmpty") => Some(message(env, "blocks.bulk.error.bulkSourceEmpty", &[])),
        _ => str_of(&error, "detail").map(str::to_owned),
    };
    bulk.insert("phase".to_owned(), Value::from("confirm"));
    bulk.insert(
        "error".to_owned(),
        object([
            ("detail", detail.map_or(Value::Null, Value::from)),
            ("kind", error.get("kind").cloned().unwrap_or(Value::Null)),
        ]),
    );
    set_bulk(controller, io, node, Some(bulk));
}

fn failures_page(
    controller: &mut Controller,
    io: &mut Io,
    node: &str,
    props: &Map<String, Value>,
    reply: &Reply,
) {
    let Some(mut bulk) = bulk_of(controller, node) else {
        return;
    };
    let Some(body) = reply.ok_body().filter(|body| body["data"].is_array()) else {
        fail_failures(controller, io, node);
        return;
    };
    let mut rows = bulk["failures"]["rows"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    for result in body["data"].as_array().into_iter().flatten() {
        let attributes = &result["attributes"];
        rows.push(object([
            ("row", attributes.get("row").cloned().unwrap_or(Value::Null)),
            (
                "recordId",
                attributes.get("recordId").cloned().unwrap_or(Value::Null),
            ),
            (
                "errors",
                attributes
                    .get("errors")
                    .filter(|errors| errors.is_array())
                    .cloned()
                    .unwrap_or_else(|| Value::Array(Vec::new())),
            ),
            (
                "runId",
                attributes.get("runId").cloned().unwrap_or(Value::Null),
            ),
        ]));
    }
    let page = body["meta"]["page"]["number"].as_u64().unwrap_or(1);
    let pages = body["meta"]["page"]["totalPages"].as_u64().unwrap_or(1);
    bulk["failures"]["rows"] = Value::Array(rows.clone());
    if page < pages && page < FAIL_PAGES {
        set_bulk(controller, io, node, Some(bulk));
        read_failures(controller, io, node, page + 1);
        return;
    }
    bulk["failures"]["status"] = Value::from("ready");
    let dry = bulk["job"]["dryRun"] == Value::Bool(true);
    set_bulk(controller, io, node, Some(bulk));
    // R11: the failed rows stay selected, to fix and retry.
    if !dry {
        let ids: Vec<String> = rows
            .iter()
            .filter_map(|row| str_of(row, "recordId"))
            .map(str::to_owned)
            .collect();
        let mut seen = BTreeSet::new();
        let ids: Vec<String> = ids
            .into_iter()
            .filter(|id| seen.insert(id.clone()))
            .collect();
        store(
            controller,
            io,
            node,
            &Sel {
                ids,
                ..Sel::default()
            },
        );
    }
    read_titles(controller, io, node, props);
}

fn titles_answered(
    controller: &mut Controller,
    io: &mut Io,
    node: &str,
    props: &Map<String, Value>,
    reply: &Reply,
) {
    let (Some(mut bulk), Some(body)) = (bulk_of(controller, node), reply.ok_body()) else {
        return;
    };
    let schema = collection_of(props)
        .and_then(|collection| controller.schema_of(collection))
        .cloned();
    let mut titles = bulk["failures"]["titles"]
        .as_object()
        .cloned()
        .unwrap_or_default();
    for record in body["data"].as_array().into_iter().flatten() {
        if let Some(id) = str_of(record, "id") {
            titles.insert(
                id.to_owned(),
                Value::from(chip_title(record, schema.as_ref())),
            );
        }
    }
    if bulk.get("failures").is_some_and(Value::is_object) {
        bulk["failures"]["titles"] = Value::Object(titles);
        set_bulk(controller, io, node, Some(bulk));
    }
}

/// The poll timer of a running job.
pub(crate) fn fired(controller: &mut Controller, io: &mut Io, node: &str, step: &str) {
    if step != POLL {
        return;
    }
    if let Some(bulk) = bulk_of(controller, node) {
        read_job(controller, io, node, &bulk);
    }
}

/// A held collection changed: a `bulk-jobs` event reads the job; `true` when it was one.
pub(crate) fn changed(
    controller: &mut Controller,
    io: &mut Io,
    node: &str,
    collection: &str,
) -> bool {
    if collection != JOBS {
        return false;
    }
    if let Some(bulk) = bulk_of(controller, node)
        && bulk["phase"] == "job"
        && !job_final(&Value::Object(bulk.clone()))
    {
        read_job(controller, io, node, &bulk);
    }
    true
}

// ---- Export (R26) ----

fn export(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    props: &Map<String, Value>,
    collection: &str,
    payload: &Value,
) {
    let _ = props;
    if !may_export(env, collection) {
        return;
    }
    if controller.record_action_inert(io) {
        return;
    }
    let format = match payload.get("format").and_then(Value::as_str) {
        Some("json") => "json",
        _ => "csv",
    };
    let kept = controller
        .local(node, "selQuery")
        .cloned()
        .unwrap_or(Value::Null);
    let sel = load(controller, node);
    let mut query = if payload.get("scope").and_then(Value::as_str) == Some("selected")
        && !sel.filter
        && !sel.ids.is_empty()
        && count_of(sel.ids.len()) <= in_max(env)
    {
        vec![("filter[id][in]".to_owned(), sel.ids.join(","))]
    } else {
        pairs_of(&kept["filters"])
    };
    if let Some(sort) = str_of(&kept, "sort") {
        query.push(("sort".to_owned(), sort.to_owned()));
    }
    let columns: Vec<&str> = kept["columns"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect();
    if !columns.is_empty() {
        query.push(("exportColumns".to_owned(), columns.join(",")));
    }
    query.push(("fileFormat".to_owned(), format.to_owned()));
    let path = format!("/api/{}/_export", encode_component(collection));
    let name = format!(
        "{collection}-{}.{format}",
        env.now.get(..10).unwrap_or("export")
    );
    let file = SaveRequest {
        path: &path,
        query: &query,
        accept: if format == "json" {
            "application/json"
        } else {
            "text/csv"
        },
        name: &name,
    };
    if !controller.block_save(io, node, SAVE, &file) {
        save_failed(io, env, None);
    }
}

// ---- Report on this list (kn-dev spec p11/07 R12, R13) ----

/// Whether the list offers it: a reader who builds reports here, on a list of their own records.
fn may_report(controller: &Controller, env: &Env<'_>, schema: &Value) -> bool {
    report_page::builds(controller, env)
        && !controller.preview()
        && schema["systemCollection"] != Value::Bool(true)
}

fn report(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    props: &Map<String, Value>,
    collection: &str,
) {
    let Some(schema) = controller.schema_of(collection).cloned() else {
        return;
    };
    if limit_of(props).is_some() || !may_report(controller, env, &schema) {
        return;
    }
    let listed = if views_on(env, props) {
        record_list_views::listed(controller, env, node, props)
    } else {
        record_list::listed(controller, io, env, node, props, &schema)
    };
    let Some(mut listed) = listed else {
        return;
    };
    let sel = load(controller, node);
    listed.picked = !sel.filter && !sel.ids.is_empty();
    let types = controller.known_field_types();
    let (definition, left_out) = report_from_list(&listed, &schema, &types, env);
    io.report_build(definition, left_out);
}

// ---- the model ----

/// The rows' `selected` and `title` (R6, R7) when the list draws a selection column.
pub(crate) fn mark_rows(
    controller: &Controller,
    env: &Env<'_>,
    node: &str,
    props: &Map<String, Value>,
    schema: &Value,
    records: &[Value],
    rows: &mut Value,
) {
    let Some(collection) = collection_of(props) else {
        return;
    };
    if !drawn(controller, env, props, collection) {
        return;
    }
    let sel = load(controller, node);
    let chosen: BTreeSet<&str> = sel.ids.iter().map(String::as_str).collect();
    for (row, record) in rows.as_array_mut().into_iter().flatten().zip(records) {
        let id = str_of(record, "id").unwrap_or_default();
        row["selected"] = Value::Bool(sel.filter || chosen.contains(id));
        row["title"] = Value::from(chip_title(record, Some(schema)));
    }
}

/// The selection, the bar, the confirmation, the job panel and Export of the list's model.
pub(crate) fn extend_model(
    controller: &Controller,
    env: &Env<'_>,
    node: &str,
    props: &Map<String, Value>,
    schema: &Value,
    table: bool,
    model: &mut Value,
) {
    let Some(collection) = collection_of(props) else {
        return;
    };
    let text = |key: &str| Value::from(message(env, key, &[]));
    if may_export(env, collection) && phase(controller, node) == "ready" {
        model["export"] = export_model(controller, env, node, collection);
    }
    if phase(controller, node) == "ready" && may_report(controller, env, schema) {
        model["report"] = object([("label", text("blocks.list.report"))]);
    }
    if table && drawn(controller, env, props, collection) {
        let (selection, bar) = selection_model(controller, env, node, collection, schema);
        model["selection"] = selection;
        if !bar.is_null() {
            model["bar"] = bar;
        }
    }
    let Some(bulk) = bulk_of(controller, node) else {
        return;
    };
    let value = Value::Object(bulk);
    match str_of(&value, "phase") {
        Some("confirm" | "creating") => {
            model["bulkConfirm"] = confirm_model(controller, env, collection, &value);
        }
        Some("job") => {
            model["bulkJob"] = job_model(controller, env, node, collection, schema, &value)
        }
        _ => {}
    }
}

fn selection_model(
    controller: &Controller,
    env: &Env<'_>,
    node: &str,
    collection: &str,
    schema: &Value,
) -> (Value, Value) {
    let text = |key: &str| Value::from(message(env, key, &[]));
    let sel = load(controller, node);
    let rows = page_rows(controller, node, schema);
    let max = max_of(env);
    let selected = rows.iter().filter(|(id, _)| sel.holds(id)).count();
    let all = !rows.is_empty() && selected == rows.len();
    let state = if all {
        "checked"
    } else if selected > 0 {
        "mixed"
    } else {
        "unchecked"
    };
    let total = total_of(controller, node);
    let count = sel.count();
    let selection = object([
        (
            "mode",
            Value::from(if sel.filter {
                "filter"
            } else if count > 0 {
                "ids"
            } else {
                "none"
            }),
        ),
        ("count", Value::from(count)),
        (
            "total",
            if sel.filter {
                Value::from(sel.total)
            } else {
                total.map_or(Value::Null, Value::from)
            },
        ),
        ("allOnPage", Value::Bool(all)),
        ("headerState", Value::from(state)),
        ("headerLabel", text("blocks.selection.page")),
        ("rowLabel", text("blocks.selection.row")),
        (
            "announce",
            if count > 0 {
                Value::from(message(
                    env,
                    "blocks.selection.count",
                    &[("count", Value::from(count))],
                ))
            } else {
                Value::Null
            },
        ),
        ("limit", Value::from(max)),
    ]);
    // R3, R4: with the whole page chosen, offer all N, or say it is too many.
    let beyond = total.filter(|total| !sel.filter && all && *total > count_of(rows.len()));
    let offer = beyond.filter(|total| *total <= max);
    let notice = controller
        .local(node, "selNotice")
        .filter(|notice| notice.is_object())
        .map(|notice| (notice["count"].clone(), notice["limit"].clone()))
        .or_else(|| {
            beyond
                .filter(|total| *total > max)
                .map(|total| (Value::from(total), Value::from(max)))
        });
    let bar = if count > 0 || notice.is_some() {
        let actions = record_actions::selection_actions(controller, env, collection);
        let item = |action: &SelectionAction| {
            let mut item = object([
                ("key", Value::from(action.name.as_str())),
                ("label", Value::from(action.label.as_str())),
            ]);
            if let Some(icon) = &action.icon {
                item["icon"] = Value::from(icon.as_str());
            }
            item
        };
        object([
            ("label", text("blocks.selection.region")),
            (
                "countText",
                Value::from(message(
                    env,
                    "blocks.selection.count",
                    &[("count", Value::from(count))],
                )),
            ),
            ("count", Value::from(count)),
            ("clearLabel", text("blocks.selection.clear")),
            (
                "selectAll",
                offer.map_or(Value::Null, |total| {
                    object([(
                        "label",
                        Value::from(message(
                            env,
                            "blocks.selection.all",
                            &[("count", Value::from(total))],
                        )),
                    )])
                }),
            ),
            (
                "notice",
                notice.map_or(Value::Null, |(count, limit)| {
                    Value::from(message(
                        env,
                        "blocks.selection.overCap",
                        &[("count", count), ("limit", limit)],
                    ))
                }),
            ),
            (
                "actions",
                Value::Array(actions.iter().take(BUTTONS).map(item).collect()),
            ),
            (
                "menu",
                Value::Array(actions.iter().skip(BUTTONS).map(item).collect()),
            ),
            ("menuLabel", text("blocks.selection.more")),
        ])
    } else {
        Value::Null
    };
    (selection, bar)
}

fn export_model(controller: &Controller, env: &Env<'_>, node: &str, collection: &str) -> Value {
    let _ = collection;
    let text = |key: &str| Value::from(message(env, key, &[]));
    let sel = load(controller, node);
    let limit = in_max(env);
    let mut items = vec![object([
        ("key", Value::from("view")),
        ("label", text("blocks.export.view")),
    ])];
    let mut notice = Value::Null;
    if !sel.filter && !sel.ids.is_empty() {
        let mut item = object([
            ("key", Value::from("selected")),
            ("label", text("blocks.export.selected")),
        ]);
        if count_of(sel.ids.len()) > limit {
            let reason = Value::from(message(
                env,
                "blocks.export.selectedTooMany",
                &[("limit", Value::from(limit))],
            ));
            item["disabled"] = object([("reason", reason.clone())]);
            notice = reason;
        }
        items.push(item);
    }
    let inert = env.read_only || controller.preview();
    object([
        ("label", text("blocks.export.label")),
        ("items", Value::Array(items)),
        (
            "formats",
            Value::Array(vec![
                object([
                    ("value", Value::from("csv")),
                    ("label", text("blocks.export.csv")),
                ]),
                object([
                    ("value", Value::from("json")),
                    ("label", text("blocks.export.json")),
                ]),
            ]),
        ),
        ("notice", notice),
        (
            "disabled",
            if inert {
                object([("reason", text("blocks.action.readOnly"))])
            } else {
                Value::Null
            },
        ),
    ])
}

fn action_of(
    controller: &Controller,
    env: &Env<'_>,
    collection: &str,
    key: &str,
) -> Option<SelectionAction> {
    record_actions::selection_actions(controller, env, collection)
        .into_iter()
        .find(|action| action.name == key)
}

fn confirm_model(controller: &Controller, env: &Env<'_>, collection: &str, bulk: &Value) -> Value {
    let key = str_of(bulk, "action").unwrap_or_default();
    let action = action_of(controller, env, collection, key);
    let label = action
        .as_ref()
        .map_or_else(|| key.to_owned(), |action| action.label.clone());
    let count = bulk["count"].as_u64().unwrap_or(0);
    let resolved = |config: &Value, member: &str, default: &str| {
        let params = [
            ("label", Value::from(label.as_str())),
            ("count", Value::from(count)),
        ];
        match str_of(config, member).filter(|text| !text.is_empty()) {
            Some(text) => {
                let values: Map<String, Value> = params
                    .iter()
                    .map(|(name, value)| ((*name).to_owned(), value.clone()))
                    .collect();
                env.message(text, &values)
                    .unwrap_or_else(|| text.to_owned())
            }
            None => message(env, default, &params),
        }
    };
    let config = action
        .as_ref()
        .map_or(Value::Null, |action| action.confirm.clone());
    let kind = action.as_ref().map(|action| action.kind.as_str());
    let check = kind == Some("update") && count > CHECK_FIRST_ABOVE;
    let more = count.saturating_sub(count_of(NAMED));
    let text = |key: &str| Value::from(message(env, key, &[]));
    object([
        ("action", Value::from(key)),
        (
            "title",
            Value::from(resolved(&config, "title", "blocks.bulk.confirm.title")),
        ),
        (
            "message",
            Value::from(resolved(&config, "message", "blocks.bulk.confirm.message")),
        ),
        ("count", Value::from(count)),
        (
            "titles",
            bulk.get("titles")
                .cloned()
                .unwrap_or_else(|| Value::Array(Vec::new())),
        ),
        (
            "more",
            if more > 0 {
                Value::from(message(
                    env,
                    "blocks.bulk.confirm.more",
                    &[("count", Value::from(more))],
                ))
            } else {
                Value::Null
            },
        ),
        ("confirmLabel", text("blocks.bulk.confirm.run")),
        ("cancelLabel", text("blocks.bulk.confirm.cancel")),
        (
            "check",
            if check {
                object([("label", text("blocks.bulk.confirm.check"))])
            } else {
                Value::Null
            },
        ),
        ("busy", Value::Bool(bulk["phase"] == "creating")),
        (
            "error",
            if bulk["error"].is_object() {
                let detail = bulk["error"]["detail"].clone();
                let detail = if detail.is_null() && bulk["error"]["kind"].is_string() {
                    text("blocks.error.network")
                } else {
                    detail
                };
                object([
                    ("title", text("blocks.bulk.error.title")),
                    ("detail", detail),
                ])
            } else {
                Value::Null
            },
        ),
    ])
}

fn job_model(
    controller: &Controller,
    env: &Env<'_>,
    node: &str,
    collection: &str,
    schema: &Value,
    bulk: &Value,
) -> Value {
    let text = |key: &str| Value::from(message(env, key, &[]));
    let job = &bulk["job"];
    let dry = job["dryRun"] == Value::Bool(true);
    let status = match job["status"].as_str() {
        Some("RUNNING") => "running",
        Some("COMPLETED") => "completed",
        Some("FAILED") => "failed",
        Some("CANCELLED") => "cancelled",
        _ => "queued",
    };
    let finished = job_final(bulk);
    let number = |name: &str| job[name].as_u64().unwrap_or(0);
    let (total, processed, succeeded, failed) = (
        number("rowsTotal"),
        number("rowsProcessed"),
        number("rowsSucceeded"),
        number("rowsFailed"),
    );
    let params = [
        ("processed", Value::from(processed)),
        ("total", Value::from(total)),
        ("succeeded", Value::from(succeeded)),
        ("failed", Value::from(failed)),
    ];
    let action = action_of(
        controller,
        env,
        collection,
        str_of(bulk, "action").unwrap_or_default(),
    );
    let requested = bulk["requested"].as_u64().unwrap_or(total);
    let selection_titles = load(controller, node).titles;
    let failures = &bulk["failures"];
    let failure_rows: Vec<Value> = if failures.is_object() {
        let shown =
            usize::try_from(failures["shown"].as_u64().unwrap_or(SHOWN)).unwrap_or(usize::MAX);
        failures["rows"]
            .as_array()
            .into_iter()
            .flatten()
            .take(shown)
            .map(|row| {
                let id = str_of(row, "recordId");
                let first = &row["errors"][0];
                let code = str_of(first, "code").unwrap_or_default();
                let field = str_of(first, "pointer")
                    .and_then(|pointer| pointer.rsplit('/').next())
                    .filter(|name| !name.is_empty() && !name.starts_with("data"));
                let title = id
                    .and_then(|id| {
                        failures["titles"]
                            .get(id)
                            .and_then(Value::as_str)
                            .map(str::to_owned)
                            .or_else(|| selection_titles.get(id).cloned())
                    })
                    .unwrap_or_else(|| {
                        message(env, "blocks.bulk.row", &[("row", row["row"].clone())])
                    });
                let text = env
                    .message(&format!("blocks.bulk.error.{code}"), &Map::new())
                    .unwrap_or_else(|| {
                        message(
                            env,
                            "blocks.bulk.error.unknown",
                            &[("code", Value::from(code))],
                        )
                    });
                object([
                    (
                        "key",
                        Value::from(id.map_or_else(
                            || format!("row-{}", row["row"].as_u64().unwrap_or(0)),
                            str::to_owned,
                        )),
                    ),
                    ("title", Value::from(title)),
                    ("message", Value::from(text)),
                    ("code", Value::from(code)),
                    (
                        "field",
                        field.map_or(Value::Null, |name| {
                            Value::from(
                                field_named(schema, name)
                                    .map_or_else(|| name.to_owned(), field_label),
                            )
                        }),
                    ),
                ])
            })
            .collect()
    } else {
        Vec::new()
    };
    let hidden = if failures.is_object() {
        count_of(failures["rows"].as_array().map_or(0, Vec::len))
            .saturating_sub(failures["shown"].as_u64().unwrap_or(SHOWN))
    } else {
        0
    };
    let kind = action.as_ref().map(|action| action.kind.as_str());
    object([
        ("status", Value::from(status)),
        ("dryRun", Value::Bool(dry)),
        (
            "label",
            Value::from(action.as_ref().map_or_else(
                || str_of(bulk, "action").unwrap_or_default().to_owned(),
                |action| action.label.clone(),
            )),
        ),
        (
            "text",
            if bulk["phase"] == "job" && job.is_object() {
                Value::from(message(
                    env,
                    if dry {
                        "blocks.bulk.progressDry"
                    } else {
                        "blocks.bulk.progress"
                    },
                    &params,
                ))
            } else {
                Value::Null
            },
        ),
        ("processed", Value::from(processed)),
        ("total", Value::from(total)),
        ("succeeded", Value::from(succeeded)),
        ("failed", Value::from(failed)),
        (
            "percent",
            Value::from((processed * 100).checked_div(total).unwrap_or(0)),
        ),
        (
            "narrowed",
            if total != requested {
                Value::from(message(
                    env,
                    "blocks.bulk.narrowed",
                    &[
                        ("requested", Value::from(requested)),
                        ("total", Value::from(total)),
                    ],
                ))
            } else {
                Value::Null
            },
        ),
        (
            "outcome",
            Value::from(message(
                env,
                match status {
                    "completed" if dry => "blocks.bulk.doneDry",
                    "completed" => "blocks.bulk.done",
                    "cancelled" => "blocks.bulk.cancelled",
                    "failed" => "blocks.bulk.failed",
                    _ => "blocks.bulk.running",
                },
                &[("code", job["errorCode"].clone())],
            )),
        ),
        ("final", Value::Bool(finished)),
        (
            "cancel",
            if finished {
                Value::Null
            } else {
                object([
                    (
                        "label",
                        text(if bulk["cancelling"] == Value::Bool(true) {
                            "blocks.bulk.cancelling"
                        } else {
                            "blocks.bulk.cancel"
                        }),
                    ),
                    ("busy", Value::Bool(bulk["cancelling"] == Value::Bool(true))),
                ])
            },
        ),
        (
            "failures",
            if failures.is_object() {
                object([
                    ("status", failures["status"].clone()),
                    ("title", text("blocks.bulk.failures")),
                    ("rows", Value::Array(failure_rows)),
                    (
                        "more",
                        if hidden > 0 {
                            object([
                                ("label", text("blocks.bulk.failures.more")),
                                ("count", Value::from(hidden)),
                            ])
                        } else {
                            Value::Null
                        },
                    ),
                    ("loadingText", text("blocks.bulk.failures.loading")),
                    ("errorText", text("blocks.bulk.failures.error")),
                ])
            } else {
                Value::Null
            },
        ),
        (
            "download",
            if finished {
                object([("label", text("blocks.bulk.download"))])
            } else {
                Value::Null
            },
        ),
        (
            "retry",
            if finished && !dry && failed > 0 && failures["status"] == "ready" {
                object([
                    ("label", text("blocks.bulk.retry")),
                    ("count", Value::from(failed)),
                ])
            } else {
                Value::Null
            },
        ),
        (
            "runForReal",
            if finished && dry && status == "completed" && kind.is_some() {
                object([("label", text("blocks.bulk.runForReal"))])
            } else {
                Value::Null
            },
        ),
        ("dismissLabel", text("blocks.bulk.dismiss")),
    ])
}

#[cfg(test)]
pub(crate) mod tests;
