//! A report read for one message (kn-dev spec p11/06 R9, R17, R18): once, as the one who gets it or,
//! for a copy, as its owner. **Security path.** The condition, the figures, the chart, the summary
//! and every file come from that one read, and what the reader may not take away is not in it.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use core_api::Gate as _;
use core_authz::records::Identity;
use core_reporting::condition::{Is, Judged, Of};
use core_wasm::render::RenderKind;
use kn_db::{TenantId, TenantTx};
use kn_jobs::Job;
use kn_settings::View;
use serde_json::{Map, Value, json};
use sha2::{Digest as _, Sha256};
use tokio::time::Instant;
use uuid::Uuid;

use super::super::ai::Ai;
use super::super::contents::{self, Brief, Choice, Contents, Format, Part, Problem, Stopped};
use super::super::filing::{self, Drawing, draw};
use super::super::runs::fingerprint;
use super::super::summaries::{self, Noted};
use super::super::summarizing::{self, Writer};
use super::super::{Definition, Records, files, measured, ready, zone_of};
use super::form::{What, repeat};
use super::recipients::Owner;
use super::store::Schedule;
use super::turns::{DeliverHandler, Failed};
use super::{DELIVERIES, FIGURES_IN_MAIL, TENANT_BYTES};
use crate::calculations::acting::{Unavailable, acting_at};
use crate::form_documents::render::images;
use crate::form_documents::seal::{REPORT_DELIVERY_PART, Sealer};

/// kn-notify's own limit of one mail's files.
const MAIL_BYTES: &str = "notify.email.max-attachment-bytes";
const MAX_BYTES: &str = "reports.files.max-bytes";
/// Twice what a mail shows, for a sharp picture.
const CHART_DPI: u32 = 144;
/// How long the chart waits for a place at the renderer.
const DRAWING: Duration = Duration::from_mins(1);
/// The most characters of a text in a message (`report.delivery`).
const WORDS: usize = 200;
const SUMMARY: usize = 4000;
const ADDRESS: usize = 2048;

/// Who reads, and what for.
pub(super) struct Reader<'a> {
    pub(super) h: &'a DeliverHandler,
    pub(super) job: &'a Job,
    pub(super) view: &'a View,
    pub(super) report: Uuid,
    pub(super) who: Owner,
    pub(super) what: &'a What,
    /// What the summary's cost is booked on: the delivery, or a copy's run.
    pub(super) id: Uuid,
    /// Whether a mail is made of it, which alone holds files and the chart.
    pub(super) mailed: bool,
    /// Only the title and the button (R26).
    pub(super) bare: bool,
    /// Whether it has a summary, if its report does.
    pub(super) summary: bool,
}

/// What was read.
pub(super) struct Found {
    identity: Identity,
    title: String,
    page: Arc<Contents>,
    files: Vec<(Format, Result<Arc<Contents>, Problem>)>,
    result: Arc<Value>,
    hash: String,
    noted: Option<Noted>,
    place: Option<String>,
    fingerprint: Vec<u8>,
    records: bool,
    /// Whether the message may say anything of the figures.
    shows: bool,
}

/// A file of a message, as its row has it.
pub(super) struct File {
    pub(super) part: &'static str,
    pub(super) name: String,
    bytes: Vec<u8>,
}

/// What is kept until it is sent.
pub(super) struct Message {
    /// Of `report.delivery`, without what depends on who gets a copy.
    variables: Map<String, Value>,
    /// From whose records it is.
    from: String,
    pub(super) files: Vec<File>,
    pub(super) fingerprint: Vec<u8>,
    /// Whether rows of records are in a file.
    pub(super) records: bool,
}

/// A part as it is stored.
pub(super) struct Sealed {
    id: Uuid,
    part: &'static str,
    name: String,
    content: Vec<u8>,
    size: usize,
}

/// A message as it is read back.
pub(super) struct Kept {
    pub(super) variables: Map<String, Value>,
    pub(super) from: String,
    /// What the condition's state is kept for.
    pub(super) basis: Option<Vec<u8>>,
    /// `(part, name)`.
    pub(super) files: Vec<(String, String)>,
}

fn problem(problem: Problem) -> Failed {
    // One that ran out of time would again (R15).
    Failed::For(match problem {
        Problem::TooLarge { .. } => "tooLarge",
        _ => "broken",
    })
}

fn stopped(why: Stopped) -> Failed {
    match why {
        Stopped::Problem(why) => problem(why),
        Stopped::Error(error) => error.into(),
    }
}

fn cut(text: &str, most: usize) -> String {
    text.chars().take(most).collect()
}

/// The org node `tx` is bound to, below the root (R4).
async fn place(tx: &mut TenantTx<'_>) -> Result<Option<String>, sqlx::Error> {
    if tx.is_root() {
        return Ok(None);
    }
    sqlx::query_scalar("SELECT name FROM org_node WHERE tenant_id = $1 AND id = $2")
        .bind(tx.tenant().as_uuid())
        .bind(tx.node())
        .fetch_optional(tx.conn())
        .await
}

/// Whether the figures of `what` may stand in a message to the caller of `ready`.
fn files_of(
    reader: &Reader<'_>,
    ready: &super::super::Ready<'_, core_authz::RecordGate>,
) -> Result<Vec<(Format, Choice)>, core_api::error::ApiError> {
    let mut out = Vec::new();
    for file in &reader.what.attach {
        let Some(format) = file.kind() else { continue };
        match contents::choose(ready, format, file.dataset.as_deref()) {
            Ok(choice) => out.push((format, choice)),
            Err(error) if error.status().is_server_error() => return Err(error),
            // They may not take it away (K5); the message says no more than it has.
            Err(_) => {}
        }
    }
    Ok(out)
}

/// Reads the report. An inner `Err` is why nothing is sent.
pub(super) async fn read(reader: &Reader<'_>) -> Result<Result<Found, &'static str>, Failed> {
    let records = &reader.h.documents.records;
    let (view, what) = (reader.view, reader.what);
    let tenant = reader.job.tenant.id();
    let who = reader.who;
    let acting = match acting_at(records, tenant, who.user, who.node, who.assignment).await {
        Ok(acting) => acting,
        Err(Unavailable::Busy(code)) => return Err(Failed::Again(code)),
        Err(Unavailable::Gone) => return Ok(Err("noAccess")),
    };
    let identity = acting.identity;
    let gate = records.gate();
    let assignment = gate.bound(&identity).map(|(_, assignment)| assignment);
    let mut ended = None;
    let ran = measured(tenant, async {
        let zone = zone_of(&what.time_zone).map(|zone| (what.time_zone.clone(), zone));
        let saved = Definition::Saved(reader.report);
        let mut ready = ready(records, identity.clone(), who.user, view, saved, zone, DELIVERIES).await?;
        // R17, R18: who may not export gets the title and the button, and so does a mailbox that is to
        // hold no figures.
        let shows = !reader.bare
            && files::exports(gate, &ready.session.caller)?
            && (!reader.mailed || view.get_or(FIGURES_IN_MAIL, true));
        let chosen = if shows && reader.mailed {
            files_of(reader, &ready)?
        } else {
            Vec::new()
        };
        let choice = if shows {
            Choice::shown(&ready)?
        } else {
            Choice::nothing()
        };
        let mark = fingerprint(&mut ready, assignment).await?;
        let plan = if shows && reader.summary {
            summaries::plan(&mut ready, view, reader.report, assignment).await?
        } else {
            None
        };
        let place = place(&mut ready.session.tx).await;
        let place = place.map_err(|error| super::super::internal(&error))?;
        let named = contents::named(&mut ready, reader.report, &acting.slug).await?;
        let title = named.title.clone();
        let formats: Vec<Format> = chosen.iter().map(|(format, _)| *format).collect();
        let has_records = chosen.iter().any(|(_, choice)| choice.records);
        let mut parts = vec![Part { format: None, choice }];
        parts.extend(chosen.into_iter().map(|(format, choice)| Part {
            format: Some(format),
            choice,
        }));
        let run = contents::Run {
            parts: &parts,
            beside: what.condition.as_ref().map(|condition| condition.dataset.as_str()),
            given: &what.parameters,
            ends: Instant::now() + filing::run_time(view),
            rules: plan.as_ref().map(|plan| &plan.rules),
        };
        match contents::read_all(ready, named, run).await {
            Ok(ran) => Ok((
                Some((ran, title, formats, has_records, mark, plan, place, shows)),
                false,
            )),
            Err(Stopped::Error(error)) => Err(error),
            Err(Stopped::Problem(why)) => {
                ended = Some(why);
                Ok((None, why == Problem::TimedOut))
            }
        }
    })
    .await;
    let ran = match ran {
        Ok(ran) => ran,
        Err(error) if matches!(error.status().as_u16(), 403 | 404) => return Ok(Err("noAccess")),
        Err(error) => return Err(error.into()),
    };
    let Some((ran, title, formats, has_records, mark, plan, place, shows)) = ran else {
        return Err(problem(ended.unwrap_or(Problem::Failed)));
    };
    let unseen = |dataset: &Value| matches!(dataset["status"].as_str(), Some("refused" | "noAccess"));
    let datasets = ran.result["datasets"].as_array().map(Vec::as_slice).unwrap_or_default();
    if !datasets.is_empty() && datasets.iter().all(unseen) {
        return Ok(Err("nothingVisible"));
    }
    let mut parts = ran.parts.into_iter().map(|part| part.map(Arc::new));
    let page = parts.next().unwrap_or(Err(Problem::Failed)).map_err(problem)?;
    Ok(Ok(Found {
        identity,
        title,
        page,
        files: formats.into_iter().zip(parts).collect(),
        result: ran.result,
        hash: ran.hash,
        noted: plan.zip(ran.gathered).and_then(|(plan, gathered)| plan.noted(gathered)),
        place,
        fingerprint: mark,
        records: has_records,
        shows,
    }))
}

// ---- The condition ----------------------------------------------------------------------------

/// What a condition's state is kept for: a change of any of it starts afresh (R7).
fn basis(report: Uuid, definition: &str, what: &What) -> Vec<u8> {
    let judged = json!({
        "report": report,
        "definition": definition,
        "parameters": what.parameters,
        "condition": what.condition,
        "timeZone": what.time_zone,
    });
    Sha256::digest(judged.to_string()).to_vec()
}

/// Whether `found` is sent to `user` (R7): an inner `Err` is why not, and a value is what the state
/// is kept for once it was. A test has no schedule, and its condition is not applied (R28).
pub(super) async fn decides(
    h: &DeliverHandler,
    job: &Job,
    schedule: Option<&Schedule>,
    what: &What,
    user: Uuid,
    found: &Found,
) -> Result<Result<Option<Vec<u8>>, &'static str>, Failed> {
    let (Some(schedule), Some(condition)) = (schedule, &what.condition) else {
        return Ok(Ok(None));
    };
    let basis = basis(schedule.report_id, &found.hash, what);
    let judged = condition.judge(&found.result);
    let mut tx = h.begin(job).await?;
    let held: Option<bool> = sqlx::query_scalar(
        "SELECT held FROM report_condition_state \
         WHERE tenant_id = $1 AND schedule_id = $2 AND user_id = $3 AND basis = $4",
    )
    .bind(tx.tenant().as_uuid())
    .bind(schedule.id)
    .bind(user)
    .bind(&basis)
    .fetch_optional(tx.conn())
    .await?;
    let repeat = repeat(condition, &schedule.cron, &schedule.time_zone);
    let (sends, _) = judged.sends(repeat, held.unwrap_or(false));
    if sends {
        // It counts as said once it was.
        return Ok(Ok(Some(basis)));
    }
    if judged == Judged::DoesNot {
        hold(&mut tx, schedule.id, user, &basis, false).await?;
        tx.commit().await?;
    }
    Ok(Err("conditionNotMet"))
}

/// Keeps whether the condition of `schedule` held for `user`.
pub(super) async fn hold(
    tx: &mut TenantTx<'_>,
    schedule: Uuid,
    user: Uuid,
    basis: &[u8],
    held: bool,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO report_condition_state (id, tenant_id, schedule_id, user_id, basis, held) \
         SELECT $2, $1, s.id, u.id, $5, $6 FROM report_schedule s, platform_user u \
         WHERE s.tenant_id = $1 AND s.id = $3 AND u.tenant_id = $1 AND u.id = $4 \
         ON CONFLICT (tenant_id, schedule_id, user_id) DO UPDATE SET basis = EXCLUDED.basis, held = EXCLUDED.held",
    )
    .bind(tx.tenant().as_uuid())
    .bind(Uuid::now_v7())
    .bind(schedule)
    .bind(user)
    .bind(basis)
    .bind(held)
    .execute(tx.conn())
    .await?;
    Ok(())
}

/// Why the message comes, in the reader's language.
fn because(found: &Found, what: &What, is_test: bool) -> Option<String> {
    let condition = what.condition.as_ref()?;
    if is_test {
        let key = match condition.judge(&found.result) {
            Judged::Holds => "core.reportMessage.test.holds",
            Judged::DoesNot => "core.reportMessage.test.doesNot",
            Judged::Unknown => "core.reportMessage.test.unknown",
        };
        return Some(found.page.said(key, &[]));
    }
    let datasets = found.result["datasets"].as_array()?;
    let dataset = datasets.iter().find(|one| one["key"] == *condition.dataset)?;
    let key = match (condition.is, condition.of) {
        (Is::NotEmpty, _) => "core.reportMessage.because.notEmpty",
        (Is::Above, Some(Of::AnyGroup)) => "core.reportMessage.because.above.any",
        (Is::Above, _) => "core.reportMessage.because.above",
        (Is::Below, Some(Of::AnyGroup)) => "core.reportMessage.because.below.any",
        (Is::Below, _) => "core.reportMessage.because.below",
        (Is::RisesBy, Some(Of::AnyGroup)) => "core.reportMessage.because.risesBy.any",
        (Is::RisesBy, _) => "core.reportMessage.because.risesBy",
        (Is::FallsBy, Some(Of::AnyGroup)) => "core.reportMessage.because.fallsBy.any",
        (Is::FallsBy, _) => "core.reportMessage.because.fallsBy",
    };
    let values = dataset["values"].as_array().map(Vec::as_slice).unwrap_or_default();
    let value = values
        .iter()
        .find(|value| value["key"].as_str() == condition.value.as_deref());
    let figure = value.and_then(|value| value["label"].as_str()).unwrap_or_default();
    let said = [
        ("figure", json!(cut(figure, WORDS))),
        ("amount", json!(condition.amount_text())),
    ];
    Some(found.page.said(key, &said))
}

// ---- The message ------------------------------------------------------------------------------

/// The first chart as a picture; a message goes without one that cannot be drawn.
async fn chart(reader: &Reader<'_>, found: &Found, page: Vec<u8>) -> Result<Option<File>, Failed> {
    let drawing = Drawing {
        tenant: reader.job.tenant.id(),
        view: reader.view,
        kind: RenderKind::Generate,
        page,
        now: found.page.now(),
        output: images(vec![1], CHART_DPI),
        ends: Instant::now() + DRAWING,
    };
    let drawn = match draw(&reader.h.documents, drawing).await {
        Ok(drawn) => drawn,
        Err(Stopped::Error(error)) if error.status().is_server_error() => return Err(error.into()),
        Err(_) => {
            tracing::warn!("the chart of a report's message could not be drawn");
            return Ok(None);
        }
    };
    Ok(drawn.pages.into_iter().next().map(|page| File {
        part: "chart",
        name: "chart.png".to_owned(),
        bytes: page.png,
    }))
}

/// The words about `found`, when its report has them and the workspace uses AI; a message never
/// waits longer for them than a file does.
async fn summary(reader: &Reader<'_>, found: &mut Found) -> Option<Value> {
    let noted = found.noted.take()?;
    let records = &reader.h.documents.records;
    let writer = Writer {
        tenant: &reader.job.tenant,
        binding: records.gate().binding(&found.identity),
        user: reader.who.user,
        id: reader.id,
    };
    let ends = Instant::now() + filing::summary_time(reader.view);
    summarizing::words(records, &reader.h.client, &writer, &Ai::of(reader.view), noted, ends).await
}

/// Makes the message of `found`.
pub(super) async fn made(reader: &Reader<'_>, mut found: Found, is_test: bool) -> Result<Message, Failed> {
    let view = reader.view;
    let summary = summary(reader, &mut found).await;
    let brief = Arc::clone(&found.page).brief(summary.clone()).await.map_err(stopped)?;
    let Brief {
        figures,
        chart: page,
        summary: words,
    } = brief;
    let mut variables = Map::from_iter([("report".to_owned(), json!(cut(&found.title, WORDS)))]);
    let mut put = |name: &str, value: Value| variables.insert(name.to_owned(), value);
    if !figures.is_empty() {
        let figures: Vec<Value> = figures
            .iter()
            .map(|figure| {
                let mut out = json!({"label": cut(&figure.label, WORDS), "value": cut(&figure.value, WORDS)});
                if let Some(change) = &figure.change {
                    out["change"] = json!(cut(change, WORDS));
                }
                out
            })
            .collect();
        put("figures", json!(figures));
    }
    if let Some(words) = words.filter(|words| !words.is_empty()) {
        put("summary", json!(cut(&words, SUMMARY)));
    }
    if let Some(address) = found.page.address().filter(|address| address.len() <= ADDRESS) {
        put("address", json!(address));
    }
    if let Some(place) = &found.place {
        put("place", json!(cut(place, WORDS)));
    }
    // What was crossed is a figure too; a test tells its owner only whether it would be sent.
    if (found.shows || is_test)
        && let Some(because) = because(&found, reader.what, is_test)
    {
        put("because", json!(cut(&because, 500)));
    }
    if is_test {
        put("test", json!(true));
    }
    // What a mail holds. One file too many is left out, and never the message (R17).
    let most = view.u64_or(MAIL_BYTES, 7 << 20);
    let each = view.u64_or(MAX_BYTES, 10 << 20).min(most);
    let (mut files, mut size, mut too_large) = (Vec::new(), 0_u64, false);
    if let Some(page) = page.filter(|_| reader.mailed)
        && let Some(file) = chart(reader, &found, page).await?
        && file.bytes.len() as u64 <= most
    {
        size += file.bytes.len() as u64;
        put("chart", json!(true));
        files.push(file);
    }
    let mut count = 0;
    for (format, contents) in std::mem::take(&mut found.files) {
        let contents = match contents {
            Ok(contents) => contents,
            Err(Problem::TooLarge { .. }) => {
                too_large = true;
                continue;
            }
            Err(why) => return Err(problem(why)),
        };
        let name = contents.file_name(format);
        let tenant = reader.job.tenant.id();
        let bytes = filing::bytes(&reader.h.documents, tenant, view, contents, format, summary.clone()).await;
        let bytes = match bytes {
            Ok(bytes) => bytes,
            Err(Stopped::Problem(Problem::TooLarge { .. })) => {
                too_large = true;
                continue;
            }
            Err(why) => return Err(stopped(why)),
        };
        let length = bytes.len() as u64;
        if length > each || size + length > most {
            too_large = true;
            continue;
        }
        size += length;
        count += 1;
        files.push(File {
            part: format.name(),
            name,
            bytes,
        });
    }
    if count > 0 {
        put("files", json!(count));
    }
    if too_large {
        put("tooLarge", json!(true));
    }
    Ok(Message {
        variables,
        from: cut(found.page.person(), WORDS),
        // Without a file nothing of it is fetched, so no row of records leaves.
        records: found.records && count > 0,
        files,
        fingerprint: found.fingerprint,
    })
}

// ---- Keeping it -------------------------------------------------------------------------------

/// Refuses to make more than a workspace keeps at a time (R32): it waits like one over the budget.
pub(super) async fn room(tx: &mut TenantTx<'_>, view: &View) -> Result<(), Failed> {
    let used: i64 =
        sqlx::query_scalar("SELECT coalesce(sum(size), 0)::bigint FROM report_delivery_part WHERE tenant_id = $1")
            .bind(tx.tenant().as_uuid())
            .fetch_one(tx.conn())
            .await?;
    if u64::try_from(used).unwrap_or(0) >= view.u64_or(TENANT_BYTES, 1 << 30) {
        return Err(Failed::Budget);
    }
    Ok(())
}

/// The parts of `message` sealed. No transaction may be open: the key may have to be fetched.
pub(super) async fn sealed(
    records: &Records,
    tenant: TenantId,
    message: &Message,
    basis: Option<&[u8]>,
) -> Result<Vec<Sealed>, Failed> {
    let sealer = Sealer::of(records.engine(), tenant)?;
    let body = json!({
        "variables": message.variables,
        "from": message.from,
        "basis": basis,
    });
    let body = body.to_string().into_bytes();
    let parts = std::iter::once(("message", "message.json", body.as_slice()));
    let files = message
        .files
        .iter()
        .map(|file| (file.part, file.name.as_str(), file.bytes.as_slice()));
    let mut out = Vec::new();
    for (part, name, bytes) in parts.chain(files) {
        let id = Uuid::now_v7();
        out.push(Sealed {
            id,
            part,
            name: name.to_owned(),
            content: sealer.sealed(REPORT_DELIVERY_PART, id, bytes).await?,
            size: bytes.len(),
        });
    }
    Ok(out)
}

/// Stores `sealed` for `delivery`, or for the whole run of a copy, for a day at most.
pub(super) async fn store(
    tx: &mut TenantTx<'_>,
    run: Uuid,
    delivery: Option<Uuid>,
    sealed: Vec<Sealed>,
) -> Result<(), sqlx::Error> {
    for part in sealed {
        sqlx::query(
            "INSERT INTO report_delivery_part (id, tenant_id, run_id, delivery_id, part, name, content, size, expires_at) \
             VALUES ($2, $1, $3, $4, $5, $6, $7, $8, now() + interval '1 day')",
        )
        .bind(tx.tenant().as_uuid())
        .bind(part.id)
        .bind(run)
        .bind(delivery)
        .bind(part.part)
        .bind(part.name)
        .bind(part.content)
        .bind(i64::try_from(part.size).unwrap_or(i64::MAX))
        .execute(tx.conn())
        .await?;
    }
    Ok(())
}

/// The message kept for `delivery`, or for the run of a copy; `None` once it is deleted.
pub(super) async fn kept(
    h: &DeliverHandler,
    job: &Job,
    run: Uuid,
    delivery: Option<Uuid>,
) -> Result<Option<Kept>, Failed> {
    let rows: Vec<(Uuid, String, String, Option<Vec<u8>>)> = {
        let mut tx = h.begin(job).await?;
        sqlx::query_as(
            "SELECT id, part, name, CASE WHEN part = 'message' THEN content END FROM report_delivery_part \
             WHERE tenant_id = $1 AND run_id = $2 AND delivery_id IS NOT DISTINCT FROM $3 ORDER BY id",
        )
        .bind(tx.tenant().as_uuid())
        .bind(run)
        .bind(delivery)
        .fetch_all(tx.conn())
        .await?
    };
    let Some((id, _, _, Some(content))) = rows.iter().find(|(_, part, _, _)| part == "message") else {
        return Ok(None);
    };
    let sealer = Sealer::of(h.documents.records.engine(), job.tenant.id())?;
    let plain = sealer.open(REPORT_DELIVERY_PART, *id, content).await?;
    let body: BTreeMap<String, Value> = serde_json::from_slice(plain.expose()).map_err(|_| Failed::For("broken"))?;
    let member = |name: &str| body.get(name).cloned().unwrap_or_default();
    Ok(Some(Kept {
        variables: member("variables").as_object().cloned().unwrap_or_default(),
        from: member("from").as_str().unwrap_or_default().to_owned(),
        basis: serde_json::from_value(member("basis")).unwrap_or_default(),
        files: rows
            .into_iter()
            .filter(|(_, part, _, _)| part != "message")
            .map(|(_, part, name, _)| (part, name))
            .collect(),
    }))
}
