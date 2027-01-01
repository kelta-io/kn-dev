//! What a run goes by (kn-dev spec p11/06 R9, R23; p11/07 R17, R17a): a schedule's row, the form of a
//! test, or what a flow's step fixed when it committed. **Security path.** Everything that is asked
//! again on the way, when a run opens, before each message and for each file, is asked of these.

use kn_db::TenantTx;
use uuid::Uuid;

use super::form::{Data, Recipient, What};
use super::store::{self, Schedule};
use super::turns::{Failed, Run};

/// What a run that is no schedule's was begun with: a test names nobody, and goes to its owner.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub(in crate::reports) struct Request {
    #[serde(flatten)]
    pub(super) what: What,
    /// The people a flow names.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(super) recipients: Vec<Uuid>,
}

/// Where a run came from.
#[derive(Clone, Debug)]
pub(super) enum Source {
    Schedule(Box<Schedule>),
    /// A flow, by the id of its sender.
    Flow(Uuid),
    Test,
}

/// The terms of a run as they are now.
#[derive(Clone, Debug)]
pub(super) struct Terms {
    pub(super) source: Source,
    pub(super) data: Data,
    pub(super) what: What,
    pub(super) recipients: Vec<Recipient>,
    /// What the one whose figures a copy holds agreed to.
    agreed: Option<Vec<u8>>,
}

/// Why a run has none.
pub(super) enum Off {
    /// Its schedule is gone, paused, or says something else than the run began with.
    Paused,
    /// An erasure took what it was begun with.
    Forgotten,
}

/// The terms of `run`; `tx` sees the whole workspace.
pub(super) async fn of(tx: &mut TenantTx<'_>, run: &Run) -> Result<Result<Terms, Off>, sqlx::Error> {
    if let Some(id) = run.schedule_id {
        let schedule = store::any(tx, id).await?;
        let Some(schedule) = schedule.filter(|schedule| !is_off(run, schedule)) else {
            return Ok(Err(Off::Paused));
        };
        return Ok(Ok(Terms {
            data: run.data(),
            what: schedule.what(),
            recipients: store::recipients(tx, id).await?,
            agreed: schedule.confirmed.clone(),
            source: Source::Schedule(Box::new(schedule)),
        }));
    }
    let Some(request) = &run.request else {
        return Ok(Err(Off::Forgotten));
    };
    let (source, recipients) = match run.sender_id {
        Some(sender) => {
            let people = request.recipients.iter().copied().map(Recipient::User);
            (Source::Flow(sender), people.collect())
        }
        None => (Source::Test, vec![Recipient::User(run.owner_id)]),
    };
    Ok(Ok(Terms {
        source,
        data: run.data(),
        what: request.what.clone(),
        recipients,
        agreed: run.agreed.clone(),
    }))
}

/// Whether a run of `schedule` may not go on: because it is paused, though one its owner started
/// themself goes while it is only they who paused it (R29), or because it now sends something else.
fn is_off(run: &Run, schedule: &Schedule) -> bool {
    if !run.is_of(schedule) {
        return true;
    }
    match schedule.paused_reason.as_deref() {
        None => false,
        Some("byOwner") => run.timed,
        Some(_) => true,
    }
}

impl Off {
    /// As the end of a piece of work that cannot go on.
    pub(super) fn paused(self) -> Result<(), Failed> {
        match self {
            Off::Paused => Ok(()),
            Off::Forgotten => Err(Failed::For("broken")),
        }
    }
}

impl Terms {
    pub(super) fn schedule(&self) -> Option<&Schedule> {
        match &self.source {
            Source::Schedule(schedule) => Some(schedule),
            _ => None,
        }
    }

    pub(super) fn is_test(&self) -> bool {
        matches!(self.source, Source::Test)
    }

    /// What is asked of the one whose run it is.
    pub(super) fn asked(&self) -> (Data, &What, Option<&[u8]>) {
        (self.data, &self.what, self.agreed.as_deref())
    }

    /// What the stop in its messages names; a test has none.
    pub(super) fn stop(&self) -> Option<Uuid> {
        match &self.source {
            Source::Schedule(schedule) => Some(schedule.id),
            Source::Flow(sender) => Some(*sender),
            Source::Test => None,
        }
    }

    /// Whether the recipient stopped it.
    pub(super) async fn is_stopped(
        &self,
        tx: &mut TenantTx<'_>,
        user: Option<Uuid>,
        address: Option<&str>,
    ) -> Result<bool, sqlx::Error> {
        match &self.source {
            Source::Schedule(schedule) => store::is_stopped(tx, schedule, user, address).await,
            Source::Flow(sender) => store::is_sender_stopped(tx, *sender, user).await,
            Source::Test => Ok(false),
        }
    }

    /// Whether a message may have the words a model wrote. A flow can choose whom it sends to by what
    /// it found, as a condition does, so there too only the run's person gets them (p11/06 R13).
    pub(super) fn has_summary(&self, of_owner: bool) -> bool {
        self.what.has_summary(of_owner) && (of_owner || !matches!(self.source, Source::Flow(_)))
    }
}
