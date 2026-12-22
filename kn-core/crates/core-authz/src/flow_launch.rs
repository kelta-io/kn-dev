//! **Member flow launches** (kn-dev spec p8/19; a security path, rule 10): a flow's author names
//! the profiles that may launch it (`trigger.config.launchers`, R1), and a member without
//! `MANAGE_WORKFLOWS` launches it about one record (R5–R12) and reads only their own run,
//! projected (R18, R19).
//!
//! - [`launchable`] is R7's one rule, behind the launch ([`decide`]) and the read
//!   (`GET /{slug}/api/launchable-flows`, R14). [`reach`] says what a caller reaches by it.
//! - [`decide`] is the member launch, asked by [`crate::records::CedarPermission`] only where the
//!   bundle refuses the caller's create of `flow-runs`: R6 (no retry, no mode, no test run), R8
//!   (a delegated request's delegation side holds `MANAGE_WORKFLOWS`), R7 (the flow's row, read
//!   `FOR SHARE` in the launch's transaction), R9 (no undeclared input), R10 (a readable record of
//!   the trigger's collection), R11 (`recordAccess: edit`: the record's update admission, which
//!   kn-core's launch route computed as the caller and handed over as [`LAUNCH_RECORD_EDITABLE`])
//!   and R12 (the per-user cap, counted under a per-user advisory lock; a run a bulk job launched,
//!   `flow_run.bulk_job_id`, is not counted, kn-dev spec p8/26 R19).
//! - The routes [`list`] and [`one`] serve R14's resource; every answer is `private, no-store`.

use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse as _, Response};
use core_identity_data::me::Principal;
use core_metadata::store::Record;
use core_metadata::{FieldError, InputOnly, WriteError};
use core_settings::api::RequestHead;
use kn_db::TenantTx;
use kn_jsonapi::{ErrorObject, INVALID_QUERY, LinkBuilder, Policy, QueryParams, Source};
use serde_json::{Map, Value, json};
use uuid::Uuid;

use crate::api::AuthzState;
use crate::compiler::Input;
use crate::error::{ApiError, document};

/// The permission that launches, retries and reads every run (spec p3/03).
pub const MANAGE_WORKFLOWS: &str = "MANAGE_WORKFLOWS";
/// The run collection.
pub const FLOW_RUNS: &str = "flow-runs";
/// The resource type of R14.
pub const LAUNCHABLE_FLOWS: &str = "launchable-flows";
/// The trigger type whose config may hold `launchers` (R1).
pub const MANUAL: &str = "manual";
/// The input-only value kn-core's launch route sets beside `launchRecord`: whether the caller
/// may update the record the launch names (R11, the update admission of an empty `PATCH`).
pub const LAUNCH_RECORD_EDITABLE: &str = "launchRecordEditable";
/// The input-only value of the record the launch names, as the caller read it (spec p3/07 C9;
/// `core_flow_runs::hooks::LAUNCH_RECORD`, which this crate does not depend on).
pub const LAUNCH_RECORD: &str = "launchRecord";
/// R12's setting.
pub const MAX_ACTIVE_KEY: &str = "flows.launch.max-active-per-user";
/// R12's seeded default.
pub const DEFAULT_MAX_ACTIVE: u64 = 10;
/// R12's refusal.
pub const FLOW_LAUNCH_LIMIT: &str = "FLOW_LAUNCH_LIMIT";
/// R9's constraint.
pub const INPUT_NOT_ALLOWED: &str = "inputNotAllowed";
/// R11's `meta.reason`.
pub const RECORD_ACCESS: &str = "recordAccess";
/// The advisory lock class of a user's launches (`knfl`, R12).
const LOCK_CLASS: i32 = 0x6b6e_666c;

/// A flow as R7 and R14 read it.
#[derive(Clone, Debug, PartialEq, sqlx::FromRow)]
pub struct FlowRow {
    /// The flow's id.
    pub id: Uuid,
    /// The flow's name.
    pub name: String,
    /// The flow's display name.
    pub display_name: String,
    /// The flow's description.
    pub description: Option<String>,
    /// Whether the flow is active.
    pub active: bool,
    /// The flow's trigger.
    pub trigger: Value,
    /// The flow's input schema.
    pub input_schema: Option<Value>,
}

impl FlowRow {
    /// The trigger's collection, when it names one.
    pub fn collection(&self) -> Option<&str> {
        self.trigger.pointer("/config/collection").and_then(Value::as_str)
    }
}

/// R7's read of the launched flow: its current row, held until the launch commits.
const FLOW_FOR_SHARE: &str = "SELECT id, name, display_name, description, active, trigger, input_schema \
     FROM flow WHERE tenant_id = $1 AND id = $2 FOR SHARE";
/// R14's read of one flow.
const FLOW_BY_ID: &str = "SELECT id, name, display_name, description, active, trigger, input_schema \
     FROM flow WHERE tenant_id = $1 AND id = $2";
/// R14's read of the active flows, by name when the list names one.
const ACTIVE_FLOWS: &str = "SELECT id, name, display_name, description, active, trigger, input_schema \
     FROM flow WHERE tenant_id = $1 AND active AND ($2::text IS NULL OR name = $2)";

/// What a launcher of a flow must be allowed to do to the record (R3).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RecordAccess {
    /// The caller may update the record (the default).
    Edit,
    /// Reading the record is enough.
    Read,
}

/// A `manual` trigger's `launchers` (R1).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Launchers {
    /// The profiles that may launch the flow, by name.
    pub profiles: Vec<String>,
    /// What a launch needs of its record.
    pub record_access: RecordAccess,
}

/// The `launchers` of `trigger`: `None` for a trigger of another type or one with none.
pub fn launchers(trigger: &Value) -> Option<Launchers> {
    if trigger.get("type").and_then(Value::as_str) != Some(MANUAL) {
        return None;
    }
    let launchers = trigger.pointer("/config/launchers")?;
    let profiles = launchers
        .get("profiles")?
        .as_array()?
        .iter()
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect();
    let record_access = match launchers.get("recordAccess").and_then(Value::as_str) {
        Some("read") => RecordAccess::Read,
        _ => RecordAccess::Edit,
    };
    Some(Launchers {
        profiles,
        record_access,
    })
}

/// What a caller reaches by R7 (R14: a `MANAGE_WORKFLOWS` holder every active flow).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Reach {
    /// Every active flow.
    All,
    /// The active `manual` flows whose `launchers.profiles` names this profile.
    Profile(String),
    /// Nothing.
    Nothing,
}

/// What `principal` reaches by the bundle's `input`. A delegated request reaches anything only
/// when its delegation side holds `MANAGE_WORKFLOWS` (R8); its user side is then the caller's own
/// profile, by name, or every flow when both sides hold `MANAGE_WORKFLOWS`.
pub fn reach(input: &Input, principal: &Principal) -> Reach {
    if let Some(delegation) = principal.delegation {
        let side = input
            .profiles
            .get(&delegation.profile_id)
            .is_some_and(|profile| profile.permissions.contains(MANAGE_WORKFLOWS));
        if !side {
            return Reach::Nothing;
        }
    }
    if crate::delegated::holds(input, principal, MANAGE_WORKFLOWS) {
        return Reach::All;
    }
    match &principal.profile_name {
        Some(profile) => Reach::Profile(profile.clone()),
        None => Reach::Nothing,
    }
}

/// **R7's one rule**: whether a caller of `reach` may launch `flow` now. The launch ([`decide`])
/// and the read ([`list`], [`one`]) both ask it.
pub fn launchable(reach: &Reach, flow: &FlowRow) -> Option<RecordAccess> {
    if !flow.active {
        return None;
    }
    match reach {
        Reach::Nothing => None,
        Reach::All => Some(launchers(&flow.trigger).map_or(RecordAccess::Edit, |l| l.record_access)),
        Reach::Profile(profile) => {
            let launchers = launchers(&flow.trigger)?;
            launchers
                .profiles
                .iter()
                .any(|named| named == profile)
                .then_some(launchers.record_access)
        }
    }
}

fn forbidden() -> WriteError {
    WriteError::Forbidden(crate::records::forbidden_detail("create", FLOW_RUNS))
}

fn is_set(body: &Record, field: &str) -> bool {
    body.get(field).is_some_and(|value| !value.is_null())
}

/// **The member launch** (R6–R12), in the launch's transaction, for `principal` whose bundle
/// refused the create of `flow-runs`. `reach` is [`reach`] in the bundle the write was admitted
/// at; `input` the write's input-only values; `cap` R12's setting. Answers `Ok` when the launch
/// may go on to the run's own hooks.
///
/// # Errors
/// `403 FORBIDDEN` (R6, R7, R8; R11 with `meta.reason` `recordAccess`), `400` (R9, R10), `404`
/// (R10), `429 FLOW_LAUNCH_LIMIT` (R12), `500` on a database error.
pub async fn decide(
    tx: &mut TenantTx<'_>,
    principal: &Principal,
    reach: &Reach,
    body: &Record,
    input: Option<&InputOnly>,
    prefixes: &core_model::Prefixes,
    cap: u64,
) -> Result<(), WriteError> {
    // R6: a retry acts as another run's actor and a test run runs an inactive flow.
    if is_set(body, "retryOf") || is_set(body, "mode") || body.get("test").and_then(Value::as_bool) == Some(true) {
        return Err(forbidden());
    }
    // R8: a delegated request without the delegation side reaches nothing.
    if *reach == Reach::Nothing {
        return Err(forbidden());
    }
    // R7: one answer for an unknown, inactive, other-type or not-naming flow.
    let Some(flow_id) = body
        .get("flow")
        .and_then(Value::as_str)
        .and_then(|id| Uuid::parse_str(id).ok())
    else {
        return Err(forbidden());
    };
    let flow: Option<FlowRow> = sqlx::query_as(FLOW_FOR_SHARE)
        .bind(tx.tenant().as_uuid())
        .bind(flow_id)
        .fetch_optional(tx.conn())
        .await?;
    let Some(flow) = flow else {
        return Err(forbidden());
    };
    let Some(access) = launchable(reach, &flow) else {
        return Err(forbidden());
    };
    // R9: a flow with no input schema admits only `{}` from a launcher.
    if flow.input_schema.is_none()
        && let Some(sent) = body.get("input").filter(|input| !input.is_null())
        && sent.as_object().is_none_or(|object| !object.is_empty())
    {
        return Err(WriteError::Validation(vec![FieldError::new(
            "input",
            INPUT_NOT_ALLOWED,
            "the flow declares no input schema, so a launcher's input is {}",
        )]));
    }
    // R10: a launcher's run is about a record of the trigger's collection they read.
    let Some(named) = body.get("record").and_then(Value::as_str) else {
        return Err(WriteError::Validation(vec![FieldError::new(
            "record",
            "required",
            "a launcher's run names the record it is about",
        )]));
    };
    let Some(collection) = flow.collection() else {
        return Err(forbidden());
    };
    if body.get("collection").and_then(Value::as_str) != Some(collection) {
        return Err(WriteError::Validation(vec![FieldError::new(
            "record",
            "reference",
            format!("the flow runs against records of {collection}"),
        )]));
    }
    let wire_id = prefixes.wire(collection, named);
    let read = input
        .and_then(|input| input.get(LAUNCH_RECORD))
        .is_some_and(|value| value.expose().get("id").and_then(Value::as_str) == Some(wire_id.as_str()));
    if !read {
        return Err(WriteError::NotFound);
    }
    // R11: `recordAccess: edit` needs the record's update admission, as the caller.
    if access == RecordAccess::Edit {
        let editable = input
            .and_then(|input| input.get(LAUNCH_RECORD_EDITABLE))
            .is_some_and(|value| {
                let value = value.expose();
                value.get("id").and_then(Value::as_str) == Some(wire_id.as_str())
                    && value.get("editable").and_then(Value::as_bool) == Some(true)
            });
        if !editable {
            return Err(WriteError::Denied {
                detail: "The flow's launchers must be allowed to edit the record".into(),
                meta: Map::from_iter([("reason".to_owned(), json!(RECORD_ACCESS))]),
            });
        }
    }
    // R12: the caller's active runs, counted under their own lock so two launches cannot pass.
    sqlx::query("SELECT pg_advisory_xact_lock($1, hashtext($2::text))")
        .bind(LOCK_CLASS)
        .bind(principal.user_id.to_string())
        .execute(tx.conn())
        .await?;
    let active: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM flow_run WHERE tenant_id = $1 AND actor_id = $2 AND actor_source = 'CALLER' \
           AND NOT test AND parent_run_id IS NULL AND bulk_job_id IS NULL \
           AND status IN ('QUEUED', 'RUNNING', 'WAITING')",
    )
    .bind(tx.tenant().as_uuid())
    .bind(principal.user_id)
    .fetch_one(tx.conn())
    .await?;
    if u64::try_from(active).unwrap_or(u64::MAX) >= cap {
        return Err(WriteError::Capped {
            code: FLOW_LAUNCH_LIMIT,
            detail: format!("You have {cap} runs that have not finished; launch again when one ends"),
            meta: Map::from_iter([("limit".to_owned(), json!(cap))]),
        });
    }
    Ok(())
}

/// The list's query (R15): `filter[name][eq]`, `sort`, cursor pages and the sparse fieldset.
pub(crate) const LIST: Policy = Policy::new().cursor().sort().filter().fields();
/// One flow's query (R15): the sparse fieldset only.
pub(crate) const ONE: Policy = Policy::new().fields();
/// `page[size]`'s default and bounds (R15).
pub const DEFAULT_PAGE_SIZE: usize = 50;
/// The most flows of one page.
pub const MAX_PAGE_SIZE: usize = 200;
/// The attributes of R14, in their served order.
pub const ATTRIBUTES: [&str; 5] = ["name", "displayName", "description", "collection", "inputSchema"];

fn invalid(parameter: &str, detail: &str) -> ApiError {
    ApiError::from(
        ErrorObject::new(StatusCode::BAD_REQUEST, INVALID_QUERY, detail)
            .with_source(Source::Parameter(parameter.to_owned())),
    )
}

fn not_found() -> ApiError {
    ApiError::new(StatusCode::NOT_FOUND, "NOT_FOUND", "Flow not found")
}

/// Every answer, errors included, is `private, no-store` (R15).
fn answer(result: Result<Response, ApiError>) -> Response {
    crate::views::no_store(
        result.unwrap_or_else(|error| error.into_response()),
        "private, no-store",
    )
}

/// The sort keys R15 admits.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Sort {
    Name,
    DisplayName,
}

/// A list's parameters (R15).
#[derive(Clone, Debug, PartialEq, Eq)]
struct ListQuery {
    name: Option<String>,
    sort: Sort,
    descending: bool,
    size: usize,
    after: Option<Uuid>,
    fields: Option<Vec<String>>,
}

fn fields_of(value: &str, parameter: &str) -> Result<Vec<String>, ApiError> {
    let names: Vec<String> = value.split(',').map(str::to_owned).collect();
    if let Some(unknown) = names.iter().find(|name| !ATTRIBUTES.contains(&name.as_str())) {
        return Err(invalid(
            parameter,
            &format!("launchable-flows has no attribute {unknown}"),
        ));
    }
    Ok(names)
}

fn list_query(query: &QueryParams, flow_id: impl Fn(&str) -> Option<Uuid>) -> Result<ListQuery, ApiError> {
    let mut parsed = ListQuery {
        name: None,
        sort: Sort::Name,
        descending: false,
        size: DEFAULT_PAGE_SIZE,
        after: None,
        fields: None,
    };
    for (name, value) in query.pairs() {
        match name.as_str() {
            "filter[name][eq]" => {
                if value.is_empty() || value.contains(',') {
                    return Err(invalid(name, "filter[name][eq] takes one flow name"));
                }
                parsed.name = Some(value.clone());
            }
            "sort" => {
                (parsed.sort, parsed.descending) = match value.as_str() {
                    "name" => (Sort::Name, false),
                    "-name" => (Sort::Name, true),
                    "displayName" => (Sort::DisplayName, false),
                    "-displayName" => (Sort::DisplayName, true),
                    _ => return Err(invalid(name, "sort is name or displayName, either way")),
                };
            }
            "page[size]" => {
                parsed.size = value
                    .parse::<usize>()
                    .ok()
                    .filter(|size| (1..=MAX_PAGE_SIZE).contains(size))
                    .ok_or_else(|| invalid(name, "page[size] is an integer from 1 to 200"))?;
            }
            "page[after]" => {
                parsed.after = Some(flow_id(value).ok_or_else(|| invalid(name, "page[after] is a flow id"))?);
            }
            "fields[launchable-flows]" => parsed.fields = Some(fields_of(value, name)?),
            _ => return Err(invalid(name, "This parameter is not supported here")),
        }
    }
    Ok(parsed)
}

fn one_query(query: &QueryParams) -> Result<Option<Vec<String>>, ApiError> {
    let mut fields = None;
    for (name, value) in query.pairs() {
        match name.as_str() {
            "fields[launchable-flows]" => fields = Some(fields_of(value, name)?),
            _ => return Err(invalid(name, "This parameter is not supported here")),
        }
    }
    Ok(fields)
}

/// R14's resource of `flow`: five attributes, `links.self`, nothing else.
fn resource(flow: &FlowRow, id: &str, links: &LinkBuilder, fields: Option<&[String]>) -> Value {
    let mut attributes = Map::new();
    let wanted = |name: &str| fields.is_none_or(|fields| fields.iter().any(|f| f == name));
    if wanted("name") {
        attributes.insert("name".into(), json!(flow.name));
    }
    if wanted("displayName") {
        let display = if flow.display_name.is_empty() {
            &flow.name
        } else {
            &flow.display_name
        };
        attributes.insert("displayName".into(), json!(display));
    }
    if wanted("description") {
        attributes.insert("description".into(), json!(flow.description));
    }
    if wanted("collection")
        && let Some(collection) = flow.collection()
    {
        attributes.insert("collection".into(), json!(collection));
    }
    if wanted("inputSchema")
        && let Some(schema) = &flow.input_schema
    {
        attributes.insert("inputSchema".into(), schema.clone());
    }
    json!({
        "type": LAUNCHABLE_FLOWS,
        "id": id,
        "attributes": attributes,
        "links": {"self": links.path(&["launchable-flows", id])},
    })
}

/// The caller and what they reach (R15: a guest is `401`; R8's two sides).
async fn open(state: &AuthzState, head: &RequestHead) -> Result<(crate::caller::Caller, Reach), ApiError> {
    let caller = state.auth.signed_in(head).await?;
    let authorization = state
        .authorization
        .as_ref()
        .ok_or_else(|| ApiError::busy(&"authorization snapshot unavailable"))?;
    let reach = authorization
        .with_input(caller.tenant.id, |input| reach(input, &caller.principal))
        .ok_or_else(|| ApiError::busy(&"authorization snapshot unavailable"))?;
    Ok((caller, reach))
}

/// `GET /{slug}/api/launchable-flows` (R14, R15).
pub(crate) async fn list(
    State(state): State<AuthzState>,
    head: RequestHead,
    Path(slug): Path<String>,
    query: QueryParams,
) -> Response {
    answer(list_flows(&state, &head, &slug, &query).await)
}

async fn list_flows(
    state: &AuthzState,
    head: &RequestHead,
    slug: &str,
    query: &QueryParams,
) -> Result<Response, ApiError> {
    let parsed = list_query(query, |id| launchable_id(state, id))?;
    let (caller, reach) = open(state, head).await?;
    let mut tx = state
        .db
        .begin_tenant(
            &caller.tenant.scope(),
            kn_db::NodeBinding::root("core-authz:flow_launch"),
        )
        .await?;
    let rows: Vec<FlowRow> = match reach {
        Reach::Nothing => Vec::new(),
        _ => sqlx::query_as(ACTIVE_FLOWS)
            .bind(caller.tenant.id.as_uuid())
            .bind(parsed.name.as_deref())
            .fetch_all(tx.conn())
            .await
            .map_err(|e| ApiError::internal(&e))?,
    };
    tx.commit().await?;
    let mut rows: Vec<FlowRow> = rows
        .into_iter()
        .filter(|flow| launchable(&reach, flow).is_some())
        .collect();
    let key = |flow: &FlowRow| match parsed.sort {
        Sort::Name => flow.name.clone(),
        Sort::DisplayName => flow.display_name.clone(),
    };
    rows.sort_by(|a, b| {
        key(a)
            .cmp(&key(b))
            .then_with(|| a.name.cmp(&b.name))
            .then_with(|| a.id.cmp(&b.id))
    });
    if parsed.descending {
        rows.reverse();
    }
    let start = match parsed.after {
        None => 0,
        Some(after) => {
            rows.iter()
                .position(|flow| flow.id == after)
                .ok_or_else(|| invalid("page[after]", "page[after] names no listed flow"))?
                + 1
        }
    };
    let links = LinkBuilder::new(slug);
    let page: Vec<&FlowRow> = rows.iter().skip(start).take(parsed.size).collect();
    let more = rows.len() > start + page.len();
    let fields = parsed.fields.as_deref();
    let data: Vec<Value> = page
        .iter()
        .map(|flow| resource(flow, &state.pipeline.wire_id("flows", flow.id), &links, fields))
        .collect();
    let base = links.path(&["launchable-flows"]);
    let mut kept = Vec::new();
    if let Some(name) = &parsed.name {
        kept.push(format!("filter[name][eq]={name}"));
    }
    if query.pairs().iter().any(|(name, _)| name == "sort") {
        let sign = if parsed.descending { "-" } else { "" };
        let key = match parsed.sort {
            Sort::Name => "name",
            Sort::DisplayName => "displayName",
        };
        kept.push(format!("sort={sign}{key}"));
    }
    if let Some(fields) = &parsed.fields {
        kept.push(format!("fields[launchable-flows]={}", fields.join(",")));
    }
    let next = match (more, page.last()) {
        (true, Some(last)) => {
            let mut parts = kept.clone();
            parts.push(format!("page[size]={}", parsed.size));
            parts.push(format!("page[after]={}", state.pipeline.wire_id("flows", last.id)));
            Value::String(format!("{base}?{}", parts.join("&")))
        }
        _ => Value::Null,
    };
    let own = if kept.is_empty() {
        base.clone()
    } else {
        format!("{base}?{}", kept.join("&"))
    };
    let body = json!({"data": data, "links": {"self": own, "next": next}});
    Ok(document(StatusCode::OK, body))
}

/// `GET /{slug}/api/launchable-flows/{id}` (R14, R15): an unknown id and a flow the caller may
/// not launch are one `404`.
pub(crate) async fn one(
    State(state): State<AuthzState>,
    head: RequestHead,
    Path((slug, id)): Path<(String, String)>,
    query: QueryParams,
) -> Response {
    answer(one_flow(&state, &head, &slug, &id, &query).await)
}

// R14's projection carries the same id as the underlying flow, so its clients can launch
// it directly. Keep accepting the previous projection prefix and bare id on these reads.
fn launchable_id(state: &AuthzState, text: &str) -> Option<Uuid> {
    state
        .pipeline
        .stored_id("flows", text)
        .or_else(|| state.pipeline.stored_id(LAUNCHABLE_FLOWS, text))
        .or_else(|| Uuid::try_parse(text).ok())
}

async fn one_flow(
    state: &AuthzState,
    head: &RequestHead,
    slug: &str,
    id: &str,
    query: &QueryParams,
) -> Result<Response, ApiError> {
    let fields = one_query(query)?;
    let (caller, reach) = open(state, head).await?;
    let id = launchable_id(state, id).ok_or_else(not_found)?;
    let mut tx = state
        .db
        .begin_tenant(
            &caller.tenant.scope(),
            kn_db::NodeBinding::root("core-authz:flow_launch"),
        )
        .await?;
    let flow: Option<FlowRow> = sqlx::query_as(FLOW_BY_ID)
        .bind(caller.tenant.id.as_uuid())
        .bind(id)
        .fetch_optional(tx.conn())
        .await
        .map_err(|e| ApiError::internal(&e))?;
    tx.commit().await?;
    let flow = flow
        .filter(|flow| launchable(&reach, flow).is_some())
        .ok_or_else(not_found)?;
    let links = LinkBuilder::new(slug);
    let id = state.pipeline.wire_id("flows", flow.id);
    let body = json!({"data": resource(&flow, &id, &links, fields.as_deref()), "links": {"self": links.path(&["launchable-flows", &id])}});
    Ok(document(StatusCode::OK, body))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    fn flow(active: bool, trigger: Value) -> FlowRow {
        FlowRow {
            id: Uuid::now_v7(),
            name: "send-quote".into(),
            display_name: "Send quote".into(),
            description: None,
            active,
            trigger,
            input_schema: None,
        }
    }

    fn manual(profiles: &[&str], access: Option<&str>) -> Value {
        let mut launchers = json!({"profiles": profiles});
        if let Some(access) = access {
            launchers["recordAccess"] = json!(access);
        }
        json!({"type": "manual", "config": {"collection": "quotes", "launchers": launchers}})
    }

    /// R7, R14: the launch and the read ask one rule; it reads `launchers` of an active `manual`
    /// flow only, by the caller's profile, and every active flow for a `MANAGE_WORKFLOWS` holder.
    #[test]
    fn one_rule_for_launch_and_read() {
        let rep = Reach::Profile("Sales Rep".into());
        let agent = Reach::Profile("Support Agent".into());
        let named = flow(true, manual(&["Sales Rep"], None));
        assert_eq!(launchable(&rep, &named), Some(RecordAccess::Edit));
        assert_eq!(launchable(&agent, &named), None);
        assert_eq!(launchable(&Reach::Nothing, &named), None);
        assert_eq!(launchable(&Reach::All, &named), Some(RecordAccess::Edit));
        let read = flow(true, manual(&["Sales Rep"], Some("read")));
        assert_eq!(launchable(&rep, &read), Some(RecordAccess::Read));
        let inactive = flow(false, manual(&["Sales Rep"], None));
        assert_eq!(launchable(&rep, &inactive), None);
        assert_eq!(launchable(&Reach::All, &inactive), None);
        let bare = flow(true, json!({"type": "manual", "config": {"collection": "quotes"}}));
        assert_eq!(launchable(&rep, &bare), None);
        assert_eq!(launchable(&Reach::All, &bare), Some(RecordAccess::Edit));
        let record = flow(
            true,
            json!({"type": "record", "config": {"collection": "quotes", "launchers": {"profiles": ["Sales Rep"]}}}),
        );
        assert_eq!(launchable(&rep, &record), None);
    }

    /// R15: the list admits its five parameters and nothing else.
    #[test]
    fn list_parameters_are_closed() {
        let query = |pairs: &[(&str, &str)]| {
            let text: Vec<String> = pairs.iter().map(|(k, v)| format!("{k}={v}")).collect();
            kn_jsonapi::admit(
                Some(&text.join("&")),
                &Policy::new().cursor().sort().filter().fields().include(),
            )
            .unwrap()
        };
        let parsed = list_query(
            &query(&[
                ("filter[name][eq]", "send-quote"),
                ("sort", "-displayName"),
                ("page[size]", "2"),
                ("fields[launchable-flows]", "name,inputSchema"),
            ]),
            |id| Uuid::try_parse(id).ok(),
        )
        .unwrap();
        assert_eq!(parsed.name.as_deref(), Some("send-quote"));
        assert_eq!(
            (parsed.sort, parsed.descending, parsed.size),
            (Sort::DisplayName, true, 2)
        );
        for refused in [
            ("filter[collection][eq]", "quotes"),
            ("sort", "description"),
            ("page[size]", "201"),
            ("page[after]", "nope"),
            ("fields[launchable-flows]", "definition"),
            ("include", "versions"),
        ] {
            let error = list_query(&query(&[refused]), |id| Uuid::try_parse(id).ok()).unwrap_err();
            assert_eq!(error.status(), StatusCode::BAD_REQUEST, "{refused:?}");
        }
        assert!(one_query(&query(&[("sort", "name")])).is_err());
    }
}
