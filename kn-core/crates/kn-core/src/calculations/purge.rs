//! `core.calculation.purge` (kn-dev spec p10/06 R29): deletes a `CANCELLED` or `FAILED` run's
//! result rows in batches, as the run's owner through the record entry (change source
//! `CALCULATION`), then the run, its subjects and inputs.

use futures::FutureExt as _;
use futures::future::BoxFuture;
use kn_jobs::{Handler, Job, Outcome};
use serde_json::Value;
use uuid::Uuid;

use super::acting::{self, Unavailable};
use super::plan::Reader;
use super::{Calculations, store};
use core_api::records::{CalculationCall, ToolOperation};

type BoxError = Box<dyn std::error::Error + Send + Sync>;

/// The handler.
pub(crate) struct PurgeHandler {
    state: Calculations,
}

impl PurgeHandler {
    /// The handler over the engine's state.
    pub(crate) fn new(state: Calculations) -> std::sync::Arc<Self> {
        std::sync::Arc::new(Self { state })
    }

    async fn attempt(&self, job: &Job) -> Result<Outcome, BoxError> {
        let records = &self.state.records;
        let db = records.db();
        let Some(run_id) = job
            .payload
            .get("run")
            .and_then(Value::as_str)
            .and_then(|s| s.parse::<Uuid>().ok())
        else {
            return self.done(job, None).await;
        };
        let (run, kind) = {
            let mut tx = db.begin_tenant_read(&job.tenant, job.binding()).await?;
            let Some(run) = store::get_run(&mut tx, run_id).await? else {
                drop(tx);
                return self.done(job, None).await;
            };
            if !matches!(run.status.as_str(), "CANCELLED" | "FAILED") {
                drop(tx);
                return self.done(job, None).await;
            }
            let kind = store::kind(&mut tx, &run.kind).await?;
            (run, kind)
        };
        if let Some(kind) = kind
            && run.mode == "CALCULATE"
        {
            let acting = match acting::acting(records, job, run.owner_id).await {
                Ok(acting) => acting,
                Err(Unavailable::Busy(code)) => return Ok(Outcome::Retry(code)),
                Err(Unavailable::Gone) => return Ok(Outcome::Retry("OWNER_GONE".to_owned())),
            };
            let reader = Reader {
                state: &self.state,
                acting: &acting,
                run: run.id,
            };
            let run_id = records.wire_id(super::CALCULATION_RUNS, run.id);
            for output in kind.outputs.as_array().map(Vec::as_slice).unwrap_or_default() {
                let (Some(collection), Some(run_field)) = (
                    output.get("collection").and_then(Value::as_str),
                    output.get("runField").and_then(Value::as_str),
                ) else {
                    continue;
                };
                loop {
                    let mut tx = db.begin_tenant(&job.tenant, job.binding()).await?;
                    let page = match reader
                        .list(
                            &mut tx,
                            collection,
                            vec![
                                (format!("filter[{run_field}][eq]"), run_id.clone()),
                                ("page[size]".to_owned(), "200".to_owned()),
                                ("page[number]".to_owned(), "1".to_owned()),
                            ],
                        )
                        .await
                    {
                        Ok(page) => page,
                        Err(e) => return Ok(Outcome::Retry(e.code().to_owned())),
                    };
                    if page.is_empty() {
                        break;
                    }
                    let mut pending = Vec::new();
                    for resource in &page {
                        let Some(id) = resource.get("id").and_then(Value::as_str) else {
                            continue;
                        };
                        let call = CalculationCall {
                            slug: &acting.slug,
                            collection,
                            operation: ToolOperation::Delete(id.to_owned()),
                            run: run.id,
                            events: store::output_events(output),
                            subject_session: None,
                        };
                        match core_api::records::calculation_call(
                            records,
                            &acting.identity,
                            &acting.ready,
                            &mut tx,
                            &call,
                        )
                        .await
                        {
                            Ok(answer) => pending.extend(answer.pending),
                            Err(e) => return Ok(Outcome::Retry(e.code().to_owned())),
                        }
                    }
                    self.state.emitter.outbox().commit(tx, pending).await?;
                }
            }
        }
        self.done(job, Some(run.id)).await
    }

    /// Deletes the run (when named) and completes the job in one transaction.
    async fn done(&self, job: &Job, run: Option<Uuid>) -> Result<Outcome, BoxError> {
        let mut tx = self.state.records.db().begin_tenant(&job.tenant, job.binding()).await?;
        if let Some(run) = run {
            store::delete_run(&mut tx, run).await?;
        }
        job.complete(&mut tx).await?;
        tx.commit().await?;
        Ok(Outcome::Done)
    }
}

impl Handler for PurgeHandler {
    fn run<'a>(&'a self, job: &'a Job) -> BoxFuture<'a, Outcome> {
        async move {
            match self.attempt(job).await {
                Ok(outcome) => outcome,
                Err(error) => {
                    tracing::warn!(job = %job.id, error = %error, "calculation purge: an attempt failed inside core");
                    Outcome::Retry("INTERNAL_ERROR".to_owned())
                }
            }
        }
        .boxed()
    }

    fn give_up<'a, 'db: 'a>(
        &'a self,
        _: &'a Job,
        _: &'a mut kn_db::TenantTx<'db>,
        _: kn_jobs::GiveUp,
    ) -> BoxFuture<'a, kn_jobs::Result<()>> {
        // The run stays final; a later DELETE or retention tries again.
        Box::pin(async { Ok(()) })
    }
}
