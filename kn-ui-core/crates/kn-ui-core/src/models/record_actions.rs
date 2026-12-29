//! Record actions as data (kn-dev spec p8/23 R11–R21): the manifest's `recordActions` rows
//! (`ui-record-actions`, already narrowed by the server to the caller's profile, the active rows
//! and compilable `visibleWhen`) become the header's buttons and the More menu's items of a
//! record page, on every renderer, and the core runs a press: no host dialog, no per-action
//! renderer code.
//!
//! - **Kinds** (R12): `route` and `create-related` are links the renderer follows (`link`, a
//!   `kn.record-list` link: route, params, query); `update` is one `PATCH` of the `set` map with
//!   the record's `If-Match`; `flow` is `POST /api/flow-runs` with this record; `module` is one
//!   `POST /api/module-action-calls` with this record. A `create-related` link carries the child's
//!   `field` and `values` as one `values` query member (a JSON object), which the child's create
//!   form takes as starting values (`record_form::url_values`); `log-activity` (kn-dev spec
//!   p8/25 R27) is one `POST /api/record-entries`, or, with no title and no body, the page's
//!   composer opened on its `entryType`.
//! - **Tokens** (R13): `{"$record": "<field>"}` reads a field of the page's record (`id` too).
//! - **Gates** (R15, R14): the collection matches; `visibleWhen` is true (a failing or non-boolean
//!   formula hides: fail closed); then the kind's: `route` the route is listed; `update` the caller
//!   may edit every field of `set`; `create-related` the caller may create the child and see the
//!   field, and a `new` route exists; `flow` the flow is among the caller's launchable flows;
//!   `module` the module host is present; `log-activity` the type is enabled, the caller may
//!   update the record (an approval lock does not stop it), a `$record` assignee is readable, and
//!   a press that opens the composer has one to open. Hiding is presentation: every write is the normal API
//!   write.
//! - **Order** (R16): `sortOrder`, then `name`; at most three `primary` actions are header
//!   buttons (the first with the `primary` tone), the others go to the menu.
//! - **A run** (R18): one at a time per page (a second press while one runs is ignored and the
//!   item is `busy`); `confirm`, else a flow's launch confirmation, asks first; success reads the
//!   record, its related lists and sources again and toasts `blocks.action.done`; a refusal
//!   toasts the server's `detail`; `409 STALE_WRITE` opens the detail's conflict dialog (reload).
//! - **Locked and read-only** (R19): a record with a pending approval that locks updates draws
//!   its write actions disabled with the lock's reason; a read-only session (or a preview) draws
//!   every action disabled and a press reports the effect `inert`.
//!
//! The run's state is the detail's locals: `actionBusy` (the running action's name). Its request
//! is the detail's block step [`STEP`].

use std::collections::BTreeMap;

use serde_json::{Map, Value};

use crate::controller::{Controller, Env, encode_component};
use crate::display::message;
use crate::egress::{Request, route_listed};
use crate::fields::{field_value, fields_of, is_editable, name_of, object_permission};
use crate::io::{Io, REQUEST_TIMEOUT_MS, Reply};
use crate::json::{object, str_of};
use crate::models::record_composer;
use crate::models::record_detail::{
    approval_pending, collection_of, read, record_of, schema_types,
};
use crate::models::record_form::rule_values;
use crate::models::record_list::{error_of, link_with_query};
use crate::models::record_when;
use crate::models::record_write::{self, SaveError};

/// The detail's block step of a run's request.
pub(crate) const STEP: &str = "ra";
/// The detail's local naming the running action.
const BUSY: &str = "actionBusy";
/// At most this many `primary` actions are header buttons (R16).
pub(crate) const MAX_PRIMARY: usize = 3;
/// A selection `update` sets at most this many fields (kn-dev spec p8/26 R14).
const MAX_SET: usize = 50;

/// One `ui-record-actions` row of the manifest.
struct Def<'a> {
    row: &'a Value,
    name: &'a str,
}

/// One action the caller may see on this record now.
pub(crate) struct Item {
    pub(crate) name: String,
    label: String,
    icon: Option<String>,
    pub(crate) primary: bool,
    kind: String,
    /// `route` and `create-related`: where the renderer goes.
    link: Option<Value>,
    /// `create-related` with no assigned create page (kn-dev spec p8/28 R15, R17): the props of the
    /// composed form, the route row's `params` bound for the child, with the starting values.
    panel: Option<Map<String, Value>>,
    /// Why a press does nothing now (read-only, locked), as text.
    disabled: Option<String>,
    /// `update`: the resolved `set`. `module`: the resolved `parameters`.
    values: Map<String, Value>,
    /// `flow`: the launchable flow's row.
    flow: Option<Value>,
    config: Value,
    confirm: Value,
}

/// The rows for `collection` of one scope (a record page's, or a list selection's, kn-dev spec
/// p8/26 R8), by `sortOrder` then `name` (R16). A row with no `scope` is a record's.
fn defs<'a>(env: &Env<'a>, collection: &str, selection: bool) -> Vec<Def<'a>> {
    let mut defs: Vec<Def<'a>> = env
        .manifest
        .get("recordActions")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|row| str_of(row, "collection") == Some(collection))
        .filter(|row| (str_of(row, "scope") == Some("selection")) == selection)
        .filter_map(|row| {
            Some(Def {
                row,
                name: str_of(row, "name").filter(|name| !name.is_empty())?,
            })
        })
        .collect();
    defs.sort_by(|a, b| {
        let order = |def: &Def<'_>| {
            def.row
                .get("sortOrder")
                .and_then(Value::as_i64)
                .unwrap_or(0)
        };
        order(a).cmp(&order(b)).then_with(|| a.name.cmp(b.name))
    });
    defs
}

/// A `$record` token's value, or the value with every token inside it resolved. `None` when a
/// token names no field of the record (R13), or is not the only member of its object.
fn resolve(value: &Value, record: &Value) -> Option<Value> {
    match value {
        Value::Object(map) if map.contains_key("$record") => {
            let field = map.get("$record").and_then(Value::as_str)?;
            if map.len() != 1 {
                return None;
            }
            Some(if field == "id" {
                record.get("id").cloned().unwrap_or(Value::Null)
            } else {
                field_value(record, field)
                    .cloned()
                    .filter(|value| !value.is_null())
                    .or_else(|| record["relationships"][field]["data"].get("id").cloned())
                    .unwrap_or(Value::Null)
            })
        }
        Value::Object(map) => map
            .iter()
            .map(|(name, member)| Some((name.clone(), resolve(member, record)?)))
            .collect::<Option<Map<String, Value>>>()
            .map(Value::Object),
        Value::Array(items) => items
            .iter()
            .map(|item| resolve(item, record))
            .collect::<Option<Vec<_>>>()
            .map(Value::Array),
        other => Some(other.clone()),
    }
}

/// A resolved value as a route param or query text; `None` for null.
fn text_of(value: &Value) -> Option<String> {
    match value {
        Value::Null => None,
        Value::String(text) if text.is_empty() => None,
        Value::String(text) => Some(text.clone()),
        other => Some(other.to_string()),
    }
}

/// R14: `visibleWhen` over the record as read ([`record_when::holds`]). A formula that does not
/// compile, is not boolean or fails to evaluate hides the action.
fn visible(
    controller: &Controller,
    env: &Env<'_>,
    schema: &Value,
    types: &crate::fields::FieldTypes,
    record: &Value,
    when: Option<&str>,
) -> bool {
    let Some(when) = when.map(str::trim).filter(|when| !when.is_empty()) else {
        return true;
    };
    let values = rule_values(env, schema, types, Some(record), &[], &Map::new());
    record_when::holds(controller, env, schema, types, &values, None, when) == Ok(true)
}

/// A `log-activity` config as the members of the entry to write (kn-dev spec p8/25 R27): `title`,
/// `body`, and for a task `dueDate` (`dueInDays` after today) and `assignee` (`$caller`, or a
/// reference of the record). `None` hides the action: an assignee the caller may not read, or a
/// token that names nothing.
fn log_values(
    env: &Env<'_>,
    config: &Value,
    entry: &str,
    collection: &str,
    record: &Value,
) -> Option<Map<String, Value>> {
    let mut values = Map::new();
    for name in ["title", "body"] {
        if let Some(text) = str_of(config, name).filter(|text| !text.trim().is_empty()) {
            values.insert(name.to_owned(), Value::from(text));
        }
    }
    if entry != "task" {
        return Some(values);
    }
    if let Some(days) = config.get("dueInDays").and_then(Value::as_i64) {
        values.insert(
            "dueDate".to_owned(),
            Value::from(record_composer::due_date(env, days)?),
        );
    }
    let user = match config.get("assignee") {
        None | Some(Value::Null) => None,
        Some(Value::String(token)) if token == "$caller" => crate::relative::Who::of(env.manifest)
            .user
            .map(str::to_owned),
        Some(token @ Value::Object(_)) => {
            let field = str_of(token, "$record")?;
            if crate::fields::field_visibility(env, collection, field) == "HIDDEN" {
                return None;
            }
            text_of(&resolve(token, record)?)
        }
        Some(_) => return None,
    };
    if let Some(user) = user {
        values.insert("assignee".to_owned(), Value::from(user));
    }
    Some(values)
}

fn opens_composer(values: &Map<String, Value>) -> bool {
    !values.contains_key("title") && !values.contains_key("body")
}

/// The child's `new` route: its name, the link's params, and the target's bound props.
type NewRoute<'a> = (&'a str, Map<String, Value>, Option<Map<String, Value>>);

/// The child's `new` route (a collection's own record form route, else the generic one), with
/// the route row's target `params` bound for the child as a component target binds them
/// (kn-dev spec p2/46 R37; p8/28 R15): `{"$route": "collection"}` is the child; any other
/// `$route` token leaves no binding (`None`).
fn new_route<'a>(env: &Env<'a>, child: &str) -> Option<NewRoute<'a>> {
    let rows: Vec<&Value> = env
        .manifest
        .get("routes")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|row| {
            row["target"]["kind"] == "component"
                && row["target"]["ref"] == "kn.record-form"
                && row["enabled"] != Value::Bool(false)
                && str_of(row, "area").is_none_or(|area| area == "app")
                && !str_of(row, "path").unwrap_or_default().contains(":id")
        })
        .collect();
    let own = rows
        .iter()
        .find(|row| row["target"]["params"]["collection"] == child);
    let generic = rows.iter().find(|row| {
        row["target"]["params"]["collection"]
            .get("$route")
            .is_some()
    });
    let (row, params) = own.map(|row| (row, Map::new())).or_else(|| {
        generic.map(|row| {
            (
                row,
                Map::from_iter([("collection".to_owned(), Value::from(child))]),
            )
        })
    })?;
    let bound = row["target"]["params"].as_object().and_then(|given| {
        given
            .iter()
            .map(
                |(name, value)| match value.get("$route").and_then(Value::as_str) {
                    Some("collection") => Some((name.clone(), Value::from(child))),
                    Some(_) => None,
                    None => Some((name.clone(), value.clone())),
                },
            )
            .collect::<Option<Map<String, Value>>>()
    });
    Some((str_of(row, "name")?, params, bound))
}

/// Kn-dev spec p8/28 R17: the child has an active `form.page` or `form.section` assignment for
/// area `app`, which the core form cannot show, so the action stays a link.
fn form_assigned(env: &Env<'_>, child: &str) -> bool {
    env.manifest
        .get("slotAssignments")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .any(|row| {
            matches!(str_of(row, "slot"), Some("form.page" | "form.section"))
                && str_of(row, "area").is_none_or(|area| area == "app")
                && row
                    .get("collection")
                    .and_then(Value::as_str)
                    .is_none_or(|collection| collection == child)
        })
}

/// Every action of the detail's record that the caller sees, with its gates applied (R15, R16),
/// in order. Empty until the record, its definition and (for flows) the launchable flows are read.
pub(crate) fn items(controller: &Controller, env: &Env<'_>, detail: &str) -> Vec<Item> {
    let props = controller.block_props(detail).cloned().unwrap_or_default();
    let Some(collection) = collection_of(&props) else {
        return Vec::new();
    };
    let defs = defs(env, collection, false);
    if defs.is_empty() {
        return Vec::new();
    }
    let (Some((schema, types)), Some(record)) = (
        schema_types(controller, &props),
        record_of(controller, detail),
    ) else {
        return Vec::new();
    };
    let permission = object_permission(env, collection);
    let writable = schema["readOnly"] != Value::Bool(true);
    let inert = controller.preview() || env.read_only;
    let locked = approval_pending(&record)
        .is_some_and(|pending| pending["locked"]["update"] == Value::Bool(true));
    let id = str_of(&record, "id").unwrap_or_default().to_owned();
    let mut shown = Vec::new();
    for def in defs {
        let row = def.row;
        if !visible(
            controller,
            env,
            &schema,
            &types,
            &record,
            str_of(row, "visibleWhen"),
        ) {
            continue;
        }
        let config = row.get("config").cloned().unwrap_or(Value::Null);
        let kind = str_of(row, "kind").unwrap_or_default();
        let mut link = None;
        let mut panel = None;
        let mut values = Map::new();
        let mut flow = None;
        match kind {
            "route" => {
                let Some(route) =
                    str_of(&config, "route").filter(|r| route_listed(env.manifest, r))
                else {
                    continue;
                };
                let Some(params) = resolve(config.get("params").unwrap_or(&Value::Null), &record)
                    .and_then(|params| match params {
                        Value::Object(map) => Some(map),
                        Value::Null => Some(Map::new()),
                        _ => None,
                    })
                else {
                    continue;
                };
                let Some(params) = params
                    .iter()
                    .map(|(name, value)| Some((name.clone(), Value::from(text_of(value)?))))
                    .collect::<Option<Map<String, Value>>>()
                else {
                    continue;
                };
                link = Some(link_with_query(env, Some(route), params, Map::new()));
            }
            "update" => {
                let Some(set) = resolve(config.get("set").unwrap_or(&Value::Null), &record)
                    .and_then(|set| set.as_object().cloned())
                    .filter(|set| !set.is_empty())
                else {
                    continue;
                };
                // A read-only session draws it, inert (R19); its permissions report no write.
                let editable = inert
                    || (writable
                        && permission.edit
                        && set.keys().all(|name| {
                            fields_of(&schema)
                                .iter()
                                .find(|field| name_of(field) == name)
                                .is_some_and(|field| is_editable(field, &schema, env, true))
                        }));
                if !editable {
                    continue;
                }
                values = set;
            }
            "flow" => {
                let Some(name) = str_of(&config, "flow") else {
                    continue;
                };
                let row = controller
                    .launchable_flows_read()
                    .and_then(|rows| rows.iter().find(|row| row["attributes"]["name"] == name));
                let Some(row) = row else {
                    continue;
                };
                flow = Some(row.clone());
            }
            "module" => {
                let action = str_of(&config, "action").unwrap_or_default();
                let first = action.split('.').next().unwrap_or_default();
                let host = env
                    .manifest
                    .get("adapters")
                    .and_then(|adapters| adapters.get("module"))
                    == Some(&Value::Bool(true));
                if !(host && action.contains('.') && !["kn", "shell", "core"].contains(&first)) {
                    continue;
                }
                let Some(parameters) =
                    resolve(config.get("parameters").unwrap_or(&Value::Null), &record).and_then(
                        |parameters| match parameters {
                            Value::Object(map) => Some(map),
                            Value::Null => Some(Map::new()),
                            _ => None,
                        },
                    )
                else {
                    continue;
                };
                values = parameters;
            }
            "create-related" => {
                let (Some(child), Some(field)) =
                    (str_of(&config, "collection"), str_of(&config, "field"))
                else {
                    continue;
                };
                if !inert
                    && (!object_permission(env, child).create
                        || crate::fields::field_visibility(env, child, field) == "HIDDEN")
                {
                    continue;
                }
                let Some((route, params, bound)) = new_route(env, child) else {
                    continue;
                };
                let Some(Value::Object(given)) = resolve(
                    config.get("values").unwrap_or(&Value::Object(Map::new())),
                    &record,
                ) else {
                    continue;
                };
                // Sorted: `serde_json`'s map keeps insertion order when any crate of a build turns
                // `preserve_order` on, and this text is part of the link.
                let mut start: BTreeMap<String, Value> = given.into_iter().collect();
                start.insert(field.to_owned(), Value::from(id.clone()));
                let Ok(start) = serde_json::to_string(&start) else {
                    continue;
                };
                // Where the create form goes after its save: this record, by name, never a URL.
                let back = BTreeMap::from([("collection", collection), ("id", id.as_str())]);
                let Ok(back) = serde_json::to_string(&back) else {
                    continue;
                };
                let query = Map::from_iter([
                    ("values".to_owned(), Value::from(start)),
                    ("returnTo".to_owned(), Value::from(back)),
                ]);
                match bound.filter(|_| !form_assigned(env, child)) {
                    // R15: a press that opens the child's create form in a drawer.
                    Some(mut props) => {
                        let mut controls = props
                            .get("fieldControls")
                            .and_then(Value::as_object)
                            .cloned()
                            .unwrap_or_default();
                        let given: Map<String, Value> =
                            serde_json::from_str::<Value>(query["values"].as_str().unwrap_or("{}"))
                                .ok()
                                .and_then(|value| value.as_object().cloned())
                                .unwrap_or_default();
                        for (name, value) in given {
                            let mut control = controls
                                .get(&name)
                                .and_then(Value::as_object)
                                .cloned()
                                .unwrap_or_default();
                            control.insert("value".to_owned(), value);
                            controls.insert(name, Value::Object(control));
                        }
                        props.insert("fieldControls".to_owned(), Value::Object(controls));
                        panel = Some(props);
                    }
                    None => link = Some(link_with_query(env, Some(route), params, query)),
                }
            }
            "log-activity" => {
                let Some(entry) = record_composer::entry_type_of(&config) else {
                    continue;
                };
                if inert {
                    if !crate::models::entry_form::enabled(&schema, entry) {
                        continue;
                    }
                } else if !record_composer::may_create(env, &schema, collection, entry) {
                    continue;
                }
                let Some(given) = log_values(env, &config, entry, collection, &record) else {
                    continue;
                };
                if !inert
                    && opens_composer(&given)
                    && record_composer::composer_of(controller, env, collection, &id, entry)
                        .is_none()
                {
                    continue;
                }
                values = given;
            }
            _ => continue,
        }
        if link.as_ref().is_some_and(Value::is_null) {
            continue;
        }
        // An entry is not a field write: the lock does not stop it (p8/25 R10).
        let writes = !matches!(kind, "route" | "log-activity");
        let disabled = if inert {
            Some(message(env, "blocks.action.readOnly", &[]))
        } else if locked && writes {
            Some(message(env, "blocks.detail.approvalLocked", &[]))
        } else {
            None
        };
        let label = str_of(row, "label").unwrap_or(def.name);
        shown.push(Item {
            name: def.name.to_owned(),
            label: env
                .message(label, &Map::new())
                .unwrap_or_else(|| label.to_owned()),
            icon: str_of(row, "icon")
                .filter(|icon| !icon.is_empty())
                .map(str::to_owned),
            primary: str_of(row, "placement") == Some("primary"),
            kind: kind.to_owned(),
            // An inert session draws a link item as a plain disabled button.
            link: if inert { None } else { link },
            panel: if inert { None } else { panel },
            disabled,
            values,
            flow,
            config,
            confirm: row.get("confirm").cloned().unwrap_or(Value::Null),
        });
    }
    shown
}

/// One action of a list's selection bar (kn-dev spec p8/26 R8, R9): a `scope: selection` row of
/// kind `update` or `flow`.
pub(crate) struct SelectionAction {
    pub(crate) name: String,
    pub(crate) label: String,
    pub(crate) icon: Option<String>,
    pub(crate) kind: String,
    /// The row's `confirm {title, message}` (message keys or text), or null.
    pub(crate) confirm: Value,
}

/// Whether a value holds a `{"$record": …}` token anywhere: a selection has no record to read.
fn has_record_token(value: &Value) -> bool {
    match value {
        Value::Object(map) => map.contains_key("$record") || map.values().any(has_record_token),
        Value::Array(items) => items.iter().any(has_record_token),
        _ => false,
    }
}

/// The selection actions of `collection` the caller may press (kn-dev spec p8/26 R9), in order
/// (`sortOrder`, then `name`). The server has narrowed the manifest's rows to the caller's profile
/// and the active ones; the core adds what the server cannot know of the session: the caller holds
/// `RUN_BULK_ACTIONS`, an `update` writes only fields the caller may edit (`set` is 1–50 fields),
/// a `flow` is among the caller's launchable flows (empty until they are read). A row with a
/// `visibleWhen`, a `$record` token or a kind that is not `update` or `flow` is not shown: the
/// server refuses to save one (`recordActionScope*`), so it is not a selection action. A
/// read-only session has none.
pub(crate) fn selection_actions(
    controller: &Controller,
    env: &Env<'_>,
    collection: &str,
) -> Vec<SelectionAction> {
    if env.read_only || !crate::models::entry_form::holds(env, "RUN_BULK_ACTIONS") {
        return Vec::new();
    }
    let Some(schema) = controller.schema_of(collection) else {
        return Vec::new();
    };
    let permission = object_permission(env, collection);
    let mut shown = Vec::new();
    for def in defs(env, collection, true) {
        let row = def.row;
        let kind = str_of(row, "kind").unwrap_or_default();
        let config = row.get("config").unwrap_or(&Value::Null);
        if str_of(row, "visibleWhen").is_some_and(|when| !when.trim().is_empty())
            || has_record_token(config)
        {
            continue;
        }
        match kind {
            "update" => {
                let Some(set) = config.get("set").and_then(Value::as_object) else {
                    continue;
                };
                let writable = schema["readOnly"] != Value::Bool(true)
                    && permission.edit
                    && !set.is_empty()
                    && set.len() <= MAX_SET
                    && set.keys().all(|name| {
                        fields_of(schema)
                            .iter()
                            .find(|field| name_of(field) == name)
                            .is_some_and(|field| is_editable(field, schema, env, true))
                    });
                if !writable {
                    continue;
                }
            }
            "flow" => {
                let Some(name) = str_of(config, "flow") else {
                    continue;
                };
                let launchable = controller
                    .launchable_flows_read()
                    .is_some_and(|rows| rows.iter().any(|row| row["attributes"]["name"] == name));
                if !launchable {
                    continue;
                }
            }
            _ => continue,
        }
        let label = str_of(row, "label").unwrap_or(def.name);
        shown.push(SelectionAction {
            name: def.name.to_owned(),
            label: env
                .message(label, &Map::new())
                .unwrap_or_else(|| label.to_owned()),
            icon: str_of(row, "icon")
                .filter(|icon| !icon.is_empty())
                .map(str::to_owned),
            kind: kind.to_owned(),
            confirm: row.get("confirm").cloned().unwrap_or(Value::Null),
        });
    }
    shown
}

/// Whether `collection` has a selection `flow` action, so the list asks for the launchable flows.
pub(crate) fn selection_launches(env: &Env<'_>, collection: &str) -> bool {
    defs(env, collection, true)
        .iter()
        .any(|def| str_of(def.row, "kind") == Some("flow"))
}

/// The items drawn as header buttons: the first [`MAX_PRIMARY`] `primary` ones.
pub(crate) fn primary(items: &[Item]) -> Vec<&Item> {
    items
        .iter()
        .filter(|item| item.primary)
        .take(MAX_PRIMARY)
        .collect()
}

/// The items of the More menu: every item that is not a header button.
pub(crate) fn menu_items(items: &[Item]) -> Vec<&Item> {
    let buttons: Vec<&str> = primary(items)
        .iter()
        .map(|item| item.name.as_str())
        .collect();
    items
        .iter()
        .filter(|item| !buttons.contains(&item.name.as_str()))
        .collect()
}

/// An item as a render model (R21): `key`, `label`, `tone` (`primary` for the first header
/// button, else `neutral`), `busy`, and `icon`, `disabled {reason}` and `link` when there is one.
/// A `link` item has no event: the renderer follows it.
pub(crate) fn item_model(controller: &Controller, detail: &str, item: &Item, tone: &str) -> Value {
    let busy = controller.local(detail, BUSY).and_then(Value::as_str) == Some(item.name.as_str());
    let mut model = object([
        ("key", Value::from(item.name.as_str())),
        ("label", Value::from(item.label.as_str())),
        ("tone", Value::from(tone)),
        ("busy", Value::Bool(busy)),
    ]);
    if let Some(icon) = &item.icon {
        model["icon"] = Value::from(icon.as_str());
    }
    if let Some(reason) = &item.disabled {
        model["disabled"] = object([("reason", Value::from(reason.as_str()))]);
    }
    if let Some(link) = &item.link {
        model["link"] = link.clone();
    }
    model
}

/// The header buttons' models: the first has the `primary` tone.
pub(crate) fn primary_models(controller: &Controller, detail: &str, items: &[Item]) -> Vec<Value> {
    primary(items)
        .into_iter()
        .enumerate()
        .map(|(index, item)| {
            item_model(
                controller,
                detail,
                item,
                if index == 0 { "primary" } else { "neutral" },
            )
        })
        .collect()
}

/// The More menu's data items' models.
pub(crate) fn menu_models(controller: &Controller, detail: &str, items: &[Item]) -> Vec<Value> {
    menu_items(items)
        .into_iter()
        .map(|item| item_model(controller, detail, item, "neutral"))
        .collect()
}

/// A page that has rows for its record's collection reads the caller's launchable flows once,
/// when a row launches a flow (R15).
pub(crate) fn start(controller: &mut Controller, io: &mut Io, env: &Env<'_>, detail: &str) {
    let props = controller.block_props(detail).cloned().unwrap_or_default();
    let Some(collection) = collection_of(&props) else {
        return;
    };
    let launches = defs(env, collection, false)
        .iter()
        .any(|def| str_of(def.row, "kind") == Some("flow"));
    if launches {
        let _ = controller.launchable_flows(io, detail);
    }
}

/// The request a press sends, as the data a confirmation keeps.
fn prepared(
    controller: &Controller,
    detail: &str,
    name: &str,
    method: &str,
    path: String,
    body: Value,
    etag: Option<&Value>,
) -> Value {
    let _ = controller;
    object([
        ("node", Value::from(detail)),
        ("name", Value::from(name)),
        ("method", Value::from(method)),
        ("path", Value::from(path)),
        ("body", body),
        ("etag", etag.cloned().unwrap_or(Value::Null)),
    ])
}

/// A press of the action `name` of the detail's record (header button or menu item). `false`
/// when the detail shows no such action, so the caller may treat the key as a code-registered
/// one. A press while another runs, of a disabled item or of a link item does nothing (R18, R19).
pub(crate) fn press(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    detail: &str,
    name: &str,
) -> bool {
    let items = items(controller, env, detail);
    let Some(item) = items.iter().find(|item| item.name == name) else {
        return false;
    };
    if controller.record_action_inert(io) {
        return true;
    }
    let busy = controller
        .local(detail, BUSY)
        .is_some_and(|busy| !busy.is_null());
    if busy || item.disabled.is_some() || item.link.is_some() {
        return true;
    }
    let (Some(props), Some(record)) = (
        controller.block_props(detail).cloned(),
        record_of(controller, detail),
    ) else {
        return true;
    };
    let collection = collection_of(&props).unwrap_or_default().to_owned();
    let id = str_of(&record, "id").unwrap_or_default().to_owned();
    let etag = controller.local(detail, "etag").cloned();
    if item.kind == "create-related" {
        // R15: the child's create form in a drawer, titled with the action's label.
        if let Some(spec) = item
            .panel
            .as_ref()
            .map(|props| panel_spec(env, detail, &id, item, props))
        {
            controller.open_panel(io, env, spec);
        }
        return true;
    }
    let entry = record_composer::entry_type_of(&item.config);
    if item.kind == "log-activity" && opens_composer(&item.values) {
        if let Some(entry) = entry {
            record_composer::open(controller, io, env, &collection, &id, entry, &item.values);
        }
        return true;
    }
    let request = match item.kind.as_str() {
        "log-activity" => {
            let Some(entry) = entry else {
                return true;
            };
            let request = record_composer::create_request(&collection, &id, entry, &item.values);
            prepared(
                controller,
                detail,
                name,
                "POST",
                request.path,
                request.body.unwrap_or(Value::Null),
                None,
            )
        }
        "update" => {
            let Some((schema, _)) = schema_types(controller, &props) else {
                return true;
            };
            let fields: Vec<Value> = fields_of(&schema)
                .iter()
                .filter(|field| item.values.contains_key(name_of(field)))
                .cloned()
                .collect();
            prepared(
                controller,
                detail,
                name,
                "PATCH",
                format!(
                    "/api/{}/{}",
                    encode_component(&collection),
                    encode_component(&id)
                ),
                record_write::body(&collection, Some(&id), &fields, &item.values),
                etag.as_ref(),
            )
        }
        "flow" => {
            let Some(flow) = item.flow.as_ref().and_then(|flow| flow.get("id")).cloned() else {
                return true;
            };
            let body = object([(
                "data",
                object([
                    ("type", Value::from("flow-runs")),
                    ("attributes", object([("input", Value::Object(Map::new()))])),
                    (
                        "relationships",
                        object([
                            (
                                "flow",
                                object([(
                                    "data",
                                    object([("type", Value::from("flows")), ("id", flow)]),
                                )]),
                            ),
                            (
                                "record",
                                object([(
                                    "data",
                                    object([
                                        ("type", Value::from(collection.as_str())),
                                        ("id", Value::from(id.as_str())),
                                    ]),
                                )]),
                            ),
                        ]),
                    ),
                ]),
            )]);
            prepared(
                controller,
                detail,
                name,
                "POST",
                "/api/flow-runs".into(),
                body,
                None,
            )
        }
        "module" => {
            let action = str_of(&item.config, "action").unwrap_or_default();
            let body = object([(
                "data",
                object([
                    ("type", Value::from("module-action-calls")),
                    (
                        "attributes",
                        object([
                            ("action", Value::from(action)),
                            ("parameters", Value::Object(item.values.clone())),
                            ("idempotencyKey", Value::from(io.uuid())),
                        ]),
                    ),
                    (
                        "relationships",
                        object([(
                            "record",
                            object([(
                                "data",
                                object([
                                    ("type", Value::from(collection.as_str())),
                                    ("id", Value::from(id.as_str())),
                                ]),
                            )]),
                        )]),
                    ),
                ]),
            )]);
            prepared(
                controller,
                detail,
                name,
                "POST",
                "/api/module-action-calls".into(),
                body,
                None,
            )
        }
        _ => return true,
    };
    controller.set_local(io, detail, BUSY, Value::from(name));
    let prompt = confirmation(env, item);
    match prompt {
        Some(prompt) => {
            if !controller.record_action_confirm(io, prompt, request) {
                controller.set_local(io, detail, BUSY, Value::Null);
            }
        }
        None => send(controller, io, &request),
    }
    true
}

/// The composed create panel (kn-dev spec p8/28 R15): a `kn.drawer` node `$drawer` titled with the
/// action's label, holding a `kn.record-form` node `$drawer-form` with the child's props. Neither
/// is part of the stored view.
fn panel_spec(
    env: &Env<'_>,
    detail: &str,
    record: &str,
    item: &Item,
    props: &Map<String, Value>,
) -> crate::controller::PanelSpec {
    let version = |key: &str| {
        env.catalog
            .get(key)
            .and_then(|entry| entry.get("version"))
            .filter(|version| version.is_string())
            .cloned()
            .unwrap_or_else(|| Value::from("1.0.0"))
    };
    let form = object([
        ("id", Value::from(crate::controller::PANEL_FORM)),
        ("componentVersion", version("kn.record-form")),
        ("kind", Value::from("component")),
        ("type", Value::from("kn.record-form")),
        ("props", Value::Object(props.clone())),
        ("slots", Value::Object(Map::new())),
        ("events", Value::Object(Map::new())),
    ]);
    let drawer = object([
        ("id", Value::from(crate::controller::PANEL)),
        ("componentVersion", version("kn.drawer")),
        ("kind", Value::from("component")),
        ("type", Value::from("kn.drawer")),
        (
            "props",
            object([
                ("title", Value::from(item.label.as_str())),
                ("size", Value::from("md")),
            ]),
        ),
        (
            "slots",
            object([("children", Value::Array(vec![form.clone()]))]),
        ),
        ("events", Value::Object(Map::new())),
    ]);
    crate::controller::PanelSpec {
        panel: crate::controller::Panel {
            detail: detail.to_owned(),
            action: item.name.clone(),
            record: record.to_owned(),
        },
        drawer,
        form,
    }
}

/// R18: an address `panel=action:<name>&panelValue=<record id>`. `None` while no detail has read
/// its record; `Some(None)` when one has and the action does not show for that record (ignored);
/// else the panel to open.
pub(crate) fn panel_for_address(
    controller: &Controller,
    env: &Env<'_>,
    name: &str,
    record: &str,
) -> Option<Option<crate::controller::PanelSpec>> {
    let mut read = false;
    for detail in controller.block_nodes() {
        if controller
            .node(&detail)
            .and_then(|node| str_of(node, "type"))
            != Some("kn.record-detail")
        {
            continue;
        }
        let Some(loaded) = record_of(controller, &detail) else {
            continue;
        };
        read = true;
        if str_of(&loaded, "id") != Some(record) {
            continue;
        }
        let items = items(controller, env, &detail);
        if let Some(item) = items.iter().find(|item| item.name == name)
            && let Some(props) = &item.panel
            && item.disabled.is_none()
        {
            return Some(Some(panel_spec(env, &detail, record, item, props)));
        }
    }
    read.then_some(None)
}

/// The composed panel's form saved (R16): the page's record, related lists and sources are read
/// again, as after any record action (p8/23 R18).
pub(crate) fn panel_saved(controller: &mut Controller, io: &mut Io, env: &Env<'_>) {
    let Some(detail) = controller.open_panel_of().map(|panel| panel.detail.clone()) else {
        return;
    };
    let props = controller.block_props(&detail).cloned().unwrap_or_default();
    read(controller, io, env, &detail, &props);
    controller.reread(io);
    controller.collection_changed(io, env, None, None);
}

/// R18: `confirm` when set; for a flow without one, p8/19's launch confirmation with the flow's
/// `displayName`.
fn confirmation(env: &Env<'_>, item: &Item) -> Option<Value> {
    if let Some(text) = str_of(&item.confirm, "message") {
        let title = str_of(&item.confirm, "title").unwrap_or("blocks.action.confirm.title");
        return Some(object([
            ("testId", Value::from("record-action")),
            ("title", Value::from(title)),
            (
                "name",
                Value::from(
                    env.message(text, &Map::new())
                        .unwrap_or_else(|| text.to_owned()),
                ),
            ),
            ("confirm", Value::from("blocks.action.confirm.run")),
            ("cancel", Value::from("blocks.action.confirm.cancel")),
        ]));
    }
    let flow = item.flow.as_ref()?;
    let name = flow["attributes"]["displayName"]
        .as_str()
        .filter(|name| !name.is_empty())
        .or_else(|| flow["attributes"]["name"].as_str())
        .unwrap_or_default();
    Some(object([
        ("testId", Value::from("flow-launch")),
        ("title", Value::from("core.flows.launch.title")),
        ("confirm", Value::from("core.flows.launch.run")),
        ("cancel", Value::from("core.flows.launch.cancel")),
        ("name", Value::from(name)),
    ]))
}

/// Sends a prepared request as the detail's block step; a refused request ends the run.
fn send(controller: &mut Controller, io: &mut Io, prepared: &Value) {
    let detail = str_of(prepared, "node").unwrap_or_default().to_owned();
    let mut request = Request::post(
        str_of(prepared, "path").unwrap_or_default().to_owned(),
        prepared["body"].clone(),
        REQUEST_TIMEOUT_MS,
    );
    request.method = if str_of(prepared, "method") == Some("PATCH") {
        "PATCH"
    } else {
        "POST"
    };
    if str_of(prepared, "path") == Some("/api/record-entries") {
        for header in ["Content-Type", "Accept"] {
            request
                .headers
                .insert(header.into(), Value::from(crate::controller::JSON_API));
        }
    }
    if let Some(etag) = prepared["etag"].as_str() {
        request.headers.insert("If-Match".into(), Value::from(etag));
    }
    if !controller.block_http(io, &detail, STEP, request) {
        controller.set_local(io, &detail, BUSY, Value::Null);
    }
}

/// The user's answer to a record action's confirmation.
pub(crate) fn confirmed(controller: &mut Controller, io: &mut Io, yes: bool, prepared: Value) {
    if yes {
        send(controller, io, &prepared);
    } else {
        let detail = str_of(&prepared, "node").unwrap_or_default().to_owned();
        controller.set_local(io, &detail, BUSY, Value::Null);
    }
}

fn toast(io: &mut Io, severity: &str, text: String) {
    io.push(object([
        ("kind", Value::from("toast")),
        ("severity", Value::from(severity)),
        ("text", Value::from(text)),
    ]));
}

/// The run's request answered (R18).
pub(crate) fn answered(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    reply: &Reply,
) {
    controller.set_local(io, node, BUSY, Value::Null);
    let props = controller.block_props(node).cloned().unwrap_or_default();
    // A module call answers `200` with its outcome: an `error` one is a refusal.
    let module_error = reply
        .ok_body()
        .map(|body| &body["data"]["attributes"])
        .filter(|attributes| attributes["outcome"] == "error")
        .map(|attributes| {
            str_of(&attributes["error"], "name")
                .map(str::to_owned)
                .unwrap_or_default()
        });
    if let (Some(_), None) = (reply.ok_body(), &module_error) {
        toast(io, "success", message(env, "blocks.action.done", &[]));
        record_composer::notice(io, env, reply);
        read(controller, io, env, node, &props);
        controller.reread(io);
        controller.collection_changed(io, env, None, None);
        return;
    }
    if let Some(name) = module_error {
        let text = (!name.is_empty())
            .then(|| env.message(&format!("module.errors.{name}"), &Map::new()))
            .flatten()
            .unwrap_or_else(|| message(env, "blocks.action.failed", &[]));
        toast(io, "error", text);
        return;
    }
    match record_write::save_error(reply) {
        SaveError::Stale => controller.set_local(io, node, "conflict", Value::Bool(true)),
        _ => {
            let text = str_of(&error_of(reply), "detail")
                .map(str::to_owned)
                .unwrap_or_else(|| message(env, "blocks.action.failed", &[]));
            toast(io, "error", text);
        }
    }
}

#[cfg(test)]
mod tests;
