//! What a check and a run read (kn-dev spec p11/01 R20, R21, R25, R43): the metadata a check asks
//! for, each collection with the caller's own scope from the access stage, and the statements.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use core_api::error::ApiError;
use core_api::records::{Gate, HIERARCHY_MAX_DEPTH, IN_MAX_VALUES};
use core_catalogs::money::RoundingMode;
use core_query::EngineError;
use core_query::aggregate::{AUTO_MAX_BUCKETS, AVG_SCALE, MONEY_ROUNDING, WEEK_START};
use core_query::report::{Extent, Group, Groups, Pick, Records, Row, Scoped, Top};
use core_reporting::access::{Clock, Facts, Limits, Needs};
use core_reporting::explain::{Known, explain};
use core_reporting::run::Answer;
use core_reporting::{Checked, Labels, Paged, Reads, Stopped};
use jiff::tz::TimeZone;
use kn_settings::View;
use serde_json::Value;

use crate::metric_definitions::{Asks, Decides, Session};

fn limits(view: &View) -> Limits {
    let small = |key: &str, default: u64| usize::try_from(view.u64_or(key, default)).unwrap_or(usize::MAX);
    Limits {
        max_groups: view.u64_or("reports.max-groups", 5000),
        max_records: view.u64_or("reports.max-records", 2000),
        max_path_depth: small("reports.max-path-depth", 2),
        max_definition_bytes: small("reports.max-definition-bytes", 262_144),
        avg_scale: u32::try_from(view.u64_or(AVG_SCALE, 6)).unwrap_or(6),
        money_rounding: RoundingMode::parse(&view.get_or(MONEY_ROUNDING, String::new()))
            .unwrap_or(RoundingMode::HalfEven),
        auto_buckets: view.u64_or(AUTO_MAX_BUCKETS, 100),
        in_max: small(IN_MAX_VALUES, 200),
        max_walk: view.u64_or(HIERARCHY_MAX_DEPTH, core_query::hierarchy::DEFAULT_MAX_DEPTH),
    }
}

/// Checks `definition` as the caller: the checker says what it lacks, and each round reads that.
/// A definition names its collections, so the rounds are as few as its longest path.
pub(super) async fn check<R: Decides>(
    asks: &mut Asks<'_, '_, R>,
    view: &View,
    definition: &Value,
    zone: (String, TimeZone),
) -> Result<(Checked, Facts), ApiError> {
    let mut facts = facts(asks, view, zone);
    loop {
        let checked = core_reporting::check(definition, &facts);
        if checked.needs.is_empty() {
            return Ok((checked, facts));
        }
        read(asks, &checked.needs, &mut facts).await?;
    }
}

/// The page of `definition` as the caller gets it (kn-dev spec p11/02 R25), and the check it rests
/// on.
pub(super) async fn page<R: Decides>(
    asks: &mut Asks<'_, '_, R>,
    view: &View,
    definition: &Value,
    zone: (String, TimeZone),
) -> Result<(Paged, Checked, Facts), ApiError> {
    let mut facts = facts(asks, view, zone);
    let (paged, checked) = page_without(asks, definition, &mut facts, &[]).await?;
    Ok((paged, checked, facts))
}

/// [`page`] with nothing of the datasets `left_out` (kn-dev spec p11/05 R17).
pub(super) async fn page_without<R: Decides>(
    asks: &mut Asks<'_, '_, R>,
    definition: &Value,
    facts: &mut Facts,
    left_out: &[String],
) -> Result<(Paged, Checked), ApiError> {
    let (mut paged, checked) = loop {
        let (paged, checked) = core_reporting::page::without(definition, facts, left_out);
        if checked.needs.is_empty() {
            break (paged, checked);
        }
        read(asks, &checked.needs, facts).await?;
    };
    let asked: Vec<Labels> = paged.options.iter().map(|(_, labels)| labels.clone()).collect();
    let labels = labels(asks, &asked).await?;
    paged.label(labels);
    Ok((paged, checked))
}

/// What `definition` reads, in words, one entry per dataset (kn-dev spec p11/03 R23).
pub(super) async fn reading<R: Decides>(
    asks: &mut Asks<'_, '_, R>,
    definition: &Value,
    known: &mut Facts,
) -> Result<Vec<Value>, ApiError> {
    let mut told = Known::default();
    loop {
        let reading = explain(definition, known, &told);
        if reading.needs.is_empty() && reading.labels.is_empty() {
            return Ok(reading.datasets);
        }
        read(asks, &reading.needs, known).await?;
        let read = labels(asks, &reading.labels).await?;
        told.take(reading.labels, read);
    }
}

/// Nothing read yet: the limits and the reader's clock.
pub(super) fn facts<R: Decides>(asks: &Asks<'_, '_, R>, view: &View, (time_zone, zone): (String, TimeZone)) -> Facts {
    let wire = |collection: &str, id: uuid::Uuid| {
        let registry = asks.engine.pipeline().registry();
        registry
            .get(collection)
            .map(|c| c.prefixes.wire(collection, &id.to_string()))
    };
    let clock = Clock {
        now: jiff::Timestamp::now(),
        zone,
        time_zone,
        week_start: i8::try_from(view.u64_or(WEEK_START, 1)).unwrap_or(1),
        user: wire(core_model::kernel::USERS, asks.user),
        org_node: wire("org-nodes", asks.tx.node()),
    };
    Facts {
        collections: BTreeMap::new(),
        metrics: BTreeMap::new(),
        texts: BTreeMap::new(),
        limits: limits(view),
        clock,
    }
}

/// Reads what a check, a card or an explanation lacks into `facts`.
pub(super) async fn read<R: Decides>(
    asks: &mut Asks<'_, '_, R>,
    needs: &Needs,
    facts: &mut Facts,
) -> Result<(), ApiError> {
    for name in &needs.collections {
        let decision = asks.decided(name).await?;
        let scoped = decision.map(|decision| Scoped {
            collection: Arc::new(decision.collection.clone()),
            scope: decision.scope.clone(),
        });
        facts.collections.insert(name.clone(), scoped);
    }
    for name in &needs.metrics {
        let metric = asks.metrics(Some(name)).await?.into_iter().find(|metric| metric.active);
        // R32, spec p8/09 R7: one the caller may not query reads like one that does not exist.
        let metric = match metric {
            Some(metric) => asks
                .decided(&metric.collection)
                .await?
                .filter(|decision| metric.visible(&decision.collection, &decision.scope))
                .map(|_| Arc::new(metric)),
            None => None,
        };
        facts.metrics.insert(name.clone(), metric);
    }
    let keys: Vec<String> = needs.texts.iter().cloned().collect();
    let texts = asks.texts(&keys).await?;
    for key in keys {
        let text = texts.get(&key).cloned().unwrap_or_else(|| key.clone());
        facts.texts.insert(key, text);
    }
    Ok(())
}

fn stopped(error: EngineError) -> Stopped<ApiError> {
    match error {
        EngineError::Timeout => Stopped::TimedOut,
        other => Stopped::Failed(other.into()),
    }
}

/// The statements in the caller's snapshot (R25, R43).
impl<G: Gate> Reads for Session<'_, G> {
    type Error = ApiError;

    fn extent<'a>(&'a mut self, extent: &'a Extent) -> Answer<'a, Vec<Option<(String, String)>>, ApiError> {
        Box::pin(async move { extent.run(&mut self.tx).await.map_err(stopped) })
    }

    fn top<'a>(&'a mut self, top: &'a Top) -> Answer<'a, Vec<Pick>, ApiError> {
        Box::pin(async move { top.run(&mut self.tx).await.map_err(stopped) })
    }

    fn groups<'a>(&'a mut self, groups: &'a Groups) -> Answer<'a, Vec<Group>, ApiError> {
        Box::pin(async move { groups.run(&mut self.tx).await.map_err(stopped) })
    }

    fn records<'a>(&'a mut self, records: &'a Records) -> Answer<'a, Vec<Row>, ApiError> {
        Box::pin(async move { records.run(&mut self.tx).await.map_err(stopped) })
    }

    fn labels<'a>(&'a mut self, labels: &'a [Labels]) -> Answer<'a, Vec<Vec<String>>, ApiError> {
        Box::pin(async move { self::labels(&mut self.asks(), labels).await.map_err(late) })
    }
}

/// What the statements of a run cost (kn-dev spec p11/07 R26).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Cost {
    took: Duration,
    rows: usize,
}

impl Cost {
    /// `report_run.database_ms`.
    pub(super) fn database_ms(self) -> i32 {
        i32::try_from(self.took.as_millis()).unwrap_or(i32::MAX)
    }

    /// `report_run.rows_read`.
    pub(super) fn rows_read(self) -> i64 {
        i64::try_from(self.rows).unwrap_or(i64::MAX)
    }
}

/// [`Reads`] that add up their [`Cost`].
pub(super) struct Counted<'r, R> {
    reads: &'r mut R,
    pub(super) cost: Cost,
}

impl<'r, R> Counted<'r, R> {
    pub(super) fn new(reads: &'r mut R) -> Self {
        Self {
            reads,
            cost: Cost::default(),
        }
    }
}

/// `answer`, timed into `cost`, with the rows `rows` finds in it.
async fn timed<T, E>(
    cost: &mut Cost,
    answer: impl Future<Output = Result<T, Stopped<E>>>,
    rows: impl FnOnce(&T) -> usize,
) -> Result<T, Stopped<E>> {
    let began = Instant::now();
    let answer = answer.await;
    cost.took += began.elapsed();
    cost.rows += answer.as_ref().map_or(0, rows);
    answer
}

impl<R: Reads> Reads for Counted<'_, R> {
    type Error = R::Error;

    fn extent<'a>(&'a mut self, extent: &'a Extent) -> Answer<'a, Vec<Option<(String, String)>>, R::Error> {
        Box::pin(timed(&mut self.cost, self.reads.extent(extent), Vec::len))
    }

    fn top<'a>(&'a mut self, top: &'a Top) -> Answer<'a, Vec<Pick>, R::Error> {
        Box::pin(timed(&mut self.cost, self.reads.top(top), Vec::len))
    }

    fn groups<'a>(&'a mut self, groups: &'a Groups) -> Answer<'a, Vec<Group>, R::Error> {
        Box::pin(timed(&mut self.cost, self.reads.groups(groups), Vec::len))
    }

    fn records<'a>(&'a mut self, records: &'a Records) -> Answer<'a, Vec<Row>, R::Error> {
        Box::pin(timed(&mut self.cost, self.reads.records(records), Vec::len))
    }

    fn labels<'a>(&'a mut self, labels: &'a [Labels]) -> Answer<'a, Vec<Vec<String>>, R::Error> {
        Box::pin(timed(&mut self.cost, self.reads.labels(labels), |lists| {
            lists.iter().map(Vec::len).sum()
        }))
    }
}

/// The labels a record page prints, one list per entry.
pub(super) async fn labels<R: Decides>(
    asks: &mut Asks<'_, '_, R>,
    wanted: &[Labels],
) -> Result<Vec<Vec<String>>, ApiError> {
    let mut out = Vec::with_capacity(wanted.len());
    for asked in wanted {
        // Read before, so the collection is one the caller reads.
        out.push(match asks.decided(&asked.collection).await? {
            Some(decision) => asks.key_labels(&decision, &asked.field, &asked.values).await?,
            None => asked.values.iter().map(|_| String::new()).collect(),
        });
    }
    Ok(out)
}

/// A label's read that ran out of time ends the run as a statement's does.
fn late(error: ApiError) -> Stopped<ApiError> {
    if error.code() == "QUERY_TIMEOUT" {
        return Stopped::TimedOut;
    }
    Stopped::Failed(error)
}
