//! The owner's routes (kn-dev spec p11/06 R1 to R7, R21 to R23): `/{slug}/api/report-schedules`, and
//! `POST /{slug}/api/report-schedule-previews`, which says when a schedule would run and how many it
//! reaches. **Security path.** What a run asks again is asked here first, so that a schedule that
//! could never send is not saved.

use std::collections::{BTreeMap, BTreeSet};

use axum::extract::{FromRef, Path, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse as _, Response};
use bytes::Bytes;
use core_api::Gate as _;
use core_api::body::Target;
use core_api::error::{ApiError, Context};
use core_api::records::{API_ACCESS, PAGE_SIZE_DEFAULT, PAGE_SIZE_MAX_HTTP, context, query_params};
use core_authz::RecordGate;
use core_authz::records::Identity;
use core_calendars::Limits;
use core_calendars::slots::{Effective, OnNonWorkingDay, local_date};
use core_metadata::Actor;
use core_metadata::store::Tx;
use core_query::{Page, PageLimits};
use core_settings::api::RequestHead;
use jiff::Timestamp;
use kn_db::TenantTx;
use kn_jsonapi::{Policy, Source};
use kn_outbox::PendingReceipt;
use kn_service::{RequestId, Routes};
use kn_settings::{Settings, View};
use serde_json::{Map, Value, json};
use uuid::Uuid;

use super::super::contents::{self, EXPORT_REPORTS, Format};
use super::super::extension::{PUBLISH_REPORTS, SHARE_REPORTS};
use super::super::rules::REPORTS;
use super::super::runs::{commit, write};
use super::super::{Definition, Ready, Records, Sent, ai, answered, broken, created, internal, malformed, member};
use super::super::{no_report, ready, refused, rules, sent};
use super::form::{ATTRIBUTES, Attach, Data, Form, Recipient, Slots, What, domain, no_such_recipient, unfit};
use super::recipients::{self, Owner, Report};
use super::store::{self, Kept, Place, Schedule};
use super::{MAX_PER_USER, MAX_RECIPIENTS, MIN_INTERVAL, PREVIEWS, SCHEDULES, SEND_REPORT_COPIES};
use super::{chats, domains, is_portal, no_schedule, parsed};
use crate::documents::Documents;

const PATH: &str = "/{slug}/api/report-schedules";
const ONE_PATH: &str = "/{slug}/api/report-schedules/{id}";
const PREVIEWS_PATH: &str = "/{slug}/api/report-schedule-previews";
const COPY_SCHEDULED: &str = "report.copy-scheduled";
/// The request a person approved for an assistant carries it (p8/06).
const PLAN: &str = "kn-operation-plan";

pub(super) fn add<S>(routes: Routes<S>) -> Routes<S>
where
    S: Clone + Send + Sync + 'static,
    Records: FromRef<S>,
    Documents: FromRef<S>,
{
    routes
        .get_api(PATH, &const { Policy::new().page().filter() }, list)
        .post_api(PATH, &Policy::NONE, create)
        .get_api(ONE_PATH, &Policy::NONE, one)
        .patch_api(ONE_PATH, &Policy::NONE, change)
        .delete_api(ONE_PATH, &Policy::NONE, remove)
        .post_api(PREVIEWS_PATH, &Policy::NONE, preview)
}

// ---- What the lists of this module share ------------------------------------------------------

fn invalid(parameter: &str, detail: &str) -> ApiError {
    ApiError::new(StatusCode::BAD_REQUEST, "INVALID_QUERY", detail).with_source(Source::Parameter(parameter.to_owned()))
}

/// The page and the filters of a list, of which `filters` may stand.
pub(super) fn asked(
    head: &RequestHead,
    view: &View,
    filters: &[&'static str],
) -> Result<(Page, BTreeMap<&'static str, String>), ApiError> {
    let params = query_params(head);
    let (mut number, mut size, mut named) = (None, None, BTreeMap::new());
    for (key, value) in &params {
        match key.as_str() {
            "page[number]" => number = Some(value.as_str()),
            "page[size]" => size = Some(value.as_str()),
            other => {
                let Some(filter) = filters.iter().find(|filter| **filter == other) else {
                    return Err(invalid(other, &format!("{other} is not a parameter of this route")));
                };
                named.insert(*filter, value.clone());
            }
        }
    }
    let limits = PageLimits {
        default_size: view.u64_or(PAGE_SIZE_DEFAULT, 20),
        max_size: view.u64_or(PAGE_SIZE_MAX_HTTP, 200),
    };
    Ok((Page::parse(number, size, &limits), named))
}

/// The offset and the limit of `page`.
pub(super) fn window(page: &Page) -> (i64, i64) {
    let offset = page.number.saturating_sub(1).saturating_mul(page.size);
    (
        i64::try_from(offset).unwrap_or(i64::MAX),
        i64::try_from(page.size).unwrap_or(i64::MAX),
    )
}

/// The filters as the links of a list repeat them.
pub(super) fn repeated(named: &BTreeMap<&'static str, String>) -> Vec<(String, String)> {
    named
        .iter()
        .map(|(key, value)| ((*key).to_owned(), value.clone()))
        .collect()
}

/// The stored id a filter names.
pub(super) fn filtered(
    named: &BTreeMap<&'static str, String>,
    filter: &str,
    read: impl FnOnce(&str) -> Option<Uuid>,
) -> Result<Option<Uuid>, ApiError> {
    match named.get(filter) {
        None => Ok(None),
        Some(text) => read(text)
            .map(Some)
            .ok_or_else(|| invalid(filter, "This is not the id of one.")),
    }
}

/// The caller's own read, once they may use the API.
pub(super) async fn reading<'s>(state: &'s Records, identity: &Identity, kind: &str) -> Result<TenantTx<'s>, ApiError> {
    let gate = state.gate();
    let mut tx = state
        .db()
        .begin_tenant_read(&gate.scope(identity), gate.binding(identity))
        .await
        .map_err(|error| ApiError::busy(&error.to_string()))?;
    let caller = gate.caller(identity, &mut tx).await?;
    if !gate.permission_result(&caller, API_ACCESS)? {
        return Err(ApiError::forbidden("read", kind));
    }
    Ok(tx)
}

// ---- GET --------------------------------------------------------------------------------------

async fn list(State(state): State<Records>, request_id: RequestId, head: RequestHead) -> Response {
    let ctx = context(request_id, &head, state.settings());
    answered(&state, &ctx, many(&state, &ctx, &head)).await
}

async fn many(state: &Records, ctx: &Context, head: &RequestHead) -> Result<Response, ApiError> {
    let (identity, user, view) = member(state, head).await?;
    let (page, named) = asked(head, &view, &["filter[report]"])?;
    let report = filtered(&named, "filter[report]", |id| state.stored_id(REPORTS, id))?;
    let mut tx = reading(state, &identity, SCHEDULES).await?;
    let failed = |error: sqlx::Error| internal(&error);
    let (rows, total) = store::all(&mut tx, user, report, window(&page)).await.map_err(failed)?;
    let ids: Vec<Uuid> = rows.iter().map(|row| row.id).collect();
    let mut recipients = store::named(&mut tx, &ids).await.map_err(failed)?;
    let data = rows
        .iter()
        .map(|row| row.resource(state, ctx, &recipients.remove(&row.id).unwrap_or_default()))
        .collect();
    let path = ctx.links.path(&[SCHEDULES]);
    let total = u64::try_from(total).unwrap_or(0);
    let document = core_api::jsonapi::paged(&path, data, total, &page, &repeated(&named));
    Ok(ctx.document(StatusCode::OK, &document))
}

/// The schedule `id` of `user` as a document's `data`.
async fn resource(
    state: &Records,
    ctx: &Context,
    tx: &mut TenantTx<'_>,
    id: Uuid,
    user: Uuid,
) -> Result<Value, ApiError> {
    let row = store::own(tx, id, user).await?;
    let mut named = store::named(tx, &[id]).await.map_err(|error| internal(&error))?;
    Ok(row.resource(state, ctx, &named.remove(&id).unwrap_or_default()))
}

async fn one(
    State(state): State<Records>,
    request_id: RequestId,
    head: RequestHead,
    Path((_, id)): Path<(String, String)>,
) -> Response {
    let ctx = context(request_id, &head, state.settings());
    let work = async {
        let (identity, user, _) = member(&state, &head).await?;
        let mut tx = reading(&state, &identity, SCHEDULES).await?;
        let data = resource(&state, &ctx, &mut tx, parsed(&id)?, user).await?;
        Ok(ctx.document(StatusCode::OK, &json!({"data": data})))
    };
    answered(&state, &ctx, work).await
}

// ---- What is checked --------------------------------------------------------------------------

/// Who saves, and how.
struct Saver<'a> {
    identity: &'a Identity,
    user: Uuid,
    view: &'a View,
    /// Whether they say that they read what a copy does, and say it themself (R23).
    confirms: bool,
    /// What they agreed to before.
    agreed: Option<&'a [u8]>,
    /// Whom the schedule named before: only a new name is refused for what it cannot open.
    before: &'a [Recipient],
}

/// What a sound schedule is stored with.
struct Checked {
    confirmed: Option<Vec<u8>>,
    /// Whether rows of records go with it.
    records: bool,
    /// Whether they must still confirm it.
    waits: bool,
}

fn lacks(permission: &str, detail: &str) -> ApiError {
    let meta = Map::from_iter([("permission".to_owned(), json!(permission))]);
    ApiError::new(StatusCode::FORBIDDEN, "FORBIDDEN", detail).with_meta(meta)
}

/// Which datasets the files of `attach` need, or which of them names none.
pub(super) fn csv_fits(attach: &[Attach], keys: &[String]) -> Result<(), ApiError> {
    for (place, file) in attach.iter().enumerate() {
        let fits = match &file.dataset {
            Some(key) => keys.contains(key),
            None => file.kind() != Some(Format::Csv) || keys.len() == 1,
        };
        if !fits {
            return Err(ApiError::new(
                StatusCode::BAD_REQUEST,
                "reportDataset",
                "A CSV is of one dataset of the report: name it.",
            )
            .with_source(Source::Pointer(format!("/data/attributes/attach/{place}/dataset"))));
        }
    }
    Ok(())
}

/// Whether the report that is `ready` can be sent as `what` says: its values, its condition and its
/// files.
pub(super) fn fits(ready: &Ready<'_, RecordGate>, what: &What) -> Result<(), ApiError> {
    let sound = ready.checked.sound.as_ref().ok_or_else(broken)?;
    core_reporting::admits(sound, &what.parameters, None, &ready.facts).map_err(refused)?;
    if let Some(condition) = &what.condition {
        let (definition, _) = core_reporting::model::read(&ready.definition);
        condition.fits(&definition).map_err(|misfit| unfit(misfit.member()))?;
    }
    csv_fits(&what.attach, &sound.keys())
}

/// The title and the owner of `report`.
pub(super) async fn of_report(tx: &mut TenantTx<'_>, report: Uuid) -> Result<(String, Report), ApiError> {
    let row: Option<(String, Option<Uuid>)> =
        sqlx::query_as("SELECT display_name, owner_id FROM report WHERE tenant_id = $1 AND id = $2")
            .bind(tx.tenant().as_uuid())
            .bind(report)
            .fetch_optional(tx.conn())
            .await
            .map_err(|error| internal(&error))?;
    let (title, owner) = row.ok_or_else(no_report)?;
    Ok((title, Report { id: report, owner }))
}

/// Whether the caller of `ready` keeps `report`, so that they know whom it is shared with.
fn keeps(ready: &Ready<'_, RecordGate>, user: Uuid, report: Report) -> Result<bool, ApiError> {
    match report.owner {
        Some(owner) => Ok(owner == user),
        None => Ok(ready.session.tx.is_root()
            && ready
                .session
                .gate
                .permission_result(&ready.session.caller, PUBLISH_REPORTS)?),
    }
}

/// Everything a run asks about a schedule of `report`, asked as its owner now.
async fn checked(state: &Records, saver: &Saver<'_>, report: Uuid, form: &Form) -> Result<Checked, ApiError> {
    let (user, view) = (saver.user, saver.view);
    let zone = super::super::zone_of(&form.time_zone).map(|zone| (form.time_zone.clone(), zone));
    let saved = Definition::Saved(report);
    let mut ready = ready(state, saver.identity.clone(), user, view, saved, zone, SCHEDULES).await?;
    if is_portal(&ready.session.caller) {
        return Err(ApiError::forbidden("create", SCHEDULES));
    }
    fits(&ready, &form.what)?;
    let (title, report) = of_report(&mut ready.session.tx, report).await?;
    may_name(&mut ready, user, report, form).await?;
    if form.data == Data::Own {
        cannot_open(state, &mut ready, saver, report, form).await?;
        return Ok(Checked {
            confirmed: None,
            records: false,
            waits: false,
        });
    }
    let records = copies_allowed(&ready, &form.what)?;
    let agreed = super::copies::hash(&title, &ready.hash, &form.what, &form.recipients);
    let is_agreed = saver.confirms || saver.agreed == Some(agreed.as_slice());
    Ok(Checked {
        confirmed: is_agreed.then_some(agreed),
        records,
        waits: !is_agreed,
    })
}

/// The permissions of a copy and its files (R21), as the caller of `ready`; whether rows of records
/// are in it.
pub(super) fn copies_allowed(ready: &Ready<'_, RecordGate>, what: &What) -> Result<bool, ApiError> {
    let holds = |permission: &str| ready.session.gate.permission_result(&ready.session.caller, permission);
    if !holds(SEND_REPORT_COPIES)? {
        return Err(lacks(
            SEND_REPORT_COPIES,
            "You need permission to send figures from your own access to others.",
        ));
    }
    if !holds(EXPORT_REPORTS)? {
        return Err(lacks(
            EXPORT_REPORTS,
            "You need permission to take reports out as files.",
        ));
    }
    let mut records = false;
    for file in &what.attach {
        let format = file.kind().ok_or_else(|| ApiError::internal(&"a file of no format"))?;
        records |= contents::choose(ready, format, file.dataset.as_deref())?.records;
    }
    Ok(records)
}

/// Whether the caller may send to those the form names (R2, R25, R26).
async fn may_name(ready: &mut Ready<'_, RecordGate>, user: Uuid, report: Report, form: &Form) -> Result<(), ApiError> {
    if form.recipients.iter().all(|one| *one == Recipient::User(user)) {
        return Ok(());
    }
    if !ready
        .session
        .gate
        .permission_result(&ready.session.caller, SHARE_REPORTS)?
    {
        return Err(lacks(
            SHARE_REPORTS,
            "You need permission to share reports to send one to others.",
        ));
    }
    let tx = &mut ready.session.tx;
    if let Some(place) = recipients::not_nameable(tx, user, &form.recipients).await?.first() {
        return Err(no_such_recipient(*place, "There is nobody with this id to send to."));
    }
    let known = chats(tx).await.map_err(|error| internal(&error))?;
    let allowed = domains(&ready.session.view);
    for (place, recipient) in form.recipients.iter().enumerate() {
        match recipient {
            Recipient::Address(_) if form.data == Data::Own => {
                return Err(no_such_recipient(place, "Only a copy can go to an outside address."));
            }
            Recipient::Address(address) if !allowed.iter().any(|one| one == domain(address)) => {
                return Err(ApiError::new(
                    StatusCode::BAD_REQUEST,
                    "reportCopyDomain",
                    "Reports cannot be mailed to this domain. An administrator can add it.",
                )
                .with_source(Source::Pointer(format!("/data/attributes/recipients/{place}/address"))));
            }
            Recipient::Chat(target) if !known.contains(target) => {
                return Err(no_such_recipient(
                    place,
                    "The workspace has no chat channel of this name.",
                ));
            }
            Recipient::Chat(_) if form.data == Data::Own && report.owner.is_some_and(|owner| owner != user) => {
                return Err(no_such_recipient(
                    place,
                    "Only a report of your own or of the workspace can be posted to a chat channel.",
                ));
            }
            _ => {}
        }
    }
    Ok(())
}

/// R3: refuses people who are named now and cannot open the report, to whoever keeps it.
async fn cannot_open(
    state: &Records,
    ready: &mut Ready<'_, RecordGate>,
    saver: &Saver<'_>,
    report: Report,
    form: &Form,
) -> Result<(), ApiError> {
    if !keeps(ready, saver.user, report)? {
        return Ok(());
    }
    let new: Vec<Recipient> = form
        .recipients
        .iter()
        .filter(|one| !saver.before.contains(one))
        .cloned()
        .collect();
    let closed = closed(state, saver.identity, saver.user, report, &new).await?;
    if closed.is_empty() {
        return Ok(());
    }
    let ids: Vec<String> = closed.into_iter().map(|user| state.wire_id("users", user)).collect();
    Err(ApiError::new(
        StatusCode::CONFLICT,
        "REPORT_RECIPIENT_CANNOT_OPEN",
        "Some of these people can't open this report. Share it with them first.",
    )
    .with_meta(Map::from_iter([("recipients".to_owned(), json!(ids))])))
}

/// The people named in `recipients` themselves who cannot open `report`. Where they work is read
/// across the workspace, as a run does; only ids the caller gave come out.
async fn closed(
    state: &Records,
    identity: &Identity,
    user: Uuid,
    report: Report,
    recipients: &[Recipient],
) -> Result<Vec<Uuid>, ApiError> {
    let named: Vec<Recipient> = recipients
        .iter()
        .filter(|one| matches!(one, Recipient::User(id) if *id != user))
        .cloned()
        .collect();
    if named.is_empty() {
        return Ok(Vec::new());
    }
    let mut tx = workspace(state, identity).await?;
    let owner = Owner {
        user,
        node: tx.node(),
        assignment: None,
    };
    let most = named.len() as u64;
    let people = recipients::reached(&mut tx, owner, &named, most)
        .await
        .map_err(|error| internal(&error))?;
    let mut out = Vec::new();
    for person in people {
        if let Some(id) = person.user()
            && !recipients::opens(state, &mut tx, &person, report).await?
        {
            out.push(id);
        }
    }
    Ok(out)
}

/// The whole workspace, to look up where people work and how many they are: who works where is no
/// secret of a node, and nothing of a record is read here.
pub(super) async fn workspace<'s>(state: &'s Records, identity: &Identity) -> Result<TenantTx<'s>, ApiError> {
    let binding = kn_db::NodeBinding::root("kn-core:reports/schedules");
    state
        .db()
        .begin_tenant_read(&state.gate().scope(identity), binding)
        .await
        .map_err(|error| ApiError::busy(&error.to_string()))
}

// ---- When -------------------------------------------------------------------------------------

/// The next `most` times of `form`, with its calendar; `400` for a calendar that is not there.
async fn times(
    tx: &mut TenantTx<'_>,
    settings: &Settings,
    form: &Form,
    slots: &Slots,
    most: usize,
) -> Result<Vec<Timestamp>, ApiError> {
    let now = Timestamp::now();
    let mode = OnNonWorkingDay::parse(&form.on_non_working_day).unwrap_or(OnNonWorkingDay::Run);
    let next = |after: Timestamp| slots.schedule.next_after(after, &slots.zone);
    let Some(calendar) = &form.calendar else {
        return Ok(std::iter::successors(next(now), |slot| next(*slot))
            .take(most)
            .collect());
    };
    let no_calendar = || {
        ApiError::new(
            StatusCode::BAD_REQUEST,
            "reference",
            "There is no calendar with this key.",
        )
        .with_source(Source::Pointer("/data/attributes/calendar".to_owned()))
    };
    let exists: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM calendar WHERE tenant_id = $1 AND key = $2)")
        .bind(tx.tenant().as_uuid())
        .bind(calendar)
        .fetch_one(tx.conn())
        .await
        .map_err(|error| internal(&error))?;
    if !exists {
        return Err(no_calendar());
    }
    if mode == OnNonWorkingDay::Run {
        return Ok(std::iter::successors(next(now), |slot| next(*slot))
            .take(most)
            .collect());
    }
    let limits = Limits::of(settings, tx.tenant()).await;
    let (mut days, mut out, mut cursor) = (BTreeSet::new(), Vec::new(), now);
    // Each round reads three slots on; a year of days off in a row gives up.
    for _ in 0..120 {
        let Some(first) = next(cursor) else { break };
        let events =
            core_jobs::clock::calendar_events(tx, limits, calendar, mode, &slots.schedule, &slots.zone, first, cursor)
                .await
                .map_err(|error| internal(&error))?
                .ok_or_else(no_calendar)?;
        for (at, effect) in events {
            if at > now && matches!(effect, Effective::Run(_)) && days.insert(local_date(&slots.zone, at)) {
                out.push(at);
            }
        }
        if out.len() >= most {
            break;
        }
        cursor = (0..3).try_fold(cursor, |at, _| next(at)).unwrap_or(cursor);
    }
    out.sort();
    out.truncate(most);
    Ok(out)
}

// ---- POST, PATCH, DELETE ----------------------------------------------------------------------

fn named_report(state: &Records, sent: &Sent) -> Result<Uuid, ApiError> {
    let report = sent
        .named
        .get("report")
        .ok_or_else(|| malformed("/data/relationships/report", "Name the report to send."))?;
    state.stored_id(REPORTS, report).ok_or_else(no_report)
}

/// Whether the caller says that they read what a copy does. An assistant's plan never says it for
/// them (R31): a person confirms on the page.
fn confirms(head: &RequestHead, attributes: &Map<String, Value>) -> Result<bool, ApiError> {
    match attributes.get("confirmed") {
        None => Ok(false),
        Some(Value::Bool(true)) => Ok(!head.headers.contains_key(PLAN)),
        Some(_) => Err(malformed("/data/attributes/confirmed", "This is true, or not there.")),
    }
}

pub(super) fn unconfirmed() -> ApiError {
    ApiError::new(
        StatusCode::CONFLICT,
        "REPORT_COPY_UNCONFIRMED",
        "Confirm that this sends figures from your records to people who may not be able to open them.",
    )
}

/// R24's event of a copy that is agreed to.
async fn scheduled(
    documents: &Documents,
    tx: &mut TenantTx<'_>,
    user: Uuid,
    (report, schedule): (Uuid, Uuid),
    form: &Form,
    records: bool,
) -> Result<PendingReceipt, ApiError> {
    let count = |wanted: fn(&Recipient) -> bool| form.recipients.iter().filter(|one| wanted(one)).count();
    let details = json!({
        "schedule": schedule,
        "people": count(|one| matches!(one, Recipient::User(_))),
        "groups": count(|one| matches!(one, Recipient::Profile(_) | Recipient::Node { .. })),
        "addresses": count(|one| matches!(one, Recipient::Address(_))),
        "channels": count(|one| matches!(one, Recipient::Chat(_))),
        "domains": domains_of(form.recipients.iter().filter_map(|one| match one {
            Recipient::Address(address) => Some(address.as_str()),
            _ => None,
        })),
        "records": records,
    });
    audit(documents, tx, user, COPY_SCHEDULED, report, schedule, &details).await
}

/// The domains of `addresses`, each once.
pub(super) fn domains_of<'a>(addresses: impl Iterator<Item = &'a str>) -> Vec<&'a str> {
    addresses.map(domain).collect::<BTreeSet<_>>().into_iter().collect()
}

/// One event about `report`, by `user`: what a schedule does, its owner does.
pub(super) async fn audit(
    documents: &Documents,
    tx: &mut TenantTx<'_>,
    user_id: Uuid,
    name: &str,
    report: Uuid,
    about: Uuid,
    details: &Value,
) -> Result<PendingReceipt, ApiError> {
    let failed = |error: &dyn std::fmt::Display| ApiError::internal(&error.to_string());
    let tenant_id = tx.tenant();
    let actor = Actor::User {
        tenant_id,
        user_id,
        via: None,
        credential: None,
    };
    let event = core_metadata::audit::builder(name, &actor, Some(&about.to_string()), None)
        .target(Some(rules::target(report)))
        .details(details)
        .build()
        .map_err(|error| failed(&error))?;
    let queue = documents
        .emitter
        .audit()
        .ok_or_else(|| ApiError::internal(&"report schedules need the audit queue"))?;
    kn_audit::enqueue(queue, tx, event)
        .await
        .map_err(|error| failed(&error))
}

async fn create(
    State(documents): State<Documents>,
    request_id: RequestId,
    head: RequestHead,
    bytes: Bytes,
) -> Response {
    let ctx = context(request_id, &head, documents.records.settings());
    answered(&documents.records, &ctx, insert(&documents, &ctx, &head, &bytes)).await
}

async fn insert(documents: &Documents, ctx: &Context, head: &RequestHead, bytes: &[u8]) -> Result<Response, ApiError> {
    let state = &documents.records;
    let (identity, user, view) = member(state, head).await?;
    ai::in_person(&identity)?;
    let sent = sent(bytes, Target::Create(SCHEDULES), ATTRIBUTES, &[("report", REPORTS)])?;
    let report = named_report(state, &sent)?;
    let mut form = Form::new(user);
    form.take(state, &sent.attributes)?;
    let slots = form.slots(view.u64_or(MIN_INTERVAL, 15))?;
    let saver = Saver {
        identity: &identity,
        user,
        view: &view,
        confirms: confirms(head, &sent.attributes)?,
        agreed: None,
        before: &[],
    };
    let checked = checked(state, &saver, report, &form).await?;
    let is_planned = head.headers.contains_key(PLAN);
    if checked.waits && !is_planned {
        return Err(unconfirmed());
    }
    let gate = state.gate();
    let mut tx = write(state, &identity).await?;
    gate.lock_caller(&identity, &mut tx).await?;
    let tenant = tx.tenant().as_uuid();
    core_metadata::store::advisory_lock(&mut Tx::Tenant(&mut tx), &format!("report-schedules/{tenant}/{user}")).await?;
    let used: i64 = sqlx::query_scalar("SELECT count(*) FROM report_schedule WHERE tenant_id = $1 AND owner_id = $2")
        .bind(tenant)
        .bind(user)
        .fetch_one(tx.conn())
        .await
        .map_err(|error| internal(&error))?;
    let most = rules::limit(&view, MAX_PER_USER, 20);
    if used >= most {
        return Err(
            core_metadata::quota::exceeded(MAX_PER_USER, "Report schedules of one person", most, used, None).into(),
        );
    }
    let next = times(&mut tx, state.settings(), &form, &slots, 1).await?;
    let place = ai::place(state, &mut tx, &identity, user).await?;
    let place = Place {
        report,
        owner: user,
        node: place.node(),
        assignment: place.assignment(),
    };
    // A copy an assistant drafted waits, whatever the plan said, until its owner looks at it.
    let paused = match (checked.waits, form.active) {
        (true, _) => Some("copyChanged"),
        (false, false) => Some("byOwner"),
        (false, true) => None,
    };
    let id = Uuid::now_v7();
    let kept = Kept {
        form: &form,
        confirmed: checked.confirmed,
        paused,
        next: next.first().copied(),
    };
    let stored = store::insert(&mut tx, id, &place, &kept).await;
    if !stored.map_err(|error| internal(&error))? {
        return Err(no_report());
    }
    let mut pending = Vec::new();
    if kept.confirmed.is_some() {
        pending.push(scheduled(documents, &mut tx, user, (report, id), &form, checked.records).await?);
    }
    let data = resource(state, ctx, &mut tx, id, user).await?;
    finish(documents, tx, pending).await?;
    let location = data["links"]["self"].as_str().map(HeaderValue::from_str);
    let mut response = ctx.document(StatusCode::CREATED, &json!({"data": data}));
    if let Some(Ok(location)) = location {
        response.headers_mut().insert(header::LOCATION, location);
    }
    Ok(response)
}

/// Commits with the events written.
pub(super) async fn finish(
    documents: &Documents,
    tx: TenantTx<'_>,
    pending: Vec<PendingReceipt>,
) -> Result<(), ApiError> {
    documents
        .emitter
        .outbox()
        .commit(tx, pending)
        .await
        .map_err(|error| ApiError::busy(&error.to_string()))?;
    Ok(())
}

async fn change(
    State(documents): State<Documents>,
    request_id: RequestId,
    head: RequestHead,
    Path((_, id)): Path<(String, String)>,
    bytes: Bytes,
) -> Response {
    let ctx = context(request_id, &head, documents.records.settings());
    answered(&documents.records, &ctx, update(&documents, &ctx, &head, &id, &bytes)).await
}

fn stopped() -> ApiError {
    ApiError::new(
        StatusCode::CONFLICT,
        "REPORT_SCHEDULE_STOPPED",
        "An administrator stopped this schedule.",
    )
}

/// Refuses to start or send what an administrator stopped (R24).
pub(super) fn not_stopped(row: &Schedule) -> Result<(), ApiError> {
    if row.is_stopped() { Err(stopped()) } else { Ok(()) }
}

async fn update(
    documents: &Documents,
    ctx: &Context,
    head: &RequestHead,
    id: &str,
    bytes: &[u8],
) -> Result<Response, ApiError> {
    let state = &documents.records;
    let (identity, user, view) = member(state, head).await?;
    ai::in_person(&identity)?;
    let sent = sent(bytes, Target::Update(SCHEDULES, id), ATTRIBUTES, &[])?;
    let given = &sent.attributes;
    if given.is_empty() {
        return Err(malformed("/data/attributes", "Name what to change."));
    }
    let id = parsed(id)?;
    let (row, before) = {
        let mut tx = reading(state, &identity, SCHEDULES).await?;
        let row = store::own(&mut tx, id, user).await?;
        let before = store::recipients(&mut tx, id).await.map_err(|error| internal(&error))?;
        (row, before)
    };
    let mut form = row.form(before.clone());
    form.take(state, given)?;
    let starts = given.get("active") == Some(&Value::Bool(true));
    if starts {
        not_stopped(&row)?;
    }
    let confirms = confirms(head, given)?;
    // Pausing and naming always work, also for a schedule whose report or whose people are gone.
    let only_says = given.keys().all(|key| matches!(key.as_str(), "active" | "name")) && !starts;
    let (confirmed, records, waits) = if only_says {
        (row.confirmed.clone(), false, false)
    } else {
        let saver = Saver {
            identity: &identity,
            user,
            view: &view,
            confirms,
            agreed: row.confirmed.as_deref(),
            before: &before,
        };
        let checked = checked(state, &saver, row.report_id, &form).await?;
        (checked.confirmed, checked.records, checked.waits)
    };
    let is_planned = head.headers.contains_key(PLAN);
    if waits && !is_planned {
        return Err(unconfirmed());
    }
    let slots = if only_says {
        None
    } else {
        Some(form.slots(view.u64_or(MIN_INTERVAL, 15))?)
    };
    let gate = state.gate();
    let mut tx = write(state, &identity).await?;
    gate.lock_caller(&identity, &mut tx).await?;
    // Read again under its lock: an administrator may have stopped it since.
    sqlx::query("SELECT 1 FROM report_schedule WHERE tenant_id = $1 AND id = $2 FOR UPDATE")
        .bind(tx.tenant().as_uuid())
        .bind(id)
        .execute(tx.conn())
        .await
        .map_err(|error| internal(&error))?;
    let now = store::own(&mut tx, id, user).await?;
    if starts {
        not_stopped(&now)?;
    }
    let confirming = confirms && now.paused_reason.as_deref() == Some("copyChanged") && !given.contains_key("active");
    let paused = if now.is_stopped() {
        Some("stoppedByAdmin".to_owned())
    } else if waits {
        Some("copyChanged".to_owned())
    } else if starts || confirming {
        None
    } else if given.get("active") == Some(&Value::Bool(false)) {
        Some(now.paused_reason.clone().unwrap_or_else(|| "byOwner".to_owned()))
    } else {
        now.paused_reason.clone()
    };
    let next = match &slots {
        Some(slots) => times(&mut tx, state.settings(), &form, slots, 1)
            .await?
            .first()
            .copied(),
        None => None,
    };
    let agreed = confirmed.is_some() && confirmed != now.confirmed;
    let kept = Kept {
        form: &form,
        confirmed,
        paused: paused.as_deref(),
        next,
    };
    let failed = |error: sqlx::Error| internal(&error);
    if only_says {
        store::say(&mut tx, id, &kept).await.map_err(failed)?;
    } else {
        store::update(&mut tx, id, &kept).await.map_err(failed)?;
    }
    let mut pending = Vec::new();
    if agreed {
        pending.push(scheduled(documents, &mut tx, user, (row.report_id, id), &form, records).await?);
    }
    let data = resource(state, ctx, &mut tx, id, user).await?;
    finish(documents, tx, pending).await?;
    Ok(ctx.document(StatusCode::OK, &json!({"data": data})))
}

async fn remove(
    State(state): State<Records>,
    request_id: RequestId,
    head: RequestHead,
    Path((_, id)): Path<(String, String)>,
) -> Response {
    let ctx = context(request_id, &head, state.settings());
    let work = async {
        let (identity, user, _) = member(&state, &head).await?;
        ai::in_person(&identity)?;
        let id = parsed(&id)?;
        drop(reading(&state, &identity, SCHEDULES).await?);
        let mut tx = write(&state, &identity).await?;
        state.gate().lock_caller(&identity, &mut tx).await?;
        // Its runs go with it, one under way too. Who stopped it is kept (R19).
        let gone = store::delete(&mut tx, id, user).await;
        if !gone.map_err(|error| internal(&error))? {
            return Err(no_schedule());
        }
        commit(tx).await?;
        Ok(StatusCode::NO_CONTENT.into_response())
    };
    answered(&state, &ctx, work).await
}

// ---- POST /api/report-schedule-previews -------------------------------------------------------

async fn preview(State(state): State<Records>, request_id: RequestId, head: RequestHead, bytes: Bytes) -> Response {
    let ctx = context(request_id, &head, state.settings());
    answered(&state, &ctx, previewed(&state, &ctx, &head, &bytes)).await
}

async fn previewed(state: &Records, ctx: &Context, head: &RequestHead, bytes: &[u8]) -> Result<Response, ApiError> {
    let (identity, user, view) = member(state, head).await?;
    ai::in_person(&identity)?;
    let allowed = ["cron", "timeZone", "calendar", "onNonWorkingDay", "data", "recipients"];
    let sent = sent(bytes, Target::Create(PREVIEWS), &allowed, &[("report", REPORTS)])?;
    let report = named_report(state, &sent)?;
    let mut form = Form::new(user);
    form.take(state, &sent.attributes)?;
    let slots = form.slots(view.u64_or(MIN_INTERVAL, 15))?;
    let saved = Definition::Saved(report);
    let mut ready = ready(state, identity.clone(), user, &view, saved, None, PREVIEWS).await?;
    if is_portal(&ready.session.caller) {
        return Err(ApiError::forbidden("create", PREVIEWS));
    }
    let (_, report) = of_report(&mut ready.session.tx, report).await?;
    may_name(&mut ready, user, report, &form).await?;
    let next = times(&mut ready.session.tx, state.settings(), &form, &slots, 3).await?;
    let keeps = form.data == Data::Own && keeps(&ready, user, report)?;
    let owner = Owner {
        user,
        node: ready.session.tx.node(),
        assignment: None,
    };
    drop(ready);
    let people = {
        let mut tx = workspace(state, &identity).await?;
        let most = view.u64_or(MAX_RECIPIENTS, 200);
        recipients::reached(&mut tx, owner, &form.recipients, most)
            .await
            .map_err(|error| internal(&error))?
            .len()
    };
    let mut answer = json!({
        "next": next.iter().map(Timestamp::to_string).collect::<Vec<_>>(),
        "people": people,
    });
    if keeps {
        let closed = closed(state, &identity, user, report, &form.recipients).await?;
        let mut tx = reading(state, &identity, PREVIEWS).await?;
        let names = super::runs::names(&mut tx, &closed)
            .await
            .map_err(|error| internal(&error))?;
        answer["cannotOpen"] = closed
            .iter()
            .map(|user| json!({"id": state.wire_id("users", *user), "name": names.get(user)}))
            .collect();
    }
    Ok(created(ctx, PREVIEWS, &answer))
}
