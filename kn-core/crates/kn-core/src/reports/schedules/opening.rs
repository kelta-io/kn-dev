//! A run opened (kn-dev spec p11/06 R4, R9, R13, R14, R16, R21, R23): whether its owner may still send
//! it, whom it reaches now and what is known of each, and for a copy its one reading. **Security
//! path.** Everything an owner may learn of others is written here, before anyone's figures are read.

use core_api::Gate as _;
use kn_db::{NodeBinding, TenantTx};
use kn_jobs::Job;
use kn_settings::View;
use serde_json::json;
use uuid::Uuid;

use super::super::extension::SHARE_REPORTS;
use super::super::{Definition, Records, ready, zone_of};
use super::form::{Data, Recipient, What, domain};
use super::reading::{self, Reader};
use super::recipients::{self, Owner, Reached, Report, Who};
use super::store::{self, Schedule};
use super::turns::{DeliverHandler, Ended, Failed, Run, ended};
use super::{MAX_RECIPIENTS, RUNS, api, copies, domains, is_portal, notices};
use crate::calculations::acting::{Unavailable, acting_at};

const FILES_SCHEDULED: &str = "report.files-scheduled";

/// What stops a run, or the whole schedule.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Stop {
    /// The schedule pauses, and its owner is told why.
    Pause(&'static str),
    /// This run sends nothing: what it holds no longer fits the report.
    Skip(&'static str),
}

/// What an owner may send now.
#[derive(Debug)]
pub(super) struct Rights {
    pub(super) report: Report,
    /// The recipients a share would refuse now, by their place.
    refused: Vec<usize>,
}

impl Rights {
    /// Those of `recipients` its owner may still name.
    pub(super) fn nameable(&self, recipients: Vec<Recipient>) -> Vec<Recipient> {
        let may = |(place, recipient)| (!self.refused.contains(&place)).then_some(recipient);
        recipients.into_iter().enumerate().filter_map(may).collect()
    }

    /// Whether a channel may be told of `run`: a post of own figures is the title of a report whose
    /// owner says who sees it (R26).
    pub(super) fn posts(&self, run: &Run) -> bool {
        run.data() == Data::Copy || self.report.owner.is_none_or(|owner| owner == run.owner_id)
    }
}

/// Whether `owner` may still send what `schedule` says (R9, R16, R21, R23): asked as them when a run
/// starts, before each message and each time a file is fetched. `recipients` are the ones it names.
pub(super) async fn rights(
    records: &Records,
    tenant: kn_db::TenantId,
    view: &View,
    owner: Owner,
    report: Uuid,
    (data, what, agreed): (Data, &What, Option<&[u8]>),
    recipients: &[Recipient],
) -> Result<Result<Rights, Stop>, Failed> {
    let acting = match acting_at(records, tenant, owner.user, owner.node, owner.assignment).await {
        Ok(acting) => acting,
        Err(Unavailable::Busy(code)) => return Err(Failed::Again(code)),
        Err(Unavailable::Gone) => {
            let binding = NodeBinding::root("kn-core:reports/schedules");
            let scope = records.gate().tenant_scope(tenant);
            let scope = scope.ok_or_else(|| Failed::Again("the workspace is not known yet".to_owned()))?;
            let mut tx = records.db().begin_tenant_read(&scope, binding).await?;
            let why = if is_active(&mut tx, owner.user).await? {
                "noAccess"
            } else {
                "ownerLeft"
            };
            return Ok(Err(Stop::Pause(why)));
        }
    };
    let zone = zone_of(&what.time_zone).map(|zone| (what.time_zone.clone(), zone));
    let saved = Definition::Saved(report);
    let ready = ready(records, acting.identity, owner.user, view, saved, zone, RUNS).await;
    let mut ready = match ready {
        Ok(ready) => ready,
        Err(error) if error.status().is_server_error() => return Err(Failed::Again(error.code().to_owned())),
        Err(_) => return Ok(Err(Stop::Pause("noAccess"))),
    };
    if let Err(error) = api::fits(&ready, what) {
        return match error.code() {
            _ if error.status().is_server_error() => Err(Failed::Again(error.code().to_owned())),
            "REPORT_INVALID" | "reportDataset" => Ok(Err(Stop::Skip("reportChanged"))),
            "reportScheduleCondition" => Ok(Err(Stop::Skip("conditionInvalid"))),
            _ => Ok(Err(Stop::Skip("parametersInvalid"))),
        };
    }
    let is_alone = recipients.iter().all(|one| *one == Recipient::User(owner.user));
    let shares = ready
        .session
        .gate
        .permission_result(&ready.session.caller, SHARE_REPORTS)?;
    if is_portal(&ready.session.caller) || (!is_alone && !shares) {
        return Ok(Err(Stop::Pause("noPermission")));
    }
    let (title, found) = api::of_report(&mut ready.session.tx, report).await?;
    let refused = recipients::not_nameable(&mut ready.session.tx, owner.user, recipients).await?;
    if data == Data::Copy {
        if agreed != Some(copies::hash(&title, &ready.hash, what, recipients).as_slice()) {
            return Ok(Err(Stop::Pause("copyChanged")));
        }
        match api::copies_allowed(&ready, what) {
            Ok(_) => {}
            Err(error) if error.status().is_server_error() => return Err(Failed::Again(error.code().to_owned())),
            Err(_) => return Ok(Err(Stop::Pause("noPermission"))),
        }
    }
    Ok(Ok(Rights { report: found, refused }))
}

async fn is_active(tx: &mut TenantTx<'_>, user: Uuid) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM platform_user WHERE tenant_id = $1 AND id = $2 AND status = 'ACTIVE')",
    )
    .bind(tx.tenant().as_uuid())
    .bind(user)
    .fetch_one(tx.conn())
    .await
}

impl Run {
    pub(super) fn owner(&self) -> Owner {
        Owner {
            user: self.owner_id,
            node: self.node_id,
            assignment: self.assignment_id,
        }
    }
}

/// Whether a run of `schedule` may not go on: because it is paused, though one its owner started
/// themself goes while it is only they who paused it (R29), or because it now sends something else.
pub(super) fn is_off(run: &Run, schedule: &Schedule) -> bool {
    if !run.is_of(schedule) {
        return true;
    }
    match schedule.paused_reason.as_deref() {
        None => false,
        Some("byOwner") => run.timed,
        Some(_) => true,
    }
}

/// Ends the run of `job` at its start, as `stop` says.
async fn stopped(h: &DeliverHandler, job: &Job, view: &View, run: &Run, stop: Stop) -> Result<(), Failed> {
    let mut tx = h.begin(job).await?;
    let (status, reason) = match stop {
        Stop::Pause("copyChanged") => ("skipped", "reportChanged"),
        Stop::Pause(_) => ("skipped", "paused"),
        Stop::Skip("tooManyRecipients") => ("failed", "tooManyRecipients"),
        Stop::Skip(reason) => ("skipped", reason),
    };
    // Said once, not at every slot, until something else happens.
    let said: bool = sqlx::query_scalar(
        "SELECT coalesce((SELECT n.reason = $4 FROM report_schedule_run n WHERE n.tenant_id = $1 \
         AND n.schedule_id = $2 AND n.id <> $3 AND NOT n.going ORDER BY n.created_at DESC, n.id DESC LIMIT 1), false)",
    )
    .bind(tx.tenant().as_uuid())
    .bind(run.schedule_id)
    .bind(run.id)
    .bind(reason)
    .fetch_one(tx.conn())
    .await?;
    sqlx::query(
        "UPDATE report_schedule_run SET status = $3, reason = $4, going = false, job_id = NULL \
         WHERE tenant_id = $1 AND id = $2",
    )
    .bind(tx.tenant().as_uuid())
    .bind(run.id)
    .bind(status)
    .bind(reason)
    .execute(tx.conn())
    .await?;
    if let Some(schedule) = run.schedule_id {
        match stop {
            Stop::Pause(why) => pause(&mut tx, schedule, why).await?,
            // Its owner did that, or was told then.
            Stop::Skip("paused") => {}
            Stop::Skip(why) if !said => notices::tell(&mut tx, schedule, why).await?,
            Stop::Skip(_) => {}
        }
    }
    h.end(job, tx, view, Vec::new()).await
}

/// Pauses `schedule` because of `why` and tells its owner, once.
pub(super) async fn pause(tx: &mut TenantTx<'_>, schedule: Uuid, why: &'static str) -> Result<(), Failed> {
    if store::pause(tx, schedule, why).await? {
        notices::tell(tx, schedule, why).await?;
    }
    Ok(())
}

/// Opens `run`.
#[allow(clippy::too_many_lines, reason = "one run, from its start to its rows, in order")]
pub(super) async fn open(h: &DeliverHandler, job: &Job, view: &View, run: &Run) -> Result<(), Failed> {
    let records = &h.documents.records;
    let tenant = job.tenant.id();
    let (schedule, recipients) = {
        let mut tx = h.begin(job).await?;
        match run.schedule_id {
            Some(id) => (store::any(&mut tx, id).await?, store::recipients(&mut tx, id).await?),
            None => (None, vec![Recipient::User(run.owner_id)]),
        }
    };
    if schedule.as_ref().is_some_and(|schedule| is_off(run, schedule)) {
        return stopped(h, job, view, run, Stop::Skip("paused")).await;
    }
    let what = match (&schedule, &run.request) {
        (Some(schedule), _) => schedule.what(),
        (None, Some(request)) => request.0.clone(),
        (None, None) => return Err(Failed::For("broken")),
    };
    let agreed = schedule.as_ref().and_then(|schedule| schedule.confirmed.as_deref());
    let terms = (run.data(), &what, agreed);
    let rights = rights(records, tenant, view, run.owner(), run.report_id, terms, &recipients).await?;
    let rights = match rights {
        Ok(rights) => rights,
        Err(stop) => return stopped(h, job, view, run, stop).await,
    };
    let named = rights.nameable(recipients);
    let most = view.u64_or(MAX_RECIPIENTS, 200);
    let mut rows = Vec::new();
    {
        let mut tx = h.begin(job).await?;
        let reached = recipients::reached(&mut tx, run.owner(), &named, most).await?;
        if reached.len() as u64 > most {
            drop(tx);
            return stopped(h, job, view, run, Stop::Skip("tooManyRecipients")).await;
        }
        let allowed = domains(view);
        for one in reached {
            let known = recipients::known(records, &mut tx, &one, schedule.as_ref(), rights.report, &what.channels);
            let known = known.await?;
            let over = match (&one.who, known.reason) {
                (Who::Chat(_), _) if !rights.posts(run) => Some(Ended::not_sent("noAccess")),
                // A domain taken off the list (R25).
                (Who::Address(address), _) if !allowed.iter().any(|one| one == domain(address)) => {
                    Some(Ended::failed("mailRefused"))
                }
                (_, Some(reason)) => Some(Ended::not_sent(reason)),
                _ => None,
            };
            rows.push((one, known, over));
        }
    }
    let goes = rows.iter().any(|(_, _, over)| over.is_none());
    // Written before anyone is read, so that it says nothing of what was found (R13).
    if goes && !what.attach.is_empty() {
        let mut tx = h.begin(job).await?;
        let formats: Vec<&str> = what.attach.iter().map(|file| file.format.as_str()).collect();
        let details = json!({
            "run": run.id, "formats": formats, "recipients": rows.len(), "copy": run.data() == Data::Copy,
        });
        let event = api::audit(
            &h.documents,
            &mut tx,
            run.owner_id,
            FILES_SCHEDULED,
            run.report_id,
            run.id,
            &details,
        );
        let pending = vec![event.await?];
        api::finish(&h.documents, tx, pending).await?;
    }
    let mut copy = None;
    if goes && run.data() == Data::Copy {
        let reader = Reader {
            h,
            job,
            view,
            report: run.report_id,
            who: run.owner(),
            what: &what,
            id: run.id,
            bare: false,
            summary: what.summary,
            // Who cannot open the report gets a mail whatever was chosen.
            mailed: rows
                .iter()
                .any(|(one, _, over)| over.is_none() && !matches!(one.who, Who::Chat(_))),
        };
        {
            let mut tx = h.begin(job).await?;
            reading::room(&mut tx, view).await?;
        }
        let found = reading::read(&reader).await?;
        copy = Some(match found {
            Err(reason) => Err(Ended::not_sent(reason)),
            Ok(found) => match reading::decides(h, job, schedule.as_ref(), &what, run.owner_id, &found).await? {
                Err(reason) => Err(Ended::not_sent(reason)),
                Ok(basis) => Ok((reading::made(&reader, found, false).await?, basis)),
            },
        });
    }
    let sealed = match &copy {
        Some(Ok((message, basis))) => reading::sealed(records, tenant, message, basis.as_deref()).await?,
        _ => Vec::new(),
    };
    let mut tx = h.begin(job).await?;
    // Let go of meanwhile, by an erasure, or gone with its schedule: what was read is not kept.
    let mine: Option<i32> = sqlx::query_scalar(
        "SELECT 1 FROM report_schedule_run WHERE tenant_id = $1 AND id = $2 AND job_id = $3 AND going FOR UPDATE",
    )
    .bind(tx.tenant().as_uuid())
    .bind(run.id)
    .bind(job.id)
    .fetch_optional(tx.conn())
    .await?;
    if mine.is_none() {
        return h.end(job, tx, view, Vec::new()).await;
    }
    let mut ids = Vec::new();
    for (position, (one, known, over)) in rows.into_iter().enumerate() {
        let id = insert(&mut tx, run, i32::try_from(position).unwrap_or(i32::MAX), &one, &known).await?;
        match (over, &copy) {
            (Some(over), _) => ended(&mut tx, id, &over).await?,
            (None, Some(Err(over))) => ended(&mut tx, id, over).await?,
            _ => {}
        }
        ids.push(id);
    }
    if let Some(Ok((message, _))) = copy {
        reading::store(&mut tx, run.id, None, sealed).await?;
        sqlx::query("UPDATE report_delivery SET fingerprint = $3, records = $4 WHERE tenant_id = $1 AND run_id = $2")
            .bind(tx.tenant().as_uuid())
            .bind(run.id)
            .bind(&message.fingerprint)
            .bind(message.records)
            .execute(tx.conn())
            .await?;
    }
    sqlx::query(
        "UPDATE report_schedule_run SET opened = true, recipients = $3, job_id = NULL, not_before = NULL \
         WHERE tenant_id = $1 AND id = $2",
    )
    .bind(tx.tenant().as_uuid())
    .bind(run.id)
    .bind(i32::try_from(ids.len()).unwrap_or(i32::MAX))
    .execute(tx.conn())
    .await?;
    h.end(job, tx, view, Vec::new()).await
}

/// Whether the message to `who` is a mail, which alone can hold files.
pub(super) fn mails(who: &Who, what: &What) -> bool {
    match who {
        Who::User(_) => what.channels.iter().any(|channel| channel == "email"),
        Who::Address(_) => true,
        Who::Chat(_) => false,
    }
}

async fn insert(
    tx: &mut TenantTx<'_>,
    run: &Run,
    position: i32,
    one: &Reached,
    known: &recipients::Known,
) -> Result<Uuid, sqlx::Error> {
    let id = Uuid::now_v7();
    let (address, chat) = match &one.who {
        Who::User(_) => (None, None),
        Who::Address(address) => (Some(address), None),
        Who::Chat(target) => (None, Some(target)),
    };
    sqlx::query(
        "INSERT INTO report_delivery (id, tenant_id, run_id, position, user_id, address, chat, node_id, \
         assignment_id, known, refused) VALUES ($2, $1, $3, $4, $5, $6, $7, $8, $9, $10, $11)",
    )
    .bind(tx.tenant().as_uuid())
    .bind(id)
    .bind(run.id)
    .bind(position)
    .bind(one.user())
    .bind(address)
    .bind(chat)
    .bind(one.node)
    .bind(one.assignment)
    .bind(known.reason)
    .bind(known.refused)
    .execute(tx.conn())
    .await?;
    Ok(id)
}
