//! One message (kn-dev spec p11/06 R9, R10, R18 to R26). **Security path.** What was true when the
//! run began is asked again; then the report is read as the one who gets it, what is to be said is
//! kept, and kn-notify is called with the delivery's id as the key, so that a second try finds the
//! first one's answer.

use kn_db::TenantTx;
use kn_jobs::Job;
use kn_settings::View;
use serde_json::{Value, json};
use uuid::Uuid;

use super::super::rules::REPORTS;
use super::files::Mark;
use super::form::{Data, Recipient, What, domain};
use super::opening::{self, Stop, is_off, mails, rights};
use super::reading::{self, Kept, Reader};
use super::recipients::{self, Owner, Reached, Report, Who};
use super::store::{self, Schedule};
use super::turns::{DeliverHandler, Delivery, Ended, Failed, Run, ended};
use super::{MAX_RECIPIENTS, domains, notices};

const TEMPLATE: &str = "report.delivery";

impl Delivery {
    pub(super) fn who(&self) -> Option<Who> {
        match (self.user_id, &self.address, &self.chat) {
            (Some(user), _, _) => Some(Who::User(user)),
            (_, Some(address), _) => Some(Who::Address(address.clone())),
            (_, _, Some(chat)) => Some(Who::Chat(chat.clone())),
            // Deleted since.
            _ => None,
        }
    }
}

/// The delivery `id`, its run and what its files are checked against, while its mail may be on the
/// way.
pub(super) async fn delivery_of(
    tx: &mut TenantTx<'_>,
    id: Uuid,
) -> Result<Option<(Uuid, Delivery, Mark)>, sqlx::Error> {
    #[derive(sqlx::FromRow)]
    struct Row {
        run_id: Uuid,
        fingerprint: Option<Vec<u8>>,
        records: bool,
        #[sqlx(flatten)]
        delivery: Delivery,
    }
    let row: Option<Row> = sqlx::query_as(
        "SELECT run_id, fingerprint, records, id, user_id, address, chat, node_id, assignment_id, prepared \
         FROM report_delivery WHERE tenant_id = $1 AND id = $2 AND NOT settled AND status IN ('waiting', 'sent')",
    )
    .bind(tx.tenant().as_uuid())
    .bind(id)
    .fetch_optional(tx.conn())
    .await?;
    Ok(row.map(|row| {
        let mark = Mark {
            fingerprint: row.fingerprint,
            records: row.records,
        };
        (row.run_id, row.delivery, mark)
    }))
}

/// What a message is still sent on.
pub(super) struct Standing {
    pub(super) schedule: Option<Schedule>,
    pub(super) what: What,
    pub(super) report: Report,
    /// The one who gets it, where they work now.
    pub(super) one: Reached,
    /// Whether mail to them was refused when this was asked.
    refused: bool,
}

/// Whether the message to `who` may still go (R9, R19, R21, R23, R25); an inner `Err` is how it ends.
pub(super) async fn stands(
    h: &DeliverHandler,
    job: &Job,
    view: &View,
    run: &Run,
    who: &Who,
) -> Result<Result<Standing, Ended>, Failed> {
    let records = &h.documents.records;
    let (schedule, recipients) = {
        let mut tx = h.begin(job).await?;
        match run.schedule_id {
            Some(id) => (store::any(&mut tx, id).await?, store::recipients(&mut tx, id).await?),
            None => (None, vec![Recipient::User(run.owner_id)]),
        }
    };
    if run.schedule_id.is_some() && schedule.is_none() {
        // Deleted: so are its rows.
        return Ok(Err(Ended::not_sent("paused")));
    }
    if schedule.as_ref().is_some_and(|schedule| is_off(run, schedule)) {
        return Ok(Err(Ended::not_sent("paused")));
    }
    let what = match (&schedule, &run.request) {
        (Some(schedule), _) => schedule.what(),
        (None, Some(request)) => request.0.clone(),
        (None, None) => return Err(Failed::For("broken")),
    };
    let data = run.data();
    let agreed = schedule.as_ref().and_then(|schedule| schedule.confirmed.as_deref());
    let asked = rights(
        records,
        job.tenant.id(),
        view,
        run.owner(),
        run.report_id,
        (data, &what, agreed),
        &recipients,
    );
    let rights = match asked.await? {
        Ok(rights) => rights,
        Err(Stop::Pause(why)) => {
            if let Some(schedule) = &schedule {
                let mut tx = h.begin(job).await?;
                opening::pause(&mut tx, schedule.id, why).await?;
                tx.commit().await?;
                core_jobs::engine::queue().wake();
            }
            return Ok(Err(Ended::not_sent("paused")));
        }
        Err(Stop::Skip(_)) => return Ok(Err(Ended::failed("broken"))),
    };
    let named = rights.nameable(recipients);
    let mut tx = h.begin(job).await?;
    let reached = recipients::reached(&mut tx, run.owner(), &named, view.u64_or(MAX_RECIPIENTS, 200)).await?;
    let Some(one) = reached.into_iter().find(|one| one.who == *who) else {
        // No longer among them, or no longer one its owner may name.
        return Ok(Err(Ended::not_sent("noAccess")));
    };
    if let Who::Address(address) = who
        && !domains(view).iter().any(|allowed| allowed == domain(address))
    {
        return Ok(Err(Ended::failed("mailRefused")));
    }
    if matches!(who, Who::Chat(_)) && !rights.posts(run) {
        return Ok(Err(Ended::not_sent("noAccess")));
    }
    let known = recipients::known(records, &mut tx, &one, schedule.as_ref(), rights.report, &what.channels);
    let known = known.await?;
    if let Some(reason) = known.reason {
        return Ok(Err(Ended::not_sent(reason)));
    }
    Ok(Ok(Standing {
        schedule,
        what,
        report: rights.report,
        one,
        refused: known.refused,
    }))
}

/// Sends `delivery` of `run`.
pub(super) async fn send(
    h: &DeliverHandler,
    job: &Job,
    view: &View,
    run: &Run,
    delivery: &Delivery,
) -> Result<(), Failed> {
    let finished = match worked(h, job, view, run, delivery).await? {
        Ok(finished) => finished,
        Err(over) => (over, None),
    };
    let (over, basis) = finished;
    let mut tx = h.begin(job).await?;
    ended(&mut tx, delivery.id, &over).await?;
    if let (Some(schedule), Some(basis)) = (run.schedule_id, basis)
        && over.status == "sent"
    {
        // R10: the state moves with the record that it was sent.
        let judged = match run.data() {
            Data::Copy => run.owner_id,
            Data::Own => delivery.user_id.unwrap_or(run.owner_id),
        };
        reading::hold(&mut tx, schedule, judged, &basis, true).await?;
    }
    h.end(job, tx, view, Vec::new()).await
}

type Finished = (Ended, Option<Vec<u8>>);

async fn worked(
    h: &DeliverHandler,
    job: &Job,
    view: &View,
    run: &Run,
    delivery: &Delivery,
) -> Result<Result<Finished, Ended>, Failed> {
    let Some(who) = delivery.who() else {
        return Ok(Err(Ended::not_sent("left")));
    };
    if run.late {
        return Ok(Err(Ended::failed("late")));
    }
    let standing = match stands(h, job, view, run, &who).await? {
        Ok(standing) => standing,
        Err(over) => return Ok(Err(over)),
    };
    let is_copy = run.data() == Data::Copy;
    let standing = if is_copy || delivery.prepared {
        standing
    } else {
        if let Err(reason) = prepare(h, job, view, run, delivery, &standing).await? {
            return Ok(Err(Ended::not_sent(reason)));
        }
        // That took a while: they may have stopped it, or may no longer get it.
        match stands(h, job, view, run, &who).await? {
            Ok(standing) => standing,
            Err(over) => return Ok(Err(over)),
        }
    };
    let kept = reading::kept(h, job, run.id, (!is_copy).then_some(delivery.id)).await?;
    // Deleted with an erasure.
    let Some(mut kept) = kept else {
        return Ok(Err(Ended::not_sent("paused")));
    };
    let basis = kept.basis.take();
    let opens = match &who {
        Who::User(_) if is_copy => {
            let mut tx = h.begin(job).await?;
            recipients::opens(&h.documents.records, &mut tx, &standing.one, standing.report).await?
        }
        Who::User(_) => true,
        // Whoever reads a channel signs in to open it.
        Who::Chat(_) => true,
        Who::Address(_) => false,
    };
    let report = h.documents.records.wire_id(REPORTS, run.report_id);
    let input = input(run, delivery.id, &who, &standing, kept, opens, &report);
    let answer = notices::call(&h.modules, &h.tenants, job.tenant.id(), "notify", delivery.id, &input).await?;
    Ok(Ok((
        match answer {
            Ok(answer) => outcome(&answer, standing.refused),
            Err(name) if name == "Notify.RecipientInactive" => Ended::not_sent("left"),
            Err(name) => {
                tracing::warn!(%name, "a report's message was refused");
                Ended::failed("broken")
            }
        },
        basis,
    )))
}

/// Reads the report for `delivery` and keeps what is to be said (R10); an inner `Err` is why nothing
/// is.
async fn prepare(
    h: &DeliverHandler,
    job: &Job,
    view: &View,
    run: &Run,
    delivery: &Delivery,
    standing: &Standing,
) -> Result<Result<(), &'static str>, Failed> {
    let what = &standing.what;
    let who = &standing.one.who;
    let place = match (who.user(), standing.one.node) {
        (Some(user), Some(node)) => Owner {
            user,
            node,
            assignment: standing.one.assignment,
        },
        // A channel has nobody's figures: the title is the owner's.
        _ => run.owner(),
    };
    {
        let mut tx = h.begin(job).await?;
        reading::room(&mut tx, view).await?;
    }
    let reader = Reader {
        h,
        job,
        view,
        report: run.report_id,
        who: place,
        what,
        id: delivery.id,
        mailed: mails(who, what),
        bare: matches!(who, Who::Chat(_)),
        summary: what.has_summary(place.user == run.owner_id),
    };
    let found = match reading::read(&reader).await? {
        Ok(found) => found,
        Err(reason) => return Ok(Err(reason)),
    };
    let decided = reading::decides(h, job, standing.schedule.as_ref(), what, place.user, &found).await?;
    let basis = match decided {
        Ok(basis) => basis,
        Err(reason) => return Ok(Err(reason)),
    };
    let message = reading::made(&reader, found, run.schedule_id.is_none()).await?;
    let tenant = job.tenant.id();
    let sealed = reading::sealed(&h.documents.records, tenant, &message, basis.as_deref()).await?;
    let mut tx = h.begin(job).await?;
    let stored = sqlx::query(
        "UPDATE report_delivery SET prepared = true, fingerprint = $4, records = $5, node_id = $6, assignment_id = $7 \
         WHERE tenant_id = $1 AND id = $2 AND job_id = $3 AND status = 'waiting'",
    )
    .bind(tx.tenant().as_uuid())
    .bind(delivery.id)
    .bind(job.id)
    .bind(&message.fingerprint)
    .bind(message.records)
    .bind(place.node)
    .bind(place.assignment)
    .execute(tx.conn())
    .await?;
    if stored.rows_affected() == 0 {
        // Ended meanwhile, by an erasure or with its schedule.
        return Ok(Err("paused"));
    }
    reading::store(&mut tx, run.id, Some(delivery.id), sealed).await?;
    tx.commit().await?;
    Ok(Ok(()))
}

/// `kn-notify.send.v6` → `notify`.
fn input(run: &Run, delivery: Uuid, who: &Who, standing: &Standing, kept: Kept, opens: bool, report: &str) -> Value {
    let Kept {
        mut variables,
        from,
        files,
        ..
    } = kept;
    let is_copy = run.data() == Data::Copy;
    if is_copy {
        variables.insert(
            "copyOf".to_owned(),
            json!({"name": from, "people": run.recipients.max(1)}),
        );
        if !opens {
            variables.remove("address");
            variables.insert("ask".to_owned(), json!(from));
        }
    }
    let mut input = json!({
        "templateKey": TEMPLATE,
        "purpose": "report-delivery",
        "idempotencyKey": delivery,
    });
    let stop = || json!({"kind": "report-schedule", "id": run.schedule_id});
    match who {
        Who::User(user) => {
            input["recipient"] = json!(user);
            // Without the report there is nothing behind an inbox message: theirs is a mail.
            input["channels"] = if opens {
                json!(standing.what.channels)
            } else {
                json!(["email"])
            };
            if opens {
                input["params"] = json!({"id": report});
            }
            if run.schedule_id.is_some() {
                input["stop"] = stop();
            }
            // R13: that it was sent would tell something about their records.
            input["unlisted"] = json!(!is_copy && *user != run.owner_id);
        }
        Who::Address(address) => {
            input["address"] = json!(address);
            input["stop"] = stop();
        }
        Who::Chat(target) => input["target"] = json!(target),
    }
    if mails(who, &standing.what) || !opens {
        let files: Vec<Value> = files
            .iter()
            .map(|(part, name)| json!({"kind": "report-delivery", "id": delivery, "part": part, "name": name}))
            .collect();
        if !files.is_empty() {
            input["attachments"] = json!(files);
        }
    } else {
        for name in ["files", "chart", "tooLarge"] {
            variables.remove(name);
        }
    }
    input["variables"] = Value::Object(variables);
    input
}

/// How a message ended, from `notify`'s answer (R11). `refused`: mail to them was being refused.
fn outcome(answer: &Value, refused: bool) -> Ended {
    let deliveries = answer["deliveries"].as_array().map(Vec::as_slice).unwrap_or_default();
    let status = |one: &Value| one["status"].as_str().unwrap_or_default().to_owned();
    let goes = |status: &str| matches!(status, "QUEUED" | "SENDING" | "SENT" | "DELIVERED");
    let channels: Vec<Value> = deliveries
        .iter()
        .map(|one| {
            let status = match status(one).as_str() {
                sent if goes(sent) => "sent",
                "FAILED" | "BOUNCED" => "failed",
                _ => "skipped",
            };
            json!({"channel": one["channel"], "status": status})
        })
        .collect();
    let any = |wanted: &dyn Fn(&Value) -> bool| deliveries.iter().any(wanted);
    let over = if any(&|one| goes(&status(one))) {
        Ended {
            status: "sent",
            ..Ended::not_sent("broken")
        }
    } else if !deliveries.is_empty() && deliveries.iter().all(|one| one["skipReason"] == "PREFERENCE") {
        Ended::not_sent("switchedOff")
    } else if refused || any(&|one| status(one) == "SUPPRESSED") {
        Ended::failed("mailRefused")
    } else {
        Ended::failed("unreachable")
    };
    Ended {
        reason: over.reason.filter(|_| over.status != "sent"),
        channels: json!(channels),
        notification: answer["id"].as_str().and_then(|id| id.parse().ok()),
        ..over
    }
}

impl Who {
    pub(super) fn user(&self) -> Option<Uuid> {
        match self {
            Who::User(user) => Some(*user),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn came(deliveries: Value, refused: bool) -> (&'static str, Option<&'static str>) {
        let over = outcome(&json!({"id": Uuid::nil(), "deliveries": deliveries}), refused);
        (over.status, over.reason)
    }

    /// R11: what kn-notify answers, and what the delivery says.
    #[test]
    fn outcomes() {
        let mail = |status: &str, skip: Option<&str>| json!({"channel": "email", "status": status, "skipReason": skip});
        let inbox =
            |status: &str, skip: Option<&str>| json!({"channel": "in-app", "status": status, "skipReason": skip});
        assert_eq!(came(json!([mail("QUEUED", None)]), false), ("sent", None));
        // One that arrives is enough.
        assert_eq!(
            came(json!([mail("SUPPRESSED", None), inbox("SENT", None)]), true),
            ("sent", None)
        );
        let off = Some("PREFERENCE");
        assert_eq!(
            came(json!([mail("SKIPPED", off), inbox("SKIPPED", off)]), false),
            ("notSent", Some("switchedOff"))
        );
        assert_eq!(
            came(json!([mail("SUPPRESSED", None)]), false),
            ("failed", Some("mailRefused"))
        );
        let none = Some("NO_DESTINATION");
        assert_eq!(
            came(json!([mail("SKIPPED", none), inbox("SKIPPED", off)]), false),
            ("failed", Some("unreachable"))
        );
        assert_eq!(came(json!([]), false), ("failed", Some("unreachable")));
    }
}
