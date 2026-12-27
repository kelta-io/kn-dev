//! A single-record read's computed `meta` member (kn-dev spec p3/12 C1): what the caller may do
//! with the record now, from the server's own rules. `main()` registers each one explicitly
//! ([`crate::records::RecordsState::with_meta`]). It is served only on `GET
//! /api/{collection}/{id}` over HTTP to a signed-in user: never on a list, an `include`, a write's
//! answer, a record tool's read, a guest's or a platform caller's.
//!
//! Two steps keep the common read cheap: [`RecordMeta::prepare`] decides from the record alone
//! whether the member applies (one indexed lookup in the read's transaction); only then does the
//! read ask the gate what [`MetaCaller`] holds and call [`RecordMeta::finish`].

use core_model::Prefixes;
use futures::future::BoxFuture;
use kn_db::TenantTx;
use serde_json::Value;
use uuid::Uuid;

use crate::error::ApiError;

/// What the read knows of its caller, from its own gate and access stage.
pub struct MetaCaller<'a> {
    /// The signed-in user.
    pub user: Uuid,
    /// The tenant's id prefixes: a member serves every id in its wire form (kn-dev spec p10/09 R14).
    pub prefixes: &'a Prefixes,
    /// Whether the caller holds a system permission now.
    pub holds: &'a (dyn Fn(&str) -> bool + Send + Sync),
    /// The caller passes the record's update gate: the collection's `edit` decision admits this
    /// record (its row scope included).
    pub may_update: bool,
    /// The caller's profile is owner-exempt for `edit` on the collection.
    pub edit_exempt: bool,
    /// The caller's profile is owner-exempt for `delete` on the collection.
    pub delete_exempt: bool,
}

/// One computed `meta` member of a single-record read.
pub trait RecordMeta: Send + Sync + 'static {
    /// The member's name under the resource's `meta`.
    fn member(&self) -> &'static str;

    /// Whether the member applies to record `id` of user collection `collection`, and what the
    /// second step needs: `None` leaves the member out.
    fn prepare<'a>(
        &'a self,
        tx: &'a mut TenantTx<'_>,
        collection: &'a str,
        id: Uuid,
    ) -> BoxFuture<'a, Result<Option<Value>, ApiError>>;

    /// The member's value for `caller`, from what [`Self::prepare`] returned.
    fn finish<'a>(
        &'a self,
        tx: &'a mut TenantTx<'_>,
        prepared: Value,
        caller: &'a MetaCaller<'a>,
    ) -> BoxFuture<'a, Result<Value, ApiError>>;
}
