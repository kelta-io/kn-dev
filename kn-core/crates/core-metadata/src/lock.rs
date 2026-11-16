//! The record lock of an approval (kn-dev spec p3/11 C11): a write-pipeline check on every update
//! and delete of a user collection's record. While the record has a `PENDING` approval request,
//! the write is `409 RECORD_LOCKED` for every actor but a platform writer: an API caller, a
//! platform administrator, a record tool and a cascade alike. Under `ADMIN_ONLY` an update passes
//! for a caller whose profile is owner-exempt for `edit`, a delete for one exempt for `delete`
//! (D2). The check runs once the write holds the record's row lock, after the owner scope and
//! before the stale-write check; any delete of a locked record cancels its request in the same
//! transaction.
//!
//! The pipeline knows only this trait: core-approvals implements it and `main()` wires it
//! ([`crate::Pipeline::with_record_lock`]).

use futures::future::BoxFuture;
use kn_outbox::PendingReceipt;
use uuid::Uuid;

use crate::error::WriteError;
use crate::hooks::HookContext;
use crate::store::Tx;

/// `409`: the record has a pending approval request.
pub const RECORD_LOCKED: &str = "RECORD_LOCKED";

/// What a pending request lets through (spec p3/11 C1 `recordEditability`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Editability {
    /// Nobody but a platform writer writes the record.
    Locked,
    /// An owner-exempt caller writes it too (D2).
    AdminOnly,
}

impl Editability {
    /// The column and attribute value.
    pub fn parse(value: &str) -> Self {
        match value {
            "ADMIN_ONLY" => Self::AdminOnly,
            // An unknown value locks: the check fails closed.
            _ => Self::Locked,
        }
    }
}

/// The lock's two questions of the approvals store.
pub trait RecordLock: Send + Sync {
    /// The editability of the pending request on record `id` of the collection named
    /// `collection`, if it has one: a probe of the unique partial index, run while the write holds
    /// the record's row lock. Requests key a record by its collection's name, which is immutable.
    fn probe<'a>(
        &'a self,
        tx: &'a mut Tx<'_, '_>,
        collection: &'a str,
        id: Uuid,
    ) -> BoxFuture<'a, Result<Option<Editability>, WriteError>>;

    /// After record `id` of `context.collection` was deleted, in the same transaction: its
    /// pending request is `CANCELLED`, and its pending assignments with it. Returns the events.
    fn deleted<'a>(
        &'a self,
        context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        id: Uuid,
    ) -> BoxFuture<'a, Result<Vec<PendingReceipt>, WriteError>>;
}

/// The `409 RECORD_LOCKED` answer.
pub fn locked() -> WriteError {
    WriteError::Conflict {
        code: RECORD_LOCKED,
        detail: "The record has a pending approval request".into(),
        meta: serde_json::Map::new(),
    }
}
