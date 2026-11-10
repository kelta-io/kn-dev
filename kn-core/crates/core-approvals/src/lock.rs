//! The record lock (kn-dev spec p3/11 C11): the pipeline's probe of the pending request on a
//! record, and the cancel a delete of a locked record implies.

use core_metadata::WriteError;
use core_metadata::hooks::HookContext;
use core_metadata::lock::{Editability, RecordLock};
use core_metadata::store::Tx;
use futures::FutureExt as _;
use futures::future::BoxFuture;
use kn_outbox::PendingReceipt;
use uuid::Uuid;

use crate::{acting_user, cancel_pending, ending, store, write_request};

/// The approvals store's answers to the pipeline's lock check.
pub struct Lock;

impl RecordLock for Lock {
    fn probe<'a>(
        &'a self,
        tx: &'a mut Tx<'_, '_>,
        collection: &'a str,
        id: Uuid,
    ) -> BoxFuture<'a, Result<Option<Editability>, WriteError>> {
        async move {
            Ok(store::pending_on(tx, collection, id)
                .await?
                .map(|(_, editability)| Editability::parse(&editability)))
        }
        .boxed()
    }

    fn deleted<'a>(
        &'a self,
        context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        id: Uuid,
    ) -> BoxFuture<'a, Result<Vec<PendingReceipt>, WriteError>> {
        async move {
            let Some((request, _)) = store::pending_on(tx, context.collection.name(), id).await? else {
                return Ok(Vec::new());
            };
            let user = acting_user(&context);
            let mut pending = cancel_pending(&context, tx, request, user).await?;
            pending.extend(write_request(&context, tx, request, user, ending("CANCELLED", user)).await?);
            Ok(pending)
        }
        .boxed()
    }
}
