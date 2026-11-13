//! Record reads of a capability (kn-dev spec p4/11 → Host functions, How the verdict joins the
//! transaction). **A security path.**
//!
//! A host read does not run on the guest runtime. The guest's future sends it over a channel
//! ([`ChannelHost`]) to the write's own task, which serves it on the write's transaction
//! ([`Reader::serve`]) and answers. So there is no second connection, and a bulk write's earlier
//! records are visible.
//!
//! - A read goes through the install's service principal, never the caller: the record entry's
//!   list or get, so authorization, field security, owner scope and encryption apply as on the
//!   public API. A sealed value is never opened.
//! - A capability reads only the collections its `reads` declares (`not-declared`).
//! - Each read runs in its own savepoint, with the statement timeout at the call's remaining
//!   deadline (at least 1 ms), restored after. A failed read rolls back to its savepoint and the
//!   guest sees `unavailable`; if the transaction cannot go on, the write fails
//!   ([`Served::Broken`]), whatever the hook's failure policy.
//! - A host function returns `read-error`; it never traps the guest.

use std::time::Duration;

use axum::http::StatusCode;
use core_api::RecordsState;
use core_api::records::ToolOperation;
use core_authz::records::RecordGate;
use core_wasm::{Host, ReadError};
use futures::future::BoxFuture;
use kn_db::{TenantId, TenantTx};
use serde_json::Value;
use tokio::sync::{mpsc, oneshot};
use uuid::Uuid;

use super::input::resource_json;
use crate::record_tools;

/// One read a guest asked for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Read {
    /// `records.get`.
    Get {
        /// The collection.
        collection: String,
        /// The record's id.
        id: String,
    },
    /// `records.find`.
    Find {
        /// The collection.
        collection: String,
        /// The filter: `filter[…]` query parameters, URL-encoded and `&`-joined.
        filter: String,
        /// The most records, already clamped by the sandbox.
        limit: u32,
    },
}

/// A read's answer: each record a JSON text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Answer {
    /// `get`'s.
    One(Option<String>),
    /// `find`'s.
    Many(Vec<String>),
}

/// A read on its way to the write's task.
pub(crate) struct Request {
    pub(crate) read: Read,
    /// What is left of the call's deadline: the read's statement timeout.
    pub(crate) remaining: Duration,
    pub(crate) reply: oneshot::Sender<Result<Answer, ReadError>>,
}

/// The guest's side: a [`Host`] that owns nothing of the write but a channel to its task.
pub(crate) struct ChannelHost {
    requests: mpsc::Sender<Request>,
}

/// The channel of one call: the guest's host and the write's receiver.
pub(crate) fn channel() -> (ChannelHost, mpsc::Receiver<Request>) {
    let (requests, receiver) = mpsc::channel(1);
    (ChannelHost { requests }, receiver)
}

impl ChannelHost {
    async fn ask(&mut self, read: Read, remaining: Duration) -> Result<Answer, ReadError> {
        let (reply, answer) = oneshot::channel();
        let request = Request { read, remaining, reply };
        // A write's task that is gone answers nothing: the read could not run now.
        self.requests.send(request).await.map_err(|_| ReadError::Unavailable)?;
        answer.await.unwrap_or(Err(ReadError::Unavailable))
    }
}

impl Host for ChannelHost {
    fn get<'a>(
        &'a mut self,
        collection: &'a str,
        id: &'a str,
        remaining: Duration,
    ) -> BoxFuture<'a, Result<Option<String>, ReadError>> {
        Box::pin(async move {
            let read = Read::Get {
                collection: collection.to_owned(),
                id: id.to_owned(),
            };
            match self.ask(read, remaining).await? {
                Answer::One(found) => Ok(found),
                Answer::Many(_) => Err(ReadError::Unavailable),
            }
        })
    }

    fn find<'a>(
        &'a mut self,
        collection: &'a str,
        filter: &'a str,
        limit: u32,
        remaining: Duration,
    ) -> BoxFuture<'a, Result<Vec<String>, ReadError>> {
        Box::pin(async move {
            let read = Read::Find {
                collection: collection.to_owned(),
                filter: filter.to_owned(),
                limit,
            };
            match self.ask(read, remaining).await? {
                Answer::Many(found) => Ok(found),
                Answer::One(_) => Err(ReadError::Unavailable),
            }
        })
    }
}

/// What serving one read came to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Served {
    /// The guest's answer.
    Answered(Result<Answer, ReadError>),
    /// The read failed and its savepoint could not be restored: the write's transaction cannot
    /// go on. The guest is told `unavailable`, and the write fails `503 unavailable`.
    Broken,
}

/// The write's side of one call's reads.
pub(crate) struct Reader<'a> {
    pub(crate) records: &'a RecordsState<RecordGate>,
    pub(crate) tenant: TenantId,
    /// The install's service principal.
    pub(crate) principal: Uuid,
    /// The capability's `reads`.
    pub(crate) declared: &'a [String],
    /// `wasm.write.max-read-records`.
    pub(crate) max_records: u32,
    /// The request's correlation id, for the read's own context.
    pub(crate) correlation: Uuid,
}

/// The query parameters of a `find`: the guest's filters, a page of `limit` and the id order.
/// `Err` is the `invalid-filter` text.
pub(crate) fn find_params(filter: &str, limit: u32) -> Result<Vec<(String, String)>, String> {
    let mut params: Vec<(String, String)> = Vec::new();
    for (key, value) in url::form_urlencoded::parse(filter.as_bytes()) {
        if !key.starts_with("filter[") {
            return Err(format!("'{}' is no filter[…] parameter", printable(&key)));
        }
        params.push((key.into_owned(), value.into_owned()));
    }
    params.push(("page[size]".to_owned(), limit.max(1).to_string()));
    params.push(("sort".to_owned(), "id".to_owned()));
    Ok(params)
}

fn printable(text: &str) -> String {
    text.chars().filter(|c| !c.is_control()).take(64).collect()
}

/// A refusal of the record entry as the guest's `read-error`.
fn refusal(error: &core_api::ApiError, find: bool) -> Result<Answer, ReadError> {
    let status = error.status();
    if status == StatusCode::NOT_FOUND && !find {
        // A record that does not exist, or that the principal cannot see.
        return Ok(Answer::One(None));
    }
    if status == StatusCode::BAD_REQUEST {
        let detail = error
            .errors()
            .first()
            .and_then(|e| e.get("detail").and_then(Value::as_str).map(printable))
            .unwrap_or_else(|| "the filter does not parse".to_owned());
        return Err(ReadError::InvalidFilter(detail));
    }
    if matches!(
        status,
        StatusCode::FORBIDDEN | StatusCode::UNAUTHORIZED | StatusCode::NOT_FOUND
    ) {
        // The principal's grants no longer allow it: they can narrow after consent.
        return Err(ReadError::Forbidden);
    }
    Err(ReadError::Unavailable)
}

impl Reader<'_> {
    /// Serves `read` on `tx`, the write's own transaction.
    pub(crate) async fn serve(&self, tx: &mut TenantTx<'_>, read: &Read, remaining: Duration) -> Served {
        let (collection, find) = match read {
            Read::Get { collection, .. } => (collection, false),
            Read::Find { collection, .. } => (collection, true),
        };
        if !self.declared.iter().any(|name| name == collection) {
            return Served::Answered(Err(ReadError::NotDeclared));
        }
        let operation = match read {
            Read::Get { id, .. } => ToolOperation::Get(id.clone()),
            Read::Find { filter, limit, .. } => match find_params(filter, (*limit).min(self.max_records)) {
                Ok(params) => ToolOperation::List(params),
                Err(why) => return Served::Answered(Err(ReadError::InvalidFilter(why))),
            },
        };
        // The read's statement timeout is the call's remaining deadline, at least 1 ms; a read in
        // flight is never abandoned, its timeout bounds it on the server.
        let until = tokio::time::Instant::now() + remaining.max(Duration::from_millis(1));
        if tx.bound_statements(Some(until)).await.is_err() {
            return self.after_failure(tx).await;
        }
        let read_result = record_tools::principal_read(
            self.records,
            self.tenant,
            self.principal,
            tx,
            collection,
            operation,
            self.correlation,
        )
        .await;
        let restored = tx.bound_statements(None).await.is_ok();
        match read_result {
            Ok(document) if restored => Served::Answered(Ok(answer(&document, find))),
            Ok(_) => self.after_failure(tx).await,
            Err(error) => {
                let mapped = refusal(&error, find);
                if matches!(mapped, Err(ReadError::Unavailable)) {
                    tracing::error!(
                        status = error.status().as_u16(),
                        code = error.code(),
                        collection = %printable(collection),
                        "a wasm capability's record read failed"
                    );
                }
                if !restored || matches!(mapped, Err(ReadError::Unavailable)) {
                    return match self.after_failure(tx).await {
                        Served::Broken => Served::Broken,
                        Served::Answered(_) => Served::Answered(mapped),
                    };
                }
                Served::Answered(mapped)
            }
        }
    }

    /// After a failed read: whether the write's transaction still runs statements. The read's
    /// savepoint was rolled back by the record entry; a transaction that is aborted all the same
    /// cannot be restored.
    async fn after_failure(&self, tx: &mut TenantTx<'_>) -> Served {
        let alive = sqlx::query_scalar::<_, i32>("SELECT 1")
            .fetch_one(tx.conn())
            .await
            .is_ok()
            && tx.bound_statements(None).await.is_ok();
        if alive {
            Served::Answered(Err(ReadError::Unavailable))
        } else {
            Served::Broken
        }
    }
}

/// The record entry's document as the guest's answer.
fn answer(document: &Value, find: bool) -> Answer {
    let text = |resource: &Value| Value::Object(resource_json(resource)).to_string();
    if find {
        Answer::Many(
            document
                .get("data")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .map(text)
                .collect(),
        )
    } else {
        Answer::One(document.get("data").filter(|data| data.is_object()).map(text))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_find_takes_filters_only_in_id_order() {
        let params = find_params("filter[name][eq]=a%20b&filter[code][in]=x,y", 7).unwrap();
        assert_eq!(
            params,
            [
                ("filter[name][eq]".to_owned(), "a b".to_owned()),
                ("filter[code][in]".to_owned(), "x,y".to_owned()),
                ("page[size]".to_owned(), "7".to_owned()),
                ("sort".to_owned(), "id".to_owned()),
            ]
        );
        assert_eq!(
            find_params("", 0).unwrap()[0],
            ("page[size]".to_owned(), "1".to_owned())
        );
        for refused in ["sort=-name", "include=owner", "page[size]=1000", "fields[x]=secret"] {
            assert!(find_params(refused, 5).is_err(), "{refused}");
        }
    }

    #[test]
    fn a_documents_records_are_flat_json_texts() {
        let document = serde_json::json!({"data": [{
            "type": "orders", "id": "0198c2c0-0000-7000-8000-000000000001",
            "attributes": {"name": "a", "total": 3},
            "relationships": {"account": {"data": {"type": "accounts", "id": "acc-1"}}, "lines": {"data": []}},
            "links": {"self": "/x"}
        }]});
        let Answer::Many(found) = answer(&document, true) else {
            panic!("a find answers many");
        };
        let record: Value = serde_json::from_str(&found[0]).unwrap();
        assert_eq!(
            record,
            serde_json::json!({"name": "a", "total": 3, "account": "acc-1", "id": "0198c2c0-0000-7000-8000-000000000001"})
        );
        assert_eq!(answer(&serde_json::json!({"data": null}), false), Answer::One(None));
    }

    #[tokio::test]
    async fn a_host_whose_write_is_gone_reads_unavailable() {
        let (mut host, receiver) = channel();
        drop(receiver);
        let read = host.get("orders", "x", Duration::from_secs(1)).await;
        assert_eq!(read, Err(ReadError::Unavailable));
    }
}
