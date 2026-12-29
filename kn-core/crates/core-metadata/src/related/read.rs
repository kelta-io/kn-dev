//! Reading the records a write's formulas reach (kn-dev spec p8/40 R45, R48, R49): each target row
//! once per write, with the writer's own access.

use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use serde_json::{Map, Value};
use tokio::time::Instant;
use uuid::Uuid;

use super::{Paths, end_value};
use crate::definitions::tenant_tx;
use crate::derive::LookupReader;
use crate::error::WriteError;
use crate::store::{self, Record, Tx};

/// Why the values of paths could not be read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unread {
    /// The writer may not read a collection, a field or a row on the way.
    Hidden,
    /// The reads passed `formulas.related.timeout-ms`.
    Timeout,
}

/// The reads of one write.
pub struct WriteReads<'a> {
    /// Who the rows are read for; `None` reads as the platform.
    reader: Option<LookupReader<'a>>,
    until: Instant,
    hidden: BTreeMap<String, Option<BTreeSet<String>>>,
    rows: BTreeMap<(String, Uuid), Option<Record>>,
}

impl std::fmt::Debug for WriteReads<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WriteReads")
            .field("rows", &self.rows.len())
            .finish_non_exhaustive()
    }
}

impl<'a> WriteReads<'a> {
    /// The reads of one write, as `reader` sees the records, within `timeout`.
    pub fn new(reader: Option<LookupReader<'a>>, timeout: Duration) -> Self {
        Self {
            reader,
            until: Instant::now() + timeout,
            hidden: BTreeMap::new(),
            rows: BTreeMap::new(),
        }
    }

    /// The value of each of `names`, paths of `paths`, for `record`: under the path's own text, as
    /// the engine asks for it. A path through a blank reference is null.
    pub async fn values(
        &mut self,
        tx: &mut Tx<'_, '_>,
        paths: &Paths,
        names: &BTreeSet<String>,
        record: &Record,
    ) -> Result<Result<Map<String, Value>, Unread>, WriteError> {
        if names.is_empty() {
            return Ok(Ok(Map::new()));
        }
        let savepoint = tenant_tx(tx)?.savepoint().await?;
        tenant_tx(tx)?.bound_statements(Some(self.until)).await?;
        let read = self.read(tx, paths, names, record).await;
        match read {
            Ok(found) => {
                tenant_tx(tx)?.bound_statements(None).await?;
                tenant_tx(tx)?.release_savepoint(savepoint).await?;
                Ok(found)
            }
            // A statement the bound cancelled: nothing else fails once the time is up.
            Err(_) if Instant::now() >= self.until => {
                tenant_tx(tx)?.rollback_to_savepoint(savepoint).await?;
                tenant_tx(tx)?.bound_statements(None).await?;
                Ok(Err(Unread::Timeout))
            }
            Err(error) => Err(error),
        }
    }

    async fn read(
        &mut self,
        tx: &mut Tx<'_, '_>,
        paths: &Paths,
        names: &BTreeSet<String>,
        record: &Record,
    ) -> Result<Result<Map<String, Value>, Unread>, WriteError> {
        // What the writer may not read is decided on the definitions, before any row is.
        for name in names {
            for (collection, field) in paths.steps(name).into_iter().flatten().skip(1) {
                if !self.sees(tx, &collection, &field).await? {
                    return Ok(Err(Unread::Hidden));
                }
            }
        }
        let mut values = Map::new();
        for name in names {
            match self.value(tx, paths, name, record).await? {
                Ok(value) => values.insert(name.clone(), value),
                Err(why) => return Ok(Err(why)),
            };
        }
        Ok(Ok(values))
    }

    async fn sees(&mut self, tx: &mut Tx<'_, '_>, collection: &str, field: &str) -> Result<bool, WriteError> {
        let Some(reader) = self.reader else { return Ok(true) };
        if !self.hidden.contains_key(collection) {
            let hidden = reader.0.hidden(tenant_tx(tx)?, collection).await?;
            self.hidden.insert(collection.to_owned(), hidden);
        }
        Ok(self
            .hidden
            .get(collection)
            .and_then(Option::as_ref)
            .is_some_and(|hidden| !hidden.contains(field)))
    }

    async fn value(
        &mut self,
        tx: &mut Tx<'_, '_>,
        paths: &Paths,
        name: &str,
        record: &Record,
    ) -> Result<Result<Value, Unread>, WriteError> {
        // A path whose definition no longer resolves reads as null, as it compiles.
        let Some(steps) = paths.steps(name) else {
            return Ok(Ok(Value::Null));
        };
        let mut row = record.clone();
        let last = steps.len().saturating_sub(2);
        for (index, pair) in steps.windows(2).enumerate() {
            let ((_, reference), (target, field)) = (&pair[0], &pair[1]);
            if Instant::now() >= self.until {
                return Ok(Err(Unread::Timeout));
            }
            let id = row
                .get(reference)
                .and_then(Value::as_str)
                .and_then(|id| Uuid::try_parse(id).ok());
            let (Some(id), Some(collection)) = (id, paths.target(target)) else {
                return Ok(Ok(Value::Null));
            };
            let key = (target.clone(), id);
            if !self.rows.contains_key(&key) {
                if let Some(reader) = self.reader
                    && !reader.0.readable(tenant_tx(tx)?, target, id).await?
                {
                    return Ok(Err(Unread::Hidden));
                }
                let found = store::find(tx, &collection, id, false).await?;
                self.rows.insert(key.clone(), found);
            }
            let Some(found) = self.rows.get(&key).and_then(Option::as_ref) else {
                return Ok(Ok(Value::Null));
            };
            if index == last {
                let end = collection.field(field).map_or(Value::Null, |end| end_value(end, found));
                return Ok(Ok(end));
            }
            row = found.clone();
        }
        Ok(Ok(Value::Null))
    }
}
