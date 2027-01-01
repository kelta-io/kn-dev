//! What Ask and summaries share (kn-dev spec p11/03 R11 to R18, R28, R48): the switches, the limits,
//! who may ask, how a call ended, and `GET /{slug}/api/report-options`. **Security path.**

use std::sync::{Arc, LazyLock};
use std::time::{Duration, Instant};

use axum::extract::{FromRef, State};
use axum::http::StatusCode;
use axum::response::Response;
use core_api::Gate as _;
use core_api::error::{ApiError, Context};
use core_api::records::context;
use core_authz::records::{Identity, RecordCaller};
use core_flows::errors::{FlowError, TIMEOUT};
use core_metadata::llm::REPORTS_MODEL;
use core_metadata::store::Tx;
use core_settings::api::RequestHead;
use kn_db::TenantTx;
use kn_jobs::{Job, JobPolicy, NewJob, NodeContext};
use kn_jsonapi::Policy;
use kn_service::assertion::Amr;
use kn_service::{RequestId, Routes};
use kn_settings::View;
use opentelemetry::KeyValue;
use opentelemetry::metrics::{Counter, Histogram};
use serde_json::{Map, Value, json};
use uuid::Uuid;

use super::rules::RUNS;
use super::{CREATE_REPORTS, Records, answered, home, internal, member, schedules};
use crate::llm::client::{ENABLED, OUTPUT_CAP, PLATFORM_ENABLED};
use crate::metric_definitions::{Opened, begin};

const OPTIONS_PATH: &str = "/{slug}/api/report-options";
const OPTIONS: &str = "report-options";
const MANAGE_LLM_MODELS: &str = "MANAGE_LLM_MODELS";

const DRAFTS: &str = "reports.ai.drafts";
const SUMMARIES: &str = "reports.ai.summaries";
const LEAVE_OUT_PERSONAL: &str = "reports.ai.leave-out-personal";
const INSTRUCTIONS: &str = "reports.ai.instructions";
const MIN_RECORDS: &str = "reports.ai.min-group-records";
const MAX_REQUESTS: &str = "reports.ai.max-requests-per-user-per-hour";
const MAX_ATTEMPTS: &str = "reports.ai.max-attempts";
const MAX_SECONDS: &str = "reports.ai.max-seconds";
const MAX_CATALOG: &str = "reports.ai.max-catalog-bytes";
const MAX_FACTS: &str = "reports.ai.max-facts";
const KEEP_HOURS: &str = "reports.ai.retention-hours";

/// Below this many output tokens a report often does not fit (R11a).
const SMALL_OUTPUT: u64 = 8192;
/// How long a job may wait for the workspace's calls per minute (R17).
const MAX_WAIT: Duration = Duration::from_mins(10);
/// What a job may take beyond its calls: the check of an answer, and the sealing.
const AROUND: Duration = Duration::from_mins(1);

/// The two things a model does for reports.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Kind {
    Draft,
    Summary,
}

impl Kind {
    fn switch(self) -> &'static str {
        match self {
            Kind::Draft => DRAFTS,
            Kind::Summary => SUMMARIES,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Kind::Draft => "draft",
            Kind::Summary => "summary",
        }
    }
}

/// Why a draft failed (R28). A provider, a status or a prompt is never in one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Reason {
    AiOff,
    ModelUnavailable,
    LimitReached,
    NotUnderstood,
    TimedOut,
}

impl Reason {
    pub(super) fn code(self) -> &'static str {
        match self {
            Reason::AiOff => "AI_OFF",
            Reason::ModelUnavailable => "MODEL_UNAVAILABLE",
            Reason::LimitReached => "LIMIT_REACHED",
            Reason::NotUnderstood => "NOT_UNDERSTOOD",
            Reason::TimedOut => "TIMED_OUT",
        }
    }

    /// What the client's error `error` means to the person who asked.
    pub(super) fn of(error: &FlowError) -> Reason {
        match error.name.as_str() {
            "Llm.Disabled" => Reason::AiOff,
            "Llm.LimitExceeded" | "Llm.BudgetExceeded" => Reason::LimitReached,
            "Llm.OutputInvalid" | "Llm.OutputTruncated" | "Llm.Blocked" => Reason::NotUnderstood,
            TIMEOUT => Reason::TimedOut,
            _ => Reason::ModelUnavailable,
        }
    }
}

/// The settings, as the workspace has them.
#[derive(Clone, Debug)]
pub(super) struct Ai {
    /// `reports.ai.model`; empty for none.
    pub(super) model: String,
    pub(super) leave_out_personal: bool,
    pub(super) instructions: String,
    pub(super) attempts: u64,
    pub(super) seconds: Duration,
    pub(super) catalog_bytes: usize,
    pub(super) keep_hours: i32,
    min_records: u64,
    max_facts: usize,
    hourly: u64,
    platform: bool,
    workspace: bool,
    drafts: bool,
    summaries: bool,
}

impl Ai {
    pub(super) fn of(view: &View) -> Ai {
        let small = |key: &str, default: u64| usize::try_from(view.u64_or(key, default)).unwrap_or(usize::MAX);
        let on = |key: &str| view.get::<bool>(key).unwrap_or(false);
        let text = |key: &str| {
            let text = view.get::<Option<String>>(key).ok().flatten();
            text.unwrap_or_default().trim().to_owned()
        };
        Ai {
            model: text(REPORTS_MODEL),
            // Anything unreadable keeps it in.
            leave_out_personal: view.get::<bool>(LEAVE_OUT_PERSONAL).unwrap_or(true),
            instructions: text(INSTRUCTIONS),
            attempts: view.u64_or(MAX_ATTEMPTS, 3).clamp(1, 5),
            seconds: Duration::from_secs(view.u64_or(MAX_SECONDS, 120)),
            catalog_bytes: small(MAX_CATALOG, 65_536),
            keep_hours: i32::try_from(view.u64_or(KEEP_HOURS, 24)).unwrap_or(i32::MAX),
            min_records: view.u64_or(MIN_RECORDS, 5),
            max_facts: small(MAX_FACTS, 120),
            hourly: view.u64_or(MAX_REQUESTS, 30),
            // As the client's own switches (kn-dev spec p10/12 R22).
            platform: view.get::<bool>(PLATFORM_ENABLED).unwrap_or(true),
            workspace: on(ENABLED),
            drafts: on(DRAFTS),
            summaries: on(SUMMARIES),
        }
    }

    /// Whether everything `kind` needs is switched on and a model is named (R15).
    pub(super) fn on(&self, kind: Kind) -> bool {
        let own = match kind {
            Kind::Draft => self.drafts,
            Kind::Summary => self.summaries,
        };
        self.platform && self.workspace && own && !self.model.is_empty()
    }

    pub(super) fn rules(&self, datasets: Option<Vec<String>>) -> core_reporting::facts::Rules {
        core_reporting::facts::Rules {
            min_records: self.min_records,
            max_facts: self.max_facts,
            leave_out_personal: self.leave_out_personal,
            datasets,
        }
    }

    /// How the queue treats a job of these.
    pub(super) fn policy(&self) -> JobPolicy {
        JobPolicy {
            max_attempts: 2,
            backoff: Duration::from_secs(5),
            timeout: self.seconds + AROUND,
        }
    }
}

/// Whether someone else asks for the person: an assistant, an app or a member of staff (R19).
pub(super) fn is_stand_in(identity: &Identity) -> bool {
    identity.is_delegated() || identity.assertion_amr() == Some(Amr::Impersonation)
}

/// `403` for one who is not the person themself.
pub(super) fn in_person(identity: &Identity) -> Result<(), ApiError> {
    if is_stand_in(identity) {
        return Err(ApiError::new(
            StatusCode::FORBIDDEN,
            "FORBIDDEN",
            "Only the person themself can ask for this, not an assistant, an app or staff acting as them.",
        ));
    }
    Ok(())
}

/// The most output tokens of the active model `name`; `None` when there is no such model.
pub(super) async fn model_output(tx: &mut TenantTx<'_>, name: &str) -> Result<Option<u64>, ApiError> {
    if name.is_empty() {
        return Ok(None);
    }
    let limits: Option<Option<Value>> =
        sqlx::query_scalar("SELECT limits FROM llm_model WHERE tenant_id = $1 AND name = $2 AND active")
            .bind(tx.tenant().as_uuid())
            .bind(name)
            .fetch_optional(tx.conn())
            .await
            .map_err(|error| internal(&error))?;
    Ok(limits.map(|limits| {
        let own = limits.and_then(|limits| limits.get("maxOutputTokens")?.as_u64());
        own.unwrap_or(OUTPUT_CAP)
    }))
}

/// The requests of a person in the last hour; from here the transaction is the only one that counts
/// or adds one (R17). `Some` says after how many seconds another fits.
pub(super) async fn over_limit(tx: &mut TenantTx<'_>, user: Uuid, ai: &Ai) -> Result<Option<u32>, ApiError> {
    let tenant = tx.tenant().as_uuid();
    core_metadata::store::advisory_lock(&mut Tx::Tenant(&mut *tx), &format!("report-ai/{tenant}/{user}")).await?;
    let most = i64::try_from(ai.hourly).unwrap_or(i64::MAX);
    // The request that has to leave the hour before another fits.
    let wait: Option<f64> = sqlx::query_scalar(
        "SELECT extract(epoch FROM created_at + interval '1 hour' - now())::float8 FROM ( \
             SELECT created_at FROM report_draft WHERE tenant_id = $1 AND user_id = $2 \
             UNION ALL SELECT created_at FROM report_summary WHERE tenant_id = $1 AND user_id = $2) asked \
         WHERE created_at > now() - interval '1 hour' ORDER BY created_at DESC OFFSET greatest($3 - 1, 0) LIMIT 1",
    )
    .bind(tenant)
    .bind(user)
    .bind(most)
    .fetch_optional(tx.conn())
    .await
    .map_err(|error| internal(&error))?;
    if most == 0 {
        return Ok(Some(3600));
    }
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    Ok(wait.map(|seconds| seconds.ceil().clamp(1.0, 3600.0) as u32))
}

/// Queues a job for the caller of `tx`, where they work.
pub(super) async fn enqueue(
    records: &Records,
    tx: &mut TenantTx<'_>,
    identity: &Identity,
    user: Uuid,
    job: NewJob,
) -> Result<(), ApiError> {
    let place = place(records, tx, identity, user).await?;
    core_jobs::engine::queue()
        .enqueue(tx, &place, job)
        .await
        .map_err(|error| ApiError::internal(&error))?;
    Ok(())
}

/// Where a background job of the caller runs.
pub(super) async fn place(
    records: &Records,
    tx: &mut TenantTx<'_>,
    identity: &Identity,
    user: Uuid,
) -> Result<NodeContext, ApiError> {
    let assignment = match records.gate().bound(identity) {
        Some((_, assignment)) => Some(assignment),
        None => sqlx::query_scalar(
            "SELECT id FROM org_assignment WHERE tenant_id = $1 AND user_id = $2 AND org_node_id = $1 \
             AND status = 'ACTIVE'",
        )
        .bind(tx.tenant().as_uuid())
        .bind(user)
        .fetch_optional(tx.conn())
        .await
        .map_err(|error| internal(&error))?,
    };
    NodeContext::bound(tx, assignment, Some(user), &core_org_tree::hop::HopCheck)
        .await
        .map_err(|error| {
            tracing::debug!(%error, "a background job of a report has no place to run in");
            ApiError::forbidden("create", RUNS)
        })
}

/// What a call that has to wait does next: the wait, or `None` once it waited long enough (R17).
pub(super) fn waits(created: jiff::Timestamp, after: Duration) -> Option<Duration> {
    let waited = Duration::try_from(jiff::Timestamp::now().duration_since(created)).unwrap_or(Duration::ZERO);
    (waited + after <= MAX_WAIT).then_some(after)
}

/// The same job again, `after` a while.
pub(super) async fn again(tx: &mut TenantTx<'_>, job: &Job, payload: Value, after: Duration) -> kn_jobs::Result<()> {
    let next = NewJob::new(job.kind.clone(), payload)
        .with_policy(job.policy)
        .after(after);
    core_jobs::engine::queue().enqueue(tx, job.context(), next).await?;
    Ok(())
}

/// The switches read again, before every call to the model (R18).
pub(super) async fn still_on(records: &Records, tenant: kn_db::TenantId, kind: Kind) -> Result<Ai, FlowError> {
    let view = records.settings().tenant(tenant).await;
    let ai = Ai::of(&view.map_err(|_| FlowError::new("Llm.Disabled", "the settings cannot be read"))?);
    if ai.on(kind) {
        Ok(ai)
    } else {
        Err(FlowError::new("Llm.Disabled", kind.switch()))
    }
}

// ---- metrics ----------------------------------------------------------------------------------

/// R48: no tenant, user or model label.
struct Metrics {
    requests: Counter<u64>,
    duration: Histogram<f64>,
}

static METRICS: LazyLock<Metrics> = LazyLock::new(|| {
    let meter = opentelemetry::global::meter("kn-core");
    Metrics {
        requests: meter
            .u64_counter("kn.report.ai.requests")
            .with_description("Drafts and summaries of reports, by how each ended.")
            .build(),
        duration: meter
            .f64_histogram("kn.report.ai.duration")
            .with_unit("s")
            .with_description("How long a draft or a summary of a report took, without waiting its turn.")
            .build(),
    }
});

/// The span of one job (R48).
pub(crate) const SPAN: &str = "kn.report.ai";

/// One draft or summary that ended as `outcome` (`completed`, `none`, `cancelled` or a reason).
pub(super) fn ended(kind: Kind, outcome: &str, started: Instant) {
    let labels = [
        KeyValue::new("kind", kind.name()),
        KeyValue::new("outcome", outcome.to_ascii_lowercase()),
    ];
    METRICS.requests.add(1, &labels);
    METRICS.duration.record(started.elapsed().as_secs_f64(), &labels);
}

// ---- erasure ----------------------------------------------------------------------------------

/// Deletes every draft and summary of the tenant (R27, R37): a question or a label can hold a value
/// that was erased. A job whose row is gone stores nothing.
pub(super) async fn forget(tx: &mut TenantTx<'_>) -> Result<(), sqlx::Error> {
    let tenant = tx.tenant().as_uuid();
    for sql in [
        "DELETE FROM report_draft WHERE tenant_id = $1",
        "DELETE FROM report_summary WHERE tenant_id = $1",
    ] {
        sqlx::query(sql).bind(tenant).execute(tx.conn()).await?;
    }
    Ok(())
}

// ---- GET /api/report-options ------------------------------------------------------------------

pub(super) fn add<S>(routes: Routes<S>) -> Routes<S>
where
    S: Clone + Send + Sync + 'static,
    Records: FromRef<S>,
{
    routes.get_api(OPTIONS_PATH, &Policy::NONE, options)
}

/// `GET /{slug}/api/report-options` (R18).
async fn options(State(state): State<Records>, request_id: RequestId, head: RequestHead) -> Response {
    let ctx = context(request_id, &head, state.settings());
    answered(&state, &ctx, offered(&state, &ctx, &head)).await
}

/// What is still to set, and who sets it.
fn missing(ai: &Ai, output: Option<u64>) -> Vec<Value> {
    let all = [
        (!ai.platform, "PLATFORM_OFF", "platform", PLATFORM_ENABLED),
        (!ai.workspace, "WORKSPACE_OFF", "workspace", ENABLED),
        (output.is_none(), "MODEL_MISSING", "workspace", REPORTS_MODEL),
        (
            output.is_some_and(|most| most < SMALL_OUTPUT),
            "MODEL_OUTPUT_SMALL",
            "workspace",
            REPORTS_MODEL,
        ),
        (!ai.drafts, "DRAFTS_OFF", "workspace", DRAFTS),
        (!ai.summaries, "SUMMARIES_OFF", "workspace", SUMMARIES),
    ];
    all.into_iter()
        .filter(|(holds, ..)| *holds)
        .map(|(_, code, by, setting)| json!({"code": code, "by": by, "setting": setting}))
        .collect()
}

async fn offered(state: &Records, ctx: &Context, head: &RequestHead) -> Result<Response, ApiError> {
    let (identity, user, view) = member(state, head).await?;
    let in_person = !is_stand_in(&identity);
    let ai = Ai::of(&view);
    let mut session = match begin(state, identity, user, view.clone()).await {
        Opened::Ready(session) => *session,
        Opened::Refused(error) => return Err(error),
    };
    let output = model_output(&mut session.tx, &ai.model).await?;
    let holds = |permission: &str| state.gate().permission_result(&session.caller, permission);
    if !holds(core_api::records::API_ACCESS)? {
        return Err(ApiError::forbidden("read", OPTIONS));
    }
    // Kn-dev spec p11/06: what they may set up to be sent.
    let gate = state.gate();
    let delivery = schedules::offered(gate, &mut session.tx, &session.caller, &view, in_person).await?;
    let home = home::draws(&mut session.tx, &session.caller, &view, holds).await?;
    let works = |kind: Kind| in_person && output.is_some() && ai.on(kind);
    let mut attributes = Map::from_iter([
        ("delivery".to_owned(), delivery),
        ("home".to_owned(), json!(home)),
        ("ask".to_owned(), json!(works(Kind::Draft) && holds(CREATE_REPORTS)?)),
        (
            "summaries".to_owned(),
            json!(
                works(Kind::Summary)
                    && !matches!(&session.caller, RecordCaller::User(person) if person.user_type == "PORTAL")
            ),
        ),
    ]);
    if holds(MANAGE_LLM_MODELS)? {
        attributes.insert("missing".to_owned(), json!(missing(&ai, output)));
    }
    let data = json!({"type": OPTIONS, "id": "mine", "attributes": attributes});
    Ok(ctx.document(StatusCode::OK, &json!({"data": data})))
}

/// The client the two jobs share.
pub(crate) type Client = Arc<crate::llm::client::Client>;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_error_has_a_reason() {
        let of = |name: &str| Reason::of(&FlowError::new(name, "")).code();
        assert_eq!(of("Llm.Disabled"), "AI_OFF");
        assert_eq!(of("Llm.LimitExceeded"), "LIMIT_REACHED");
        assert_eq!(of("Llm.OutputInvalid"), "NOT_UNDERSTOOD");
        assert_eq!(of(TIMEOUT), "TIMED_OUT");
        for name in [
            "Llm.Unavailable",
            "Llm.RateLimited",
            "Llm.Refused",
            "Llm.CredentialUnavailable",
        ] {
            assert_eq!(of(name), "MODEL_UNAVAILABLE", "{name}");
        }
    }

    #[test]
    fn waiting_ends_after_ten_minutes() {
        let ago = |seconds: i64| jiff::Timestamp::now() - jiff::SignedDuration::from_secs(seconds);
        let minute = Duration::from_mins(1);
        assert_eq!(waits(ago(0), minute), Some(minute));
        assert_eq!(waits(ago(500), minute), Some(minute));
        assert_eq!(waits(ago(545), minute), None);
    }
}
