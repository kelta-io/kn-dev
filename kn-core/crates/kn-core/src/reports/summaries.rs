//! Summaries (kn-dev spec p11/03 R30, R31, R37): the facts of a live run, sealed in the summary's
//! row in its reader's name, and `GET /{slug}/api/report-summaries/{id}`. [`super::summarizing`]'s
//! job writes the words from those facts and nothing else. **Security path.**

use axum::extract::{FromRef, Path, State};
use axum::http::StatusCode;
use axum::response::Response;
use core_api::Gate as _;
use core_api::error::{ApiError, Context};
use core_api::records::context;
use core_authz::RecordGate;
use core_authz::records::{Identity, RecordCaller};
use core_metadata::message_templates::TENANT_LOCALE;
use core_reporting::facts::{Gathered, Rules};
use core_settings::api::RequestHead;
use kn_jobs::NewJob;
use kn_jsonapi::Policy;
use kn_service::{RequestId, Routes};
use kn_settings::View;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use uuid::Uuid;

use super::ai::{self, Ai, Kind};
use super::rules::RUNS;
use super::runs::{commit, fingerprint, write};
use super::{Definition, Ready, Records, answered, internal, member, ready, summarizing};
use crate::form_documents::seal::{REPORT_SUMMARY, Sealer};

const ONE_PATH: &str = "/{slug}/api/report-summaries/{id}";
/// The type.
pub(super) const SUMMARIES: &str = "report-summaries";
/// The earlier summaries a new one is compared with.
const COMPARED: i64 = 50;

pub(super) fn add<S>(routes: Routes<S>) -> Routes<S>
where
    S: Clone + Send + Sync + 'static,
    Records: FromRef<S>,
{
    routes.get_api(ONE_PATH, &Policy::NONE, one)
}

/// What makes two summaries the same (R37). It is compared as it is, inside the sealed value.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Basis {
    pub(super) gathered: Gathered,
    pub(super) title: String,
    /// The report's own instructions, and the workspace's.
    pub(super) report_instructions: String,
    pub(super) instructions: String,
    pub(super) language: String,
    pub(super) model: String,
    pub(super) prompt: i64,
}

/// What `report_summary.content` seals.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Content {
    pub(super) basis: Basis,
    pub(super) today: String,
    /// The milliseconds worked on it before a wait.
    pub(super) spent: u64,
    pub(super) parts: Option<Vec<Value>>,
}

/// A summary to be made with a run: what is known before the figures are.
pub(super) struct Plan {
    pub(super) rules: Rules,
    basis: Basis,
    today: String,
    fingerprint: Vec<u8>,
}

/// The same with the run's facts.
pub(super) struct Noted {
    basis: Basis,
    today: String,
    fingerprint: Vec<u8>,
}

impl Plan {
    /// `None` when there is nothing to say.
    pub(super) fn noted(self, gathered: Gathered) -> Option<Noted> {
        if gathered.facts.is_empty() {
            return None;
        }
        Some(Noted {
            basis: Basis { gathered, ..self.basis },
            today: self.today,
            fingerprint: self.fingerprint,
        })
    }
}

impl Noted {
    /// What the words are made from, and the day they are written.
    pub(super) fn told(self) -> (Basis, String) {
        (self.basis, self.today)
    }
}

/// Whether the report `report` gets a summary for the reader of `ready` (R15, R29, R30), and how.
pub(super) async fn plan(
    ready: &mut Ready<'_, RecordGate>,
    view: &View,
    report: Uuid,
    assignment: Option<Uuid>,
) -> Result<Option<Plan>, ApiError> {
    let settings = Ai::of(view);
    let own = ready.definition["summary"].clone();
    let is_portal = matches!(&ready.session.caller, RecordCaller::User(principal) if principal.user_type == "PORTAL");
    if own["enabled"] != Value::Bool(true) || is_portal || !settings.on(Kind::Summary) {
        return Ok(None);
    }
    if ai::model_output(&mut ready.session.tx, &settings.model)
        .await?
        .is_none()
    {
        return Ok(None);
    }
    let title: String = sqlx::query_scalar("SELECT display_name FROM report WHERE tenant_id = $1 AND id = $2")
        .bind(ready.session.tx.tenant().as_uuid())
        .bind(report)
        .fetch_one(ready.session.tx.conn())
        .await
        .map_err(|error| internal(&error))?;
    let locale = ready.session.asks().own("locale").await?;
    let locale = locale.unwrap_or_else(|| view.get_or(TENANT_LOCALE, "en-US".to_owned()));
    let datasets = own["datasets"].as_array();
    let datasets = datasets.map(|keys| keys.iter().filter_map(|key| key.as_str().map(str::to_owned)).collect());
    let clock = &ready.facts.clock;
    let today = clock.now.to_zoned(clock.zone.clone()).date().to_string();
    Ok(Some(Plan {
        rules: settings.rules(datasets),
        basis: Basis {
            gathered: Gathered::default(),
            title,
            report_instructions: own["instructions"].as_str().unwrap_or_default().to_owned(),
            instructions: settings.instructions,
            language: core_reporting::language(&locale).to_owned(),
            model: settings.model,
            prompt: summarizing::PROMPT.1,
        },
        today,
        fingerprint: fingerprint(ready, assignment).await?,
    }))
}

/// The summary of the run `run`: one with equal facts that is still kept, else a new one that waits
/// for its words; `None` when the person's hour is spent (R17).
pub(super) async fn ask(
    state: &Records,
    identity: &Identity,
    user: Uuid,
    view: &View,
    run: Uuid,
    noted: Noted,
) -> Result<Option<Uuid>, ApiError> {
    let settings = Ai::of(view);
    let sealer = Sealer::of(state.engine(), state.gate().scope(identity).id())?;
    let kept: Vec<(Uuid, Vec<u8>)> = {
        let mut tx = write(state, identity).await?;
        sqlx::query_as(
            "SELECT id, content FROM report_summary WHERE tenant_id = $1 AND user_id = $2 AND fingerprint = $3 \
             AND status <> 'failed' AND expires_at > now() + interval '1 minute' \
             ORDER BY created_at DESC, id DESC LIMIT $4",
        )
        .bind(tx.tenant().as_uuid())
        .bind(user)
        .bind(&noted.fingerprint)
        .bind(COMPARED)
        .fetch_all(tx.conn())
        .await
        .map_err(|error| internal(&error))?
    };
    for (id, sealed) in kept {
        if unsealed(&sealer, id, &sealed).await?.basis == noted.basis {
            return Ok(Some(id));
        }
    }
    let id = Uuid::now_v7();
    let content = Content {
        basis: noted.basis,
        today: noted.today,
        spent: 0,
        parts: None,
    };
    let sealed = sealed(&sealer, id, &content).await?;
    let mut tx = write(state, identity).await?;
    if ai::over_limit(&mut tx, user, &settings).await?.is_some() {
        return Ok(None);
    }
    sqlx::query(
        "INSERT INTO report_summary (id, tenant_id, user_id, run_id, status, content, fingerprint, expires_at) \
         VALUES ($2, $1, $3, $4, 'queued', $5, $6, now() + make_interval(hours => $7))",
    )
    .bind(tx.tenant().as_uuid())
    .bind(id)
    .bind(user)
    .bind(run)
    .bind(sealed)
    .bind(noted.fingerprint)
    .bind(settings.keep_hours)
    .execute(tx.conn())
    .await
    .map_err(|error| internal(&error))?;
    let job = NewJob::new(summarizing::KIND, json!({"summary": id})).with_policy(settings.policy());
    ai::enqueue(state, &mut tx, identity, user, job).await?;
    commit(tx).await?;
    Ok(Some(id))
}

/// Opens a summary's content. No transaction may be open: the key may have to be fetched.
pub(super) async fn unsealed(sealer: &Sealer, id: Uuid, sealed: &[u8]) -> Result<Content, ApiError> {
    let plain = sealer.open(REPORT_SUMMARY, id, sealed).await?;
    serde_json::from_slice(plain.expose()).map_err(|error| ApiError::internal(&error))
}

pub(super) async fn sealed(sealer: &Sealer, id: Uuid, content: &Content) -> Result<Vec<u8>, ApiError> {
    let bytes = serde_json::to_vec(content).map_err(|error| ApiError::internal(&error))?;
    sealer.sealed(REPORT_SUMMARY, id, &bytes).await
}

fn no_summary() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "NOT_FOUND",
        "There is no summary with this id, or it is no longer kept.",
    )
}

/// `GET /{slug}/api/report-summaries/{id}` (R37).
async fn one(
    State(state): State<Records>,
    request_id: RequestId,
    head: RequestHead,
    Path((_, id)): Path<(String, String)>,
) -> Response {
    let ctx = context(request_id, &head, state.settings());
    answered(&state, &ctx, read(&state, &ctx, &head, &id)).await
}

/// A summary's row, with the report its run was of.
#[derive(sqlx::FromRow)]
struct Row {
    run_id: Uuid,
    report_id: Uuid,
    status: String,
    content: Vec<u8>,
    fingerprint: Vec<u8>,
    created_at: String,
}

const ROW: &str = "SELECT s.run_id, r.report_id, s.status, s.content, s.fingerprint, \
     to_char(s.created_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"') AS created_at \
     FROM report_summary s JOIN report_run r ON r.tenant_id = s.tenant_id AND r.id = s.run_id \
     WHERE s.tenant_id = $1 AND s.id = $2 AND s.user_id = $3 AND s.expires_at > now()";

async fn read(state: &Records, ctx: &Context, head: &RequestHead, id: &str) -> Result<Response, ApiError> {
    let (identity, user, view) = member(state, head).await?;
    ai::in_person(&identity)?;
    let id: Uuid = id.parse().map_err(|_| no_summary())?;
    let tenant = state.gate().scope(&identity).id();
    let assignment = state.gate().bound(&identity).map(|(_, assignment)| assignment);
    let row: Row = {
        let mut tx = write(state, &identity).await?;
        sqlx::query_as(ROW)
            .bind(tx.tenant().as_uuid())
            .bind(id)
            .bind(user)
            .fetch_optional(tx.conn())
            .await
            .map_err(|error| internal(&error))?
            .ok_or_else(no_summary)?
    };
    // `404` for a report they may no longer open.
    let report = Definition::Saved(row.report_id);
    let mut ready = ready(state, identity, user, &view, report, None, SUMMARIES).await?;
    let now = fingerprint(&mut ready, assignment).await?;
    drop(ready);
    if row.fingerprint != now {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "REPORT_RESULT_OUTDATED",
            "What you can see, or the report, changed since this was written.",
        ));
    }
    let mut attributes = Map::from_iter([
        ("status".to_owned(), json!(row.status)),
        ("createdAt".to_owned(), json!(row.created_at)),
    ]);
    if row.status == "completed" {
        let content = unsealed(&Sealer::of(state.engine(), tenant)?, id, &row.content).await?;
        attributes.insert("parts".to_owned(), json!(content.parts));
        attributes.insert("language".to_owned(), json!(content.basis.language));
        attributes.insert("partial".to_owned(), json!(content.basis.gathered.partial));
    }
    let id = id.to_string();
    let data = json!({
        "type": SUMMARIES,
        "id": id,
        "attributes": attributes,
        "relationships": {"run": {"data": {"type": RUNS, "id": state.wire_id(RUNS, row.run_id)}}},
        "links": {"self": ctx.links.path(&[SUMMARIES, id.as_str()])},
    });
    Ok(ctx.document(StatusCode::OK, &json!({"data": data})))
}
