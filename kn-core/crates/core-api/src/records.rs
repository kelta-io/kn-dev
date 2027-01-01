//! The record routes (spec p1/08 → Request contract), generic over the [`Gate`] that verifies
//! the caller and runs the access stage. For every request, in order:
//!
//! 1. the request id (`kn-service`'s layer; C4);
//! 2. the identity and the URL's tenant ([`Gate::identify`]: `401`, `404 TENANT_NOT_FOUND`);
//! 3. the route (the router: `404`, `405`);
//! 4. the transaction (a read snapshot for reads, C30) and the caller read in it
//!    ([`Gate::caller`]: `401` for a missing or inactive user);
//! 5. the collection (`404`; C21: a name the registry does not know is read from the database);
//! 6. read-only on a write (`403 READ_ONLY_COLLECTION`);
//! 7. the access stage ([`Gate::access`]: `401`, `403`);
//! 8. the body or the query (`400`; the type and id checks of a write, `409`/`403`: spec p2/40
//!    rule 6). `406`, `415` and an unadmitted query parameter were answered before step 2 by
//!    kn-jsonapi's negotiation layer (spec p2/40 D3);
//! 10. the engine (lock, `If-Match`, the pipeline's stages), then the definition check (C21);
//! 11. the answer, after the commit.
//!
//! A definition that changed under the request (C21) starts again at step 4 in a new
//! transaction with the same request id, reading the definition from the database (`FOR SHARE`
//! on a write); a second change answers `503 DATABASE_BUSY`. The whole request runs under
//! `api.request-timeout-seconds`: past it, it answers `503 QUERY_TIMEOUT` and nothing commits.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::Response;
use core_events::ConfigDispatcher;
use core_metadata::admission::{Admissions, Write};
use core_metadata::history::data as history_data;
use core_metadata::protection::Sealed;
use core_metadata::{Actor, Request, WriteError};
use core_model::Collection;
use core_query::{
    DeleteOptions, DiffTarget, Engine, EngineError, Fresh, Page, PageLimits, QueryError, ReadScope, Resolved,
};
use core_query::{aggregate, grammar, include, running};
use core_settings::api::RequestHead;
use futures::future::BoxFuture;
use kn_db::{Db, DbError, TenantScope, TenantTx};
use kn_jsonapi::{Document, LinkBuilder};
use kn_service::RequestId;
use kn_service::assertion::Credential;
use kn_settings::{Settings, View};
use opentelemetry::metrics::Counter;
use serde_json::{Value, json};
use url::form_urlencoded;
use uuid::Uuid;

use crate::body::Target;
use crate::error::{ApiError, Context};
use crate::extension::{self as record_extension, RecordExtension};
use crate::record_scope::{self, Scoped};
use crate::{body, etag, field_gate, jsonapi};

/// `query.page-size.default`.
pub const PAGE_SIZE_DEFAULT: &str = "query.page-size.default";
/// `query.page-size.max-http`.
pub const PAGE_SIZE_MAX_HTTP: &str = "query.page-size.max-http";
/// `query.page-size.max-internal`: a record tool's largest page (kn-dev spec p3/06 C9).
pub const PAGE_SIZE_MAX_INTERNAL: &str = "query.page-size.max-internal";
/// `flows.record-query.page-size`: a record tool's page when its task names none (C9).
pub const FLOWS_PAGE_SIZE: &str = "flows.record-query.page-size";
/// `query.filter.in-max-values` (C18).
pub const IN_MAX_VALUES: &str = "query.filter.in-max-values";
/// `query.hierarchy.max-depth` (kn-dev spec p2/42 R14).
pub const HIERARCHY_MAX_DEPTH: &str = "query.hierarchy.max-depth";
/// `query.cascade.max-records` (C22).
pub const CASCADE_MAX_RECORDS: &str = "query.cascade.max-records";
/// `api.request-timeout-seconds` (finding 20).
pub const REQUEST_TIMEOUT_SECONDS: &str = "api.request-timeout-seconds";
/// `api.retry-after-seconds` (finding 16).
pub const RETRY_AFTER_SECONDS: &str = "api.retry-after-seconds";
/// The system permission a setup screen needs (spec p1/04); a config type's history needs it too
/// (spec p2/19 annex §5).
pub const VIEW_SETUP: &str = "VIEW_SETUP";
/// The `403` detail of a config type's history without [`VIEW_SETUP`].
pub const SETUP_HISTORY_REQUIRED: &str = "Reading the config needs the VIEW_SETUP permission";
/// The system permission the edge requires of a record route; a record tool's actor needs it too
/// (kn-dev spec p3/06 C2).
pub const API_ACCESS: &str = "API_ACCESS";
/// `403`: a record tool on a collection whose `flowAccess` does not allow it (kn-dev spec p3/06 C12).
pub const FLOW_ACCESS_DENIED: &str = "FLOW_ACCESS_DENIED";
/// `api.authz-refresh-wait-ms`: how long a request waits for its tenant's authorization to
/// converge after a config change (a rebuild in progress, or a bundle that moved between the
/// caller's evidence and the collection) before it answers `503`; `0` answers at once.
pub const AUTHZ_REFRESH_WAIT: &str = "api.authz-refresh-wait-ms";

/// What a record request does to its collection, for the access stage.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Operation {
    /// A list or a `GET`.
    Read,
    /// A `POST`.
    Create,
    /// A `PATCH`.
    Update,
    /// A `DELETE`.
    Delete,
}

impl Operation {
    /// The action word of the permission hook's detail (`Insufficient permissions for <action>
    /// on <collection>`, today's gateway text).
    pub fn action(self) -> &'static str {
        match self {
            Operation::Read => "read",
            Operation::Create => "create",
            Operation::Update => "edit",
            Operation::Delete => "delete",
        }
    }

    /// Whether the operation writes.
    pub fn is_write(self) -> bool {
        self != Operation::Read
    }
}

/// A write connection and its private request-bound security admission, when the gate
/// completed a purpose-scoped preparation. Never a serializable/public capability.
pub type WriteTransaction<'a> = (kn_db::TenantTx<'a>, Option<Arc<dyn core_metadata::UserAuthorization>>);

/// The answer of [`Gate::admit_view`].
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ViewDecision {
    /// Admitted now.
    Admitted {
        /// The view's id.
        view: Uuid,
        /// Whether it is a setup view.
        setup: bool,
    },
    /// Missing, inactive, unpublished or refused: one answer for all of them.
    Denied,
    /// The admission could not prove a current answer.
    Unavailable,
    /// The caller's authentication or API access is gone.
    Reauthenticate,
}

/// Steps 2, 4 and 7 of the request contract: who calls, and whether they may. core-authz
/// implements it (a security path, rule 10); this crate only calls it, in order.
pub trait Gate: Send + Sync + 'static {
    /// A verified identity and its tenant (step 2).
    type Identity: Send + Sync + 'static;
    /// The caller, read in the request's transaction (step 4).
    type Caller: Send + Sync + 'static;

    /// The node a transaction of `identity`'s request binds (kn-dev spec p9/03 R39): a verified
    /// user's own node, the root (labelled) for a caller with none. The default is the root.
    fn binding(&self, _identity: &Self::Identity) -> kn_db::NodeBinding {
        kn_db::NodeBinding::root("core-api:records")
    }

    /// Whether `identity` is bound at the tenant's root (kn-dev spec p9/03 R36). The default
    /// is.
    fn at_root(&self, _identity: &Self::Identity) -> bool {
        true
    }

    /// Whether this request reaches the system collection `name` as a node admin (kn-dev spec
    /// p9/07 R33): the tree gate admitted a binding below the root on one of the literal
    /// `subtree-admin` operations of `users`, `org-nodes`, `org-node-types` or `org-assignments`.
    /// Off those operations the collection stays refused below the root (p9/03 R36). The default
    /// admits none.
    fn node_admin(&self, _name: &str) -> bool {
        false
    }

    /// The binding `identity`'s credential holds, `(node, assignment)` (kn-dev spec p9/05 R18,
    /// R19): realtime decides each event once per binding, and probes reach from the node.
    /// `None` for a caller with no bound assignment (a run, a guest); the default.
    fn bound(&self, _identity: &Self::Identity) -> Option<(Uuid, Uuid)> {
        None
    }

    /// Open a write transaction with request-local immutable security evidence. The default
    /// keeps ordinary tenant writes; Core may complete a closed privileged read preparation.
    fn begin_write<'a>(
        &'a self,
        db: &'a kn_db::Db,
        identity: &'a Self::Identity,
        scope: kn_db::TenantScope,
        _collection: &'a str,
        _resource: Option<&'a str>,
        _operation: Operation,
    ) -> BoxFuture<'a, Result<WriteTransaction<'a>, ApiError>> {
        Box::pin(async move {
            Ok((
                db.begin_tenant(&scope, self.binding(identity))
                    .await
                    .map_err(db_error)?,
                None,
            ))
        })
    }

    /// The part of a record tool's call before its step's transaction (kn-dev spec p3/06 C3):
    /// whether the actor's authorization has converged, answered at once (`503 DATABASE_BUSY`
    /// otherwise): a tool never waits. A framework gate has nothing to converge.
    fn ready<'a>(&'a self, _identity: &'a Self::Identity) -> BoxFuture<'a, Result<(), ApiError>> {
        Box::pin(async { Ok(()) })
    }

    /// Whether a write of `collection` may run in a borrowed transaction (kn-dev spec p3/06 C3):
    /// [`Self::begin_write`] takes no preparation or lock of its own for it.
    fn borrows(&self, _collection: &str) -> bool {
        true
    }

    /// The refusals [`Self::begin_write`] makes before it takes a transaction, for a write of
    /// `collection` that runs in a transaction somebody else opened (kn-dev spec p10/02 R8: an
    /// atomic request's operations): a delegated caller's plan-tier collections and the ones that
    /// need a preparation the borrowed transaction cannot give. The default refuses nothing.
    ///
    /// # Errors
    /// The refusal the single route would answer.
    fn group_write_refused(
        &self,
        _identity: &Self::Identity,
        _collection: &str,
        _operation: Operation,
    ) -> Result<(), ApiError> {
        Ok(())
    }

    /// The calling principal, as an idempotency key is scoped to it (kn-dev spec p10/02 R16): the
    /// user, and the install a delegated request acts through. The default is the subject.
    fn principal(&self, identity: &Self::Identity) -> Option<String> {
        self.subject(identity).map(|subject| subject.to_string())
    }

    /// The view runtime's admission for a verified socket identity (spec p2/29 annex §2). A gate
    /// without one proves nothing.
    fn admit_view<'a>(&'a self, _identity: &'a Self::Identity, _view: &'a str) -> BoxFuture<'a, ViewDecision> {
        Box::pin(async { ViewDecision::Unavailable })
    }

    /// Step 2: verifies the request's identity and resolves the URL's tenant.
    fn identify<'a>(&'a self, head: &'a RequestHead) -> BoxFuture<'a, Result<Self::Identity, ApiError>>;

    /// The preflight of a subject-less request (spec p2/25 → Guest answers, step 3): before any
    /// transaction, from the gate's own memory. A gate with no such caller has nothing to refuse.
    fn preflight(&self, _identity: &Self::Identity, _collection: &str, _route: GuestRoute) -> Result<(), ApiError> {
        Ok(())
    }

    /// A list's or an aggregate's query parameters that `collection`'s own read rules refuse
    /// before any read (kn-dev spec p3/11 C13, p3/12 C5: a record path needs both its filters). A
    /// gate with no such rule refuses nothing.
    fn query_refused(&self, _collection: &str, _params: &[(String, String)]) -> Result<(), ApiError> {
        Ok(())
    }

    /// An `_aggregate`'s query parameters that `collection`'s rules at this request's binding
    /// refuse before the parse (kn-dev spec p9/13 R7: a node admin's count of `org-nodes`). A gate
    /// with no such rule refuses nothing.
    fn aggregate_refused(&self, _collection: &str, _params: &[(String, String)]) -> Result<(), ApiError> {
        Ok(())
    }

    /// Whether this request is a guest's: admitted by [`Self::preflight`], with no user.
    fn is_guest(&self, _identity: &Self::Identity) -> bool {
        false
    }

    /// A guest's revocation check (spec p2/25 → Revocation), inside the request's own transaction.
    fn guest_head<'a>(
        &'a self,
        _identity: &'a Self::Identity,
        _tx: &'a mut TenantTx<'_>,
    ) -> BoxFuture<'a, Result<(), ApiError>> {
        Box::pin(async { Ok(()) })
    }

    /// The tenant the request's transaction binds.
    fn scope(&self, identity: &Self::Identity) -> TenantScope;

    /// Step 4: the caller, read in `tx`.
    fn caller<'a>(
        &'a self,
        identity: &'a Self::Identity,
        tx: &'a mut TenantTx<'_>,
    ) -> BoxFuture<'a, Result<Self::Caller, ApiError>>;

    /// Step 7: the access stage for `operation` on `collection`, reading in `tx`: allow (with
    /// the records a read may see: [`ReadScope::All`], or [`ReadScope::Rows`] when an access
    /// hook narrowed it), or refuse. A write's scope is ignored.
    fn access<'a>(
        &'a self,
        caller: &'a Self::Caller,
        tx: &'a mut TenantTx<'_>,
        collection: &'a Collection,
        operation: Operation,
    ) -> BoxFuture<'a, Result<ReadScope, ApiError>>;

    /// Adds relationship display metadata to already projected read resources. Only linkage
    /// that survived row, field, and sparse-fieldset filtering is available here.
    fn label_relationships<'a>(
        &'a self,
        _tx: &'a mut TenantTx<'_>,
        _collection: &'a Collection,
        _resources: &'a mut [Value],
    ) -> BoxFuture<'a, Result<(), ApiError>> {
        Box::pin(async { Ok(()) })
    }

    /// The fields that name one record of another collection when the list of the collection
    /// `name` may be read through that record (kn-dev spec p3/12 C6): `None`, the default, for a
    /// collection with no record scope.
    fn record_scope_of(&self, _name: &str) -> Option<crate::record_scope::RecordPair> {
        None
    }

    /// The record scope of `collection` for `caller` (kn-dev spec p3/12 C6), reading in `tx`:
    /// asked only after [`Self::access`] refused the list and the request named one record by
    /// [`Self::record_scope_of`]'s pair, whose read gate the caller ran as `through.record`. The
    /// default refuses, as the access stage did.
    fn record_scope<'a>(
        &'a self,
        _caller: &'a Self::Caller,
        _tx: &'a mut TenantTx<'_>,
        collection: &'a Collection,
        _through: &'a crate::record_scope::Through<'a>,
    ) -> BoxFuture<'a, Result<ReadScope, ApiError>> {
        Box::pin(async move { Err(ApiError::forbidden(Operation::Read.action(), collection.name())) })
    }

    /// The record that row `id` of `collection` is about, for a collection whose reads follow
    /// their subject (kn-dev spec p10/01 R28): its collection's name and its id. `None`, the
    /// default, for every other collection or a row that is none.
    fn subject_of<'a>(
        &'a self,
        _tx: &'a mut TenantTx<'_>,
        _collection: &'a Collection,
        _id: &'a str,
    ) -> BoxFuture<'a, Result<Option<(String, Uuid)>, ApiError>> {
        Box::pin(async { Ok(None) })
    }

    /// The scope of the answer to a create or an update of `collection` whose caller the access
    /// stage refuses its read (kn-dev spec p8/25 R10): `None`, the default, for every collection
    /// whose answers follow the read.
    fn written_scope(&self, _caller: &Self::Caller, _collection: &Collection) -> Option<ReadScope> {
        None
    }

    /// The reference field that names a user when the collection `name` may be listed by it for
    /// that user alone (kn-dev spec p8/25 R17); `None`, the default.
    fn assigned_field(&self, _name: &str) -> Option<&'static str> {
        None
    }

    /// The records the rows assigned to `caller` are about, as `(collection, id)`: asked only
    /// for a list by [`Self::assigned_field`].
    /// `user` is the filter's value: `403` unless it is the caller.
    fn assigned_records<'a>(
        &'a self,
        _caller: &'a Self::Caller,
        _tx: &'a mut TenantTx<'_>,
        _user: Uuid,
    ) -> BoxFuture<'a, Result<Vec<(String, Uuid)>, ApiError>> {
        Box::pin(async { Ok(Vec::new()) })
    }

    /// The scope of the rows assigned to `caller` about the records of `readable`, those of
    /// [`Self::assigned_records`] the caller reads. The default refuses.
    fn assigned_scope(
        &self,
        _caller: &Self::Caller,
        collection: &Collection,
        _readable: &[Uuid],
    ) -> Result<ReadScope, ApiError> {
        Err(ApiError::forbidden(Operation::Read.action(), collection.name()))
    }

    /// The scope of the caller's own rows of `collection` (kn-dev spec p8/19 R18, R19): asked only
    /// after [`Self::access`] refused the read of one record by id, or of a create's answer.
    /// `None`, the default: the refusal stands. Never a list's scope.
    fn own_scope(&self, _caller: &Self::Caller, _collection: &Collection) -> Result<Option<ReadScope>, ApiError> {
        Ok(None)
    }

    /// The caller's write admissions for `collection` (spec p2/24 → Where admission runs), from
    /// the bundle of the access stage. Required: a write has no default allow.
    fn admissions(
        &self,
        caller: &Self::Caller,
        collection: &Collection,
        operation: Operation,
    ) -> Result<core_metadata::Admissions, ApiError>;

    /// P7 (spec p2/24 §4): a write transaction's first statement, a shared lock on the caller's
    /// row, so a profile move waits for this write. Framework gates have no such row.
    fn lock_caller<'a>(
        &'a self,
        _identity: &'a Self::Identity,
        _tx: &'a mut TenantTx<'_>,
    ) -> BoxFuture<'a, Result<(), ApiError>> {
        Box::pin(async { Ok(()) })
    }

    /// P6 (spec p2/24 §4): that `tx`'s durable revision is still the one the write was admitted
    /// at, holding it shared until commit. `503 DATABASE_BUSY` otherwise.
    fn fence<'a>(
        &'a self,
        _tx: &'a mut TenantTx<'_>,
        _stamp: Option<core_model::AuthorizationVersion>,
    ) -> BoxFuture<'a, Result<(), ApiError>> {
        Box::pin(async { Ok(()) })
    }

    /// Whether the caller is outside the governance tier and `change` writes a definition the
    /// bundle removed from its view (spec p2/24 §6). Framework gates have no field table. `503`
    /// while the bundle is not usable: a rebuild is no refusal.
    ///
    /// # Errors
    /// `503 DATABASE_BUSY` while no authorization bundle is usable.
    fn definition_refused(
        &self,
        _caller: &Self::Caller,
        _change: &crate::field_gate::DefinitionChange<'_>,
    ) -> Result<bool, ApiError> {
        Ok(false)
    }

    /// Whether the caller holds the system permission `permission` (the realtime socket's
    /// `API_ACCESS` re-check, spec p2/02 → Scope changes).
    fn holds(&self, caller: &Self::Caller, permission: &str) -> bool;

    /// Keeps temporary authorization unavailability distinct from a current permission deny.
    fn permission_result(&self, caller: &Self::Caller, permission: &str) -> Result<bool, ApiError> {
        Ok(self.holds(caller, permission))
    }

    /// The internal native media receipt may create its reserved Guest record in the exact
    /// policy-bound collection. The normal caller, access, field and write fences still run.
    fn media_guest_create(
        &self,
        _identity: &Self::Identity,
        _collection: &str,
        _record: Uuid,
    ) -> Result<bool, ApiError> {
        Ok(false)
    }

    /// Whether the caller may read setup history now (spec p2/19 annex §5, option A): a config
    /// type's history routes need `VIEW_SETUP` besides the collection's read. The default asks
    /// [`Self::permission_result`]; core-authz also refuses a portal user.
    fn setup_history(&self, caller: &Self::Caller) -> Result<bool, ApiError> {
        self.permission_result(caller, VIEW_SETUP)
    }

    /// The client address the verified identity carries, for an audit event; never a header's.
    fn client_ip(&self, _identity: &Self::Identity) -> Option<std::net::IpAddr> {
        None
    }

    /// The verified identity's user; `None` for an anonymous caller.
    fn subject(&self, identity: &Self::Identity) -> Option<Uuid>;

    /// The credential behind a `ws` handshake (the assertion's `cexp` and `cjti`, spec p2/02
    /// E10); `None` on every other request.
    fn credential(&self, identity: &Self::Identity) -> Option<Credential>;

    /// Whether the caller may open the realtime socket at all, beyond holding `API_ACCESS` (kn-dev
    /// spec p10/15 R13): an `oidc` caller may; an `app` caller only when its app is active and has
    /// `realtime`; any other method is `403 FORBIDDEN`. The default admits every caller.
    ///
    /// # Errors
    ///
    /// `403` for a caller the socket refuses.
    fn admit_socket(&self, _identity: &Self::Identity) -> Result<(), ApiError> {
        Ok(())
    }

    /// What the caller may do with row `id` of `collection`, one that declares `sharing` (kn-dev
    /// spec p11/02 R10): the write judge's answer, for a page to offer only what works. The default
    /// is nothing.
    fn row_writes<'a>(
        &'a self,
        _caller: &'a Self::Caller,
        _tx: &'a mut TenantTx<'_>,
        _collection: &'a Collection,
        _id: Uuid,
    ) -> BoxFuture<'a, Result<record_extension::RowWrites, ApiError>> {
        Box::pin(async { Ok(record_extension::RowWrites::default()) })
    }

    /// The actor the caller's writes stamp; `None` for a caller who may not write at all (an
    /// anonymous caller an access hook admitted for a read), which answers `401`.
    fn actor(&self, caller: &Self::Caller) -> Option<Actor>;

    /// Refreshes independently verified identity facts before opening a read transaction
    /// (realtime recomputation must not retain a revoked platform-admin fact).
    fn refresh_identity<'a>(
        &'a self,
        _identity: &'a Self::Identity,
    ) -> BoxFuture<'a, Result<Option<Self::Identity>, ApiError>> {
        Box::pin(async { Ok(None) })
    }

    /// Whether a previously admitted immutable read scope still belongs to a usable bundle.
    /// Called again before realtime notification delivery; it performs no I/O/cache fill.
    fn current(&self, _identity: &Self::Identity, _collection: &Collection) -> bool {
        true
    }

    /// Immutable evidence constructed by the verified authentication gate for this caller.
    /// Framework gates without a user authorization stage return none.
    /// Runtime invitation provenance, derived only from the verified request identity.
    fn invitation_initiator(&self, _identity: &Self::Identity) -> Option<core_events::invitations::Initiator> {
        None
    }

    /// Same-transaction source protection proof. Default denies; runtime Core combines
    /// the actual creation marker with its private prepared non-grantee snapshot.
    fn invitation_source_unprotected(
        &self,
        _tx: &TenantTx<'_>,
        _evidence: Option<&dyn core_metadata::UserAuthorization>,
        _created: &core_metadata::pipeline::CreationIdentity,
        _user: Uuid,
    ) -> bool {
        false
    }

    /// Verified request-local user authorization; framework gates may return none.
    fn authorization(
        &self,
        _identity: &Self::Identity,
        _caller: &Self::Caller,
    ) -> Option<Arc<dyn core_metadata::UserAuthorization>> {
        None
    }

    /// `true` when this gate would give `caller` evidence but cannot yet: the tenant's
    /// authorization snapshot is closed while a config change is applied. The attempt then
    /// answers a retryable `503`, not a permission denial.
    fn authorization_converging(&self, _caller: &Self::Caller) -> bool {
        false
    }

    /// Kn-dev spec p9/06 R57, R58: after a read's own transaction committed and before its answer
    /// is sent, the ancestor-read audit of what it returned, in a write transaction of its own.
    /// A refused enqueue fails the read with the audit's answer. A gate without the audit log
    /// writes nothing.
    fn ancestor_read<'a>(
        &'a self,
        _identity: &'a Self::Identity,
        _pipeline: &'a core_metadata::Pipeline,
        _rows: NodeRows,
    ) -> BoxFuture<'a, Result<(), ApiError>> {
        Box::pin(async { Ok(()) })
    }

    /// Kn-dev spec p10/19 R12: the `touch.record-read` of a record get by a profile marked
    /// `reads-and-writes`, coalesced per window, in a write transaction of its own after the read
    /// committed and before its answer is sent. A refused enqueue fails the read. A gate without
    /// the audit log writes nothing.
    fn record_read<'a>(
        &'a self,
        _identity: &'a Self::Identity,
        _pipeline: &'a core_metadata::Pipeline,
        _rows: NodeRows,
    ) -> BoxFuture<'a, Result<(), ApiError>> {
        Box::pin(async { Ok(()) })
    }
}

/// What an HTTP list, get or `include` returned at org nodes (kn-dev spec p9/06 R57): the node
/// of each row of a `treeScope: node` collection in the answer, for the ancestor-read audit
/// ([`Gate::ancestor_read`]). A run's, a bulk job's and a document's reads carry none (R60).
#[derive(Clone, Debug)]
pub struct NodeRows {
    /// The collection the request named.
    pub collection: String,
    /// One node per returned row, the primary data's and every included level's, repeats kept.
    pub nodes: Vec<Uuid>,
    /// The reader, as its writes would name it.
    pub actor: Option<Actor>,
    /// The request id.
    pub correlation: Option<String>,
    /// The request's client.
    pub client: Option<kn_audit::Client>,
    /// A record get by a person whose profile is marked `reads-and-writes`: the record-read touch
    /// (kn-dev spec p10/19 R12), written after the read committed.
    pub touch: Option<core_metadata::touch::ReadTouch>,
}

impl NodeRows {
    /// The node of each row of `records`, when `collection` is node-scoped (a row without one
    /// is not counted).
    fn add(&mut self, collection: &Collection, records: &[core_metadata::store::Record]) {
        if collection.tree.scope != core_model::TreeScope::Node {
            return;
        }
        self.nodes.extend(records.iter().filter_map(|record| {
            record
                .get(core_model::tree::ORG_NODE_FIELD)
                .and_then(Value::as_str)
                .and_then(|node| Uuid::parse_str(node).ok())
        }));
    }
}

/// What the guest preflight keys on (spec p2/25 → Guest answers, step 3).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum GuestRoute {
    /// A read or a write of the collection's records.
    Records(Operation),
    /// `_history` (of a record or a collection), `_history/{version}`, `_diff` or `_revert`: never a
    /// guest's.
    History,
}

/// Nonpersisted setup checks share the record gate and bounded request deadline.
pub async fn formula_check<G: Gate>(
    State(state): State<RecordsState<G>>,
    request_id: RequestId,
    head: RequestHead,
    bytes: Bytes,
) -> Response {
    let ctx = context(request_id, &head, &state.settings);
    let seconds = state.settings.platform().u64_or(REQUEST_TIMEOUT_SECONDS, 25);
    let work = crate::formula_checks::serve(
        &*state.gate,
        &state.engine,
        &state.db,
        &state.settings,
        &ctx,
        &head,
        &bytes,
    );
    let mut response = match tokio::time::timeout(Duration::from_secs(seconds), work).await {
        Ok(Ok(response)) => response,
        Ok(Err(error)) => ctx.error(error),
        Err(_) => ctx.error(ApiError::from(core_query::EngineError::Timeout)),
    };
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

/// Counts of record-request attempts and stale-definition retries (C21).
#[derive(Clone, Debug)]
struct Metrics {
    attempts: Counter<u64>,
    retries: Counter<u64>,
}

/// The record routes' state.
pub struct RecordsState<G> {
    pub(crate) gate: Arc<G>,
    pub(crate) engine: Engine,
    pub(crate) db: Db,
    pub(crate) settings: Settings,
    pub(crate) dispatcher: ConfigDispatcher,
    metrics: Metrics,
    extensions: Arc<BTreeMap<String, Arc<dyn RecordExtension>>>,
    metas: Arc<Vec<Arc<dyn crate::record_meta::RecordMeta>>>,
    assignee_access: Option<Arc<dyn crate::assigned::AssigneeAccess>>,
}

impl<G> Clone for RecordsState<G> {
    fn clone(&self) -> Self {
        Self {
            gate: self.gate.clone(),
            engine: self.engine.clone(),
            db: self.db.clone(),
            settings: self.settings.clone(),
            dispatcher: self.dispatcher.clone(),
            metrics: self.metrics.clone(),
            extensions: self.extensions.clone(),
            metas: self.metas.clone(),
            assignee_access: self.assignee_access.clone(),
        }
    }
}

impl<G> std::fmt::Debug for RecordsState<G> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RecordsState").finish_non_exhaustive()
    }
}

impl<G: Gate> RecordsState<G> {
    /// The wire id of the system collection `collection`'s record `id`, for a route that reads a row
    /// it wrote back through the generic read (kn-dev spec p10/09 R2).
    #[must_use]
    pub fn wire_id(&self, collection: &str, id: Uuid) -> String {
        self.engine
            .pipeline()
            .registry()
            .prefixes()
            .wire(collection, &id.to_string())
    }

    /// The stored UUID of a path id of the system collection or register resource `collection`
    /// (kn-dev spec p10/09 R21): `None` for a malformed, wrong-prefix or bare id, which the caller
    /// answers as an unknown record.
    #[must_use]
    pub fn stored_id(&self, collection: &str, text: &str) -> Option<Uuid> {
        self.engine
            .pipeline()
            .registry()
            .prefixes()
            .stored(collection, text)
            .ok()
    }

    /// The state: `gate` admits callers, `engine` runs the requests in `db`'s transactions,
    /// `settings` holds the limits, `dispatcher` echoes a committed write's `ConfigChanged`.
    pub fn new(gate: G, engine: Engine, db: Db, settings: Settings, dispatcher: ConfigDispatcher) -> Self {
        let meter = opentelemetry::global::meter("kn-core");
        Self {
            gate: Arc::new(gate),
            engine,
            db,
            settings,
            dispatcher,
            metrics: Metrics {
                attempts: meter
                    .u64_counter("kn.records.attempts")
                    .with_description("Record request attempts, retries included (spec p1/08 C21).")
                    .build(),
                retries: meter
                    .u64_counter("kn.records.retries")
                    .with_description("Record requests retried on a changed definition (spec p1/08 C21).")
                    .build(),
            },
            extensions: Arc::new(BTreeMap::new()),
            metas: Arc::new(Vec::new()),
            assignee_access: None,
        }
    }

    /// The same state with `access` answering whether an assignee reads the record (kn-dev spec
    /// p8/25 Q9). Wired once, in `main()`.
    #[must_use]
    pub fn with_assignee_access(mut self, access: Arc<dyn crate::assigned::AssigneeAccess>) -> Self {
        self.assignee_access = Some(access);
        self
    }

    /// The same state with `meta` computing a member of a single-record read's `meta` (kn-dev
    /// spec p3/12 C1). Wired once, in `main()`.
    #[must_use]
    pub fn with_meta(mut self, meta: Arc<dyn crate::record_meta::RecordMeta>) -> Self {
        let mut metas = (*self.metas).clone();
        metas.push(meta);
        self.metas = Arc::new(metas);
        self
    }

    /// The same state with `extension` serving the collection `collection` (spec p3/05 C3, C5):
    /// its input-only attributes and its computed attributes. Wired once, in `main()`.
    #[must_use]
    pub fn with_extension(mut self, collection: &str, extension: Arc<dyn RecordExtension>) -> Self {
        let mut extensions = (*self.extensions).clone();
        extensions.insert(collection.to_owned(), extension);
        self.extensions = Arc::new(extensions);
        self
    }

    /// The same state for one write that carries `input` (kn-dev spec p3/07 C9): input-only
    /// values a static route read itself, never a body's. A collection with a record extension
    /// takes its body's in their place, so a route uses this only for one without.
    #[must_use]
    pub fn with_input_only(&self, input: Arc<core_metadata::InputOnly>) -> Self {
        let mut state = self.clone();
        state.engine = state.engine.with_input_only(input);
        state
    }

    fn extension(&self, collection: &str) -> Option<&Arc<dyn RecordExtension>> {
        self.extensions.get(collection)
    }

    /// The write-only inputs `collection`'s record extension serves in its definition (kn-dev
    /// spec p6/09 C18); none without an extension.
    pub fn served_inputs(&self, collection: &str) -> &'static [core_metadata::collection_schema::InputAttribute] {
        self.extension(collection)
            .map_or(&[], |extension| extension.served_inputs())
    }

    /// The engine.
    pub fn engine(&self) -> &Engine {
        &self.engine
    }

    /// The gate: a static route beside the record routes admits its callers through it
    /// (spec p3/05 C15's credential tests).
    pub fn gate(&self) -> &G {
        &self.gate
    }

    /// The database.
    pub fn db(&self) -> &Db {
        &self.db
    }

    /// The settings.
    pub fn settings(&self) -> &Settings {
        &self.settings
    }

    /// Commits a write with its `pending` events, then applies its configuration changes here too.
    pub async fn commit(&self, tx: TenantTx<'_>, pending: Vec<kn_outbox::PendingReceipt>) -> Result<(), ApiError> {
        let outbox = self.engine.pipeline().emitter().outbox();
        let receipts = outbox.commit(tx, pending).await.map_err(|e| ApiError::internal(&e))?;
        for receipt in &receipts {
            if let Err(error) = self.dispatcher.echo(receipt).await {
                // The NATS delivery of the same event applies it shortly.
                tracing::warn!(%error, "local echo of a record write failed");
            }
        }
        Ok(())
    }
}

/// The tenant slug of a `/{slug}/api/…` path.
fn slug_of(path: &str) -> &str {
    path.trim_start_matches('/').split('/').next().unwrap_or("")
}

/// The path as core received it, without the tenant prefix or query string.
pub fn path_without_tenant(path: &str) -> String {
    let rest = path.trim_start_matches('/');
    match rest.split_once('/') {
        Some((_, tail)) if tail == "api" || tail.starts_with("api/") => format!("/{tail}"),
        _ => path.to_owned(),
    }
}

/// The context of a request's answers.
pub fn context(request_id: RequestId, head: &RequestHead, settings: &Settings) -> Context {
    Context {
        request_id,
        path: path_without_tenant(head.uri.path()),
        links: LinkBuilder::new(slug_of(head.uri.path())),
        retry_after_secs: settings.platform().u64_or(RETRY_AFTER_SECONDS, 1),
    }
}

/// The query parameters, decoded, in order, repeats kept.
fn params(head: &RequestHead) -> Vec<(String, String)> {
    head.uri
        .query()
        .map(|q| form_urlencoded::parse(q.as_bytes()).into_owned().collect())
        .unwrap_or_default()
}

/// What one record request asks.
enum Op {
    List,
    Get(String),
    Create(Bytes),
    Update(String, Bytes),
    /// `POST /api/record-transitions` (kn-dev spec p10/01 R14): the subject record's id and the body.
    Transition(String, Bytes),
    Delete(String),
    /// `_history` (spec p1/03 → History contract).
    History(String),
    /// The collection's `_history` (spec p2/30 C15).
    CollectionHistory,
    /// `_history/{version}`, the version as sent.
    Version(String, String),
    /// `_diff`.
    Diff(String),
    /// `_revert`.
    Revert(String, Bytes),
    /// `_aggregate` (spec p2/03).
    Aggregate,
}

/// What a request bound below the root is refused before any read (kn-dev spec p9/03 R36, p9/05
/// R13, R14, R16, R25). `tree` is a system collection's `treeScope`, `None` for a user collection.
/// Below the root: every form on a `root` collection; the collection's `_history` and `_revert`
/// on any collection (R13, R14: the tree gate refuses them first); every history form of a system
/// collection, whose history path checks no row condition (R16); and a write of a `root-write`
/// collection, `403 ORG_NODE_READ_ONLY` before any other check of the write (R25). At the root
/// nothing is refused here (R28).
fn refused_off_root(at_root: bool, op: &Op, tree: Option<core_model::TreeScope>) -> Option<ApiError> {
    use core_model::TreeScope;
    if at_root {
        return None;
    }
    let not_enforced = op.unscoped() || tree == Some(TreeScope::Root) || (tree.is_some() && op.history());
    if not_enforced {
        return Some(ApiError::org_node_not_enforced());
    }
    (tree == Some(TreeScope::RootWrite) && op.operation().is_write()).then(ApiError::org_node_read_only)
}

impl Op {
    /// Whether a binding below the root is refused this form on any collection (kn-dev spec p9/05
    /// R13, R14): the collection's history needs an all-row read, and a revert works on system
    /// collections only. Per-record history and `_aggregate` read within the reach (R9, R12).
    fn unscoped(&self) -> bool {
        matches!(self, Op::CollectionHistory | Op::Revert(..))
    }

    /// Whether the form reads history (kn-dev spec p9/05 R16).
    fn history(&self) -> bool {
        matches!(
            self,
            Op::History(_) | Op::CollectionHistory | Op::Version(..) | Op::Diff(_) | Op::Revert(..)
        )
    }

    /// What the guest preflight keys on.
    fn guest_route(&self) -> GuestRoute {
        match self {
            Op::History(_) | Op::CollectionHistory | Op::Version(..) | Op::Diff(_) | Op::Revert(..) => {
                GuestRoute::History
            }
            _ => GuestRoute::Records(self.operation()),
        }
    }

    /// Whether this is one of the history routes.
    fn is_history(&self) -> bool {
        self.guest_route() == GuestRoute::History
    }

    /// The access stage's operation: the history reads are reads of the record, a revert is
    /// an update (spec p1/08 → Routing contract, finding 9).
    fn operation(&self) -> Operation {
        match self {
            Op::List
            | Op::Get(_)
            | Op::History(_)
            | Op::CollectionHistory
            | Op::Version(..)
            | Op::Diff(_)
            | Op::Aggregate => Operation::Read,
            Op::Create(_) => Operation::Create,
            Op::Update(..) | Op::Transition(..) | Op::Revert(..) => Operation::Update,
            Op::Delete(_) => Operation::Delete,
        }
    }
}

/// A `_diff` version parameter (`fromVersion`, `toVersion`; spec p2/40 A13): an integer from
/// 1, or `current` where `current` is allowed (`400 INVALID_QUERY` naming the parameter
/// otherwise).
fn diff_version(params: &[(String, String)], name: &str, current: bool) -> Result<DiffTarget, ApiError> {
    let value = params.iter().rev().find(|(k, _)| k == name).map(|(_, v)| v.trim());
    match value {
        Some("current") if current => Ok(DiffTarget::Current),
        Some(v) => match v.parse::<i64>() {
            Ok(n) if n >= 1 => Ok(DiffTarget::Version(n)),
            _ => Err(QueryError::new(name, diff_detail(name, current)).into()),
        },
        None => Err(QueryError::new(name, diff_detail(name, current)).into()),
    }
}

fn diff_detail(name: &str, current: bool) -> String {
    if current {
        format!("{name} is required: a version number from 1, or current")
    } else {
        format!("{name} is required: a version number from 1")
    }
}

/// The page a history read asks for (spec p2/30 C7, C13): `page[number]` and `page[size]`, with
/// the list's limits.
fn history_page(params: &[(String, String)], view: &View) -> Page {
    let value = |name: &str| params.iter().rev().find(|(k, _)| k == name).map(|(_, v)| v.as_str());
    let limits = PageLimits {
        default_size: view.u64_or(PAGE_SIZE_DEFAULT, 20),
        max_size: view.u64_or(PAGE_SIZE_MAX_HTTP, 200),
    };
    Page::parse(value("page[number]"), value("page[size]"), &limits)
}

/// The filters of `GET /api/{collection}/_history` (spec p2/30 C15): `filter[changeType][eq]` and
/// `filter[recordId][eq]`, nothing else.
fn history_filter(params: &[(String, String)], collection: &Collection) -> Result<history_data::Filter, ApiError> {
    let mut filter = history_data::Filter::default();
    for (name, value) in params.iter().filter(|(name, _)| name.starts_with("filter")) {
        match name.as_str() {
            "filter[changeType][eq]" if ["CREATED", "UPDATED", "DELETED"].contains(&value.as_str()) => {
                filter.change_type = Some(value.clone());
            }
            "filter[changeType][eq]" => {
                return Err(QueryError::new(name, "changeType is CREATED, UPDATED or DELETED".to_owned()).into());
            }
            "filter[recordId][eq]" => {
                // Kn-dev spec p10/09 R23: a record id of the collection, as a wire id.
                let id = collection
                    .prefixes
                    .stored_or_bare(collection.name(), value)
                    .map_err(|problem| {
                        QueryError::new(name, "recordId is a record id".to_owned())
                            .bad_id(problem.reason(), problem.expected().map(|p| p.to_string()))
                    })?;
                filter.record_id = Some(id);
            }
            _ => {
                return Err(QueryError::new(
                    name,
                    "the collection history filters only on changeType and recordId, with eq".to_owned(),
                )
                .into());
            }
        }
    }
    Ok(filter)
}

/// Why an attempt did not answer.
pub(crate) enum Failure {
    /// The definition changed under the attempt (C21).
    Stale,
    /// The answer.
    Api(ApiError),
}

impl Failure {
    /// See [`ApiError::at_relationships`].
    fn at_relationships(self, relationships: &std::collections::BTreeSet<String>) -> Self {
        match self {
            Failure::Api(error) => Failure::Api(error.at_relationships(relationships)),
            stale @ Failure::Stale => stale,
        }
    }
}

impl From<ApiError> for Failure {
    fn from(error: ApiError) -> Self {
        Failure::Api(error)
    }
}

impl From<QueryError> for Failure {
    fn from(error: QueryError) -> Self {
        Failure::Api(error.into())
    }
}

impl From<EngineError> for Failure {
    fn from(error: EngineError) -> Self {
        match error {
            EngineError::StaleDefinition(_) => Failure::Stale,
            other => Failure::Api(other.into()),
        }
    }
}

/// A stored value that breaks a member rule (D7) is a server fault: `500`, the cause logged.
fn document_error(error: kn_jsonapi::DocumentError) -> ApiError {
    ApiError::internal(&error)
}

pub(crate) fn db_error(error: DbError) -> ApiError {
    match error {
        DbError::OrgNodeOffboarding { offboarding } => WriteError::frozen(&offboarding, None).into(),
        DbError::Ledger(refusal) => WriteError::ledger_refusal(refusal).into(),
        DbError::StatementTimeout => ApiError::timeout(),
        DbError::PoolTimeout | DbError::Deadlock | DbError::SerializationFailure | DbError::LockTimeout => {
            ApiError::busy(&error.to_string())
        }
        other => ApiError::internal(&other),
    }
}

/// An `_aggregate` read, prepared: the parsed query and the limits [`Engine::aggregate`] takes.
#[derive(Debug)]
pub struct AggregateRead {
    /// The query, its walks bound to the scope (kn-dev spec p2/42).
    pub query: aggregate::AggregateQuery,
    /// `query.aggregate.max-groups`.
    pub max_groups: u64,
    /// `query.aggregate.avg-scale`.
    pub avg_scale: u32,
}

/// Step 9 of `GET /{slug}/api/{collection}/_aggregate`, after the access stage (spec p2/03,
/// kn-dev spec p2/43): the gate's query refusal, a guest's and the field set's hidden names
/// (spec p2/24 §7 step 3), the parse under the tenant's limits in `view`, and the hierarchy
/// bound. `narrowing` holds more filter sets (kn-dev spec p8/09 R12: a metric's filter, a ratio
/// side's, a query's dimension filters), each parsed on its own and ANDed to the query's, so a
/// repeated parameter can never widen one of them. The record route and the metric routes share
/// it: one preparation of every aggregate.
///
/// # Errors
/// The refusals of the route: `403` for a hidden name, `400` for a parse error.
pub fn aggregate_read<G: Gate>(
    gate: &G,
    identity: &G::Identity,
    view: &View,
    collection: &Collection,
    scope: &ReadScope,
    params: &[(String, String)],
    narrowing: &[Vec<(String, String)>],
) -> Result<AggregateRead, ApiError> {
    let in_max = usize::try_from(view.u64_or(IN_MAX_VALUES, 200)).unwrap_or(usize::MAX);
    let max_groups = view.u64_or(aggregate::MAX_GROUPS, 1000);
    let limits = aggregate::Limits {
        in_max,
        max_group_by: usize::try_from(view.u64_or(aggregate::MAX_GROUP_BY, 3)).unwrap_or(usize::MAX),
        max_groups,
        // Kn-dev spec p2/43 R8.
        auto_max_buckets: view.u64_or(aggregate::AUTO_MAX_BUCKETS, 100),
        week_start: i8::try_from(view.u64_or(aggregate::WEEK_START, 1)).unwrap_or(1),
        // Kn-dev spec p10/03 R28.
        money_rounding: core_catalogs::money::RoundingMode::parse(
            &view.get_or(aggregate::MONEY_ROUNDING, String::new()),
        )
        .unwrap_or(core_catalogs::money::RoundingMode::HalfEven),
    };
    gate.aggregate_refused(collection.name(), params)?;
    let naming = aggregate::naming_parameters();
    for set in std::iter::once(params).chain(narrowing.iter().map(Vec::as_slice)) {
        gate.query_refused(collection.name(), set)?;
        if gate.is_guest(identity) {
            let names = grammar::guest_names(set, collection, scope, &naming);
            if let Some(refused) = ApiError::all(names.into_iter().map(ApiError::from).collect()) {
                return Err(refused);
            }
        }
        let hidden = grammar::hidden_names(set, collection, scope, &naming).map_err(ApiError::from)?;
        if let Some(refused) = ApiError::all(hidden.into_iter().map(ApiError::from).collect()) {
            return Err(refused);
        }
    }
    let mut query = aggregate::parse(params, collection, scope, limits)?;
    for set in narrowing {
        query.filters.extend(grammar::filters(set, collection, in_max)?);
    }
    // Kn-dev spec p2/42: a walk in an aggregate's filters meets the scope at every step.
    let depth = view.u64_or(HIERARCHY_MAX_DEPTH, core_query::hierarchy::DEFAULT_MAX_DEPTH);
    core_query::hierarchy::bind(&mut query.filters, scope.conditions(), depth);
    let avg_scale = u32::try_from(view.u64_or(aggregate::AVG_SCALE, 6)).unwrap_or(6);
    Ok(AggregateRead {
        query,
        max_groups,
        avg_scale,
    })
}

/// One request, as every attempt sees it.
struct Call<'a, G: Gate> {
    state: &'a RecordsState<G>,
    ctx: &'a Context,
    head: &'a RequestHead,
    identity: &'a G::Identity,
    view: &'a View,
    formula: &'a crate::formulas::FormulaContext,
    name: &'a str,
    op: &'a Op,
    /// The query parameters: the request's own, or a route's in their place ([`list_with`]).
    params: &'a [(String, String)],
    /// Who calls the entry.
    origin: Origin<'a>,
    /// What the request's writes share (kn-dev spec p4/11 C18): one instant, one budget.
    session: &'a core_metadata::extensions::WriteSession,
}

impl<G: Gate> Call<'_, G> {
    /// How `projection` treats sealed values: a request opens them with `keys`; a record tool's
    /// read never opens one (kn-dev spec p3/06 C8).
    fn sealing<'k>(
        &self,
        projection: crate::formulas::Projection<'k>,
        keys: Option<&'k Arc<core_protection::FieldKeys>>,
        tenant: Uuid,
    ) -> crate::formulas::Projection<'k> {
        match self.origin {
            Origin::Http | Origin::Export | Origin::Atomic | Origin::Forms => {
                projection.opening(keys.map(AsRef::as_ref), tenant)
            }
            Origin::Tool(_) | Origin::Bulk(_) | Origin::Calculation(_) | Origin::Documents | Origin::Composed(_) => {
                projection.withholding()
            }
        }
    }
}

/// Who calls the record entry (kn-dev spec p3/06 C3).
#[derive(Clone, Copy)]
enum Origin<'a> {
    /// A request, in its own transaction.
    Http,
    /// A record tool, in a savepoint of its step's transaction.
    Tool(&'a ToolCall<'a>),
    /// A bulk record job's row, in a savepoint of its batch's transaction (kn-dev spec p6/09 C3).
    Bulk(&'a BulkCall<'a>),
    /// A calculation run's result row, in a savepoint of its chunk's transaction (kn-dev spec
    /// p10/06 R10, R18): as a bulk row, with the change source `CALCULATION`.
    Calculation(&'a CalculationCall<'a>),
    /// A document's snapshot read, in its own read-only transaction (kn-dev spec p6/12 C10): a
    /// `GET` with the request's include and sparse fieldset branches and labels, no page limits,
    /// and no sealed value opened.
    Documents,
    /// A form document's read as its signer (kn-dev spec p6/17 R11, R32): as [`Self::Documents`],
    /// but a sealed value is opened, as the signer's own `GET` opens it.
    Forms,
    /// One write of a composed command, in a savepoint of the command's transaction (kn-dev spec
    /// p9/12 R9, R11: a provision's node and seeds): a request's write as its caller, every stage
    /// of `POST /{collection}`, with the id the command derived (a seed's UUIDv5) or a new one.
    Composed(Option<Uuid>),
    /// An offboarding's export page (kn-dev spec p9/12 R30, R31): a list as the requester, in a
    /// savepoint of the page's transaction, as its HTTP read serves the rows (sealed values
    /// opened), with the internal page limits and no include.
    Export,
    /// One operation of an atomic request (kn-dev spec p10/02 R7): a request's write as its caller,
    /// every stage of the single route, in a savepoint of the request's transaction, its answer
    /// served as the single route serves it (sealed values opened).
    Atomic,
}

/// The collection gate a non-HTTP origin adds before the access stage (kn-dev spec p3/06 C12,
/// p6/09 C3).
#[derive(Clone, Copy, PartialEq, Eq)]
enum Borrow {
    /// A request: no gate beyond the access stage.
    None,
    /// A flow's record tool: the collection's `flowAccess`, and a write only where
    /// [`Gate::borrows`] admits it.
    Flow,
    /// A bulk job's row: only where [`Gate::borrows`] admits it, a read or a write; `flowAccess`
    /// is about flows and is not consulted.
    Bulk,
    /// An atomic request's operation: only where [`Gate::borrows`] admits it; `flowAccess` is not
    /// consulted.
    Group,
}

/// What step 10 produced, before the commit.
enum Done {
    /// A read's answer.
    Read(Answer),
    /// A write, its events not yet committed.
    Write(core_metadata::Written),
    /// A firing (kn-dev spec p10/01 R14): the record's write and the transition record it made.
    Transition(Box<core_metadata::lifecycles::Fired>),
}

/// What steps 4 to 7 admitted.
struct Admitted<C> {
    caller: C,
    resolved: Resolved,
    scope: ReadScope,
    /// The record scope's parameters, when the list was admitted through one record (kn-dev spec
    /// p3/12 C6).
    scoped: Option<Scoped>,
}

/// A list or an aggregate of the record API (never a record tool's, never the realtime
/// subscribe), which a record scope may admit (kn-dev spec p3/12 C6).
#[derive(Clone, Copy)]
struct Listing<'a> {
    /// The request's own parameters, without a route's defaults.
    request: &'a [(String, String)],
    /// A list, not an aggregate.
    list: bool,
}

/// Steps 4 to 7 in `tx`: the caller, then [`admit_collection`]. The list path runs it inside its
/// request; [`read_decisions`] runs the same steps for the realtime subscribe. A record tool's
/// actor also needs `API_ACCESS`, as the edge requires of a record route, and the collection the
/// tool's flow access (kn-dev spec p3/06 C2, C12).
#[allow(clippy::too_many_arguments)]
async fn admit<G: Gate>(
    gate: &G,
    engine: &Engine,
    tx: &mut TenantTx<'_>,
    identity: &G::Identity,
    name: &str,
    fresh: Fresh,
    operation: Operation,
    origin: Origin<'_>,
    listing: Option<Listing<'_>>,
    by_id: Option<&str>,
) -> Result<Admitted<G::Caller>, Failure> {
    // 4.
    let caller = gate.caller(identity, tx).await?;
    let media_guest_create = match (origin, operation) {
        (Origin::Composed(Some(record)), Operation::Create) if gate.is_guest(identity) => {
            gate.media_guest_create(identity, name, record)?
        }
        _ => false,
    };
    if matches!(
        origin,
        Origin::Tool(_)
            | Origin::Bulk(_)
            | Origin::Calculation(_)
            | Origin::Documents
            | Origin::Forms
            | Origin::Composed(_)
            | Origin::Atomic
    ) && !media_guest_create
        && !gate.permission_result(&caller, API_ACCESS)?
    {
        return Err(ApiError::unauthorized().into());
    }
    let borrow = match origin {
        Origin::Tool(call) if !call.module_read => Borrow::Flow,
        Origin::Bulk(_) | Origin::Calculation(_) => Borrow::Bulk,
        Origin::Atomic => Borrow::Group,
        Origin::Http | Origin::Tool(_) | Origin::Documents | Origin::Forms | Origin::Composed(_) | Origin::Export => {
            Borrow::None
        }
    };
    let admitted = match admit_collection(gate, engine, tx, &caller, name, fresh, operation, borrow).await {
        // Kn-dev spec p8/19 R19: refused, a read of one record by id may still be of the caller's
        // own rows.
        Err(Failure::Api(refused)) if by_id.is_some() && refused.status() == StatusCode::FORBIDDEN => {
            let resolved = engine.resolve(tx, name, fresh).await?;
            match gate.own_scope(&caller, &resolved.collection)? {
                Some(scope) => Ok((resolved, scope)),
                None => match by_id {
                    // Kn-dev spec p10/01 R28: a row about one record reads as that record does.
                    Some(id) if gate.record_scope_of(name).is_some() => {
                        match gate.subject_of(tx, &resolved.collection, id).await? {
                            Some((subject, record)) => {
                                let scoped = record_scope::Scoped::row(&subject, record);
                                through(gate, engine, tx, &caller, name, fresh, &scoped).await
                            }
                            None => Err(Failure::Api(refused)),
                        }
                    }
                    _ => Err(Failure::Api(refused)),
                },
            }
        }
        admitted => admitted,
    };
    // Kn-dev spec p8/25 R8, R17: a refused list that names no record may be the caller's own
    // assignments.
    if let (Err(Failure::Api(refused)), Some(listing)) = (&admitted, listing)
        && refused.status() == StatusCode::FORBIDDEN
        && let Some(field) = gate.assigned_field(name)
        && gate
            .record_scope_of(name)
            .is_none_or(|pair| record_scope::scoped(listing.request, pair).is_none())
        && crate::assigned::names(listing.request, field)
    {
        let (resolved, scope) =
            crate::assigned::scope(gate, engine, tx, &caller, name, fresh, field, listing.request).await?;
        return Ok(Admitted {
            caller,
            resolved,
            scope,
            scoped: None,
        });
    }
    let pair = listing.and_then(|listing| Some((listing, gate.record_scope_of(name)?)));
    let (resolved, scope) = match (admitted, pair) {
        (Ok(admitted), Some((listing, pair))) => {
            // Kn-dev spec p3/07 C8: the admin's list names the record by both filters or neither.
            if listing.list
                && let Some(missing) = record_scope::unpaired(listing.request, pair)
            {
                return Err(ApiError::new(
                    StatusCode::BAD_REQUEST,
                    "required",
                    format!(
                        "filter[{}] and filter[{}] list one record's rows together",
                        pair.collection, pair.record
                    ),
                )
                .with_source(kn_jsonapi::Source::Parameter(missing))
                .into());
            }
            admitted
        }
        (Err(Failure::Api(refused)), Some((listing, pair))) if refused.status() == StatusCode::FORBIDDEN => {
            // Kn-dev spec p3/12 C6: refused, unless the request names one record by the pair.
            let Some(scoped) = record_scope::scoped(listing.request, pair) else {
                return Err(refused.into());
            };
            let scoped = scoped?;
            let (resolved, scope) = through(gate, engine, tx, &caller, name, fresh, &scoped).await?;
            return Ok(Admitted {
                caller,
                resolved,
                scope,
                scoped: Some(scoped),
            });
        }
        (admitted, _) => admitted?,
    };
    Ok(Admitted {
        caller,
        resolved,
        scope,
        scoped: None,
    })
}

/// The record scope of `name` (kn-dev spec p3/12 C6) for `caller`, whom the access stage refused
/// its list: the record's read gate first, as the caller (an unknown collection, an id that is
/// none, a refused read or a record outside their scope reads no row), then the access stage's
/// record scope.
#[allow(clippy::too_many_arguments)]
async fn through<G: Gate>(
    gate: &G,
    engine: &Engine,
    tx: &mut TenantTx<'_>,
    caller: &G::Caller,
    name: &str,
    fresh: Fresh,
    scoped: &Scoped,
) -> Result<(Resolved, ReadScope), Failure> {
    let resolved = engine.resolve(tx, name, fresh).await?;
    let (target, id) = scoped.named();
    let target = match engine.resolve(tx, target, fresh).await {
        Ok(target) => Some(target),
        Err(EngineError::CollectionNotFound(_)) => None,
        Err(error) => return Err(error.into()),
    };
    let mut readable = None;
    if let Some(target) = &target
        && let Some(uuid) = scoped.subject_id.or_else(|| {
            target
                .collection
                .prefixes
                .stored_or_bare(target.collection.name(), id)
                .ok()
        })
    {
        match gate.access(caller, tx, &target.collection, Operation::Read).await {
            Ok(scope) => {
                if engine.readable(tx, &target.collection, &scope, uuid).await? {
                    readable = Some((scope, uuid));
                }
            }
            Err(error) if error.is_denial() => {}
            Err(error) => return Err(error.into()),
        }
    } else if let (Some(target), true) = (&target, id.is_empty()) {
        // Kn-dev spec p10/01 R28: no record named, the collection read whole.
        match gate.access(caller, tx, &target.collection, Operation::Read).await {
            Ok(scope) if scope.is_all() => readable = Some((scope, Uuid::nil())),
            Ok(_) => {}
            Err(error) if error.is_denial() => {}
            Err(error) => return Err(error.into()),
        }
    }
    let through = record_scope::Through {
        collection: scoped.named().0,
        id,
        record: target
            .as_ref()
            .zip(readable.as_ref())
            .map(|(target, (scope, id))| record_scope::ThroughRecord {
                collection: &target.collection,
                scope,
                id: *id,
            }),
    };
    let scope = gate.record_scope(caller, tx, &resolved.collection, &through).await?;
    Ok((resolved, scope))
}

/// Steps 5 to 7 in `tx` for `caller`: the collection, read-only on a write, a record tool's flow
/// access or a bulk row's borrow (`borrow`), the access stage.
#[allow(clippy::too_many_arguments)]
async fn admit_collection<G: Gate>(
    gate: &G,
    engine: &Engine,
    tx: &mut TenantTx<'_>,
    caller: &G::Caller,
    name: &str,
    fresh: Fresh,
    operation: Operation,
    borrow: Borrow,
) -> Result<(Resolved, ReadScope), Failure> {
    // 5.
    let resolved = engine.resolve(tx, name, fresh).await?;
    let collection = &resolved.collection;
    // 6.
    if operation.is_write() && collection.spec.read_only {
        return Err(ApiError::from(core_metadata::WriteError::ReadOnly(collection.name().to_owned())).into());
    }
    // Kn-dev spec p3/06 C3, C12: before any preparation, and never a collection whose write takes
    // a lock or a preparation of its own transaction.
    if matches!(borrow, Borrow::Bulk | Borrow::Group) && !gate.borrows(collection.name()) {
        // Kn-dev spec p6/09 C3 (review S6): a collection whose write takes a lock or a
        // preparation of its own transaction is never a bulk job's.
        return Err(ApiError::forbidden(operation.action(), collection.name()).into());
    }
    if borrow == Borrow::Flow {
        let access = collection.spec.flow_access;
        let allowed = if operation.is_write() {
            access.writes() && gate.borrows(collection.name())
        } else {
            access.reads()
        };
        if !allowed {
            return Err(ApiError::new(
                StatusCode::FORBIDDEN,
                FLOW_ACCESS_DENIED,
                format!("Flows may not {} {}", operation.action(), collection.name()),
            )
            .into());
        }
    }
    // 7.
    let scope = gate.access(caller, tx, collection, operation).await?;
    Ok((resolved, scope))
}

/// **The record admission of a `PATCH` of `id`**, with no body and no write: the steps a
/// `PATCH /{slug}/api/{collection}/{id}` runs before its stages (7: the access stage for update;
/// the caller's write admissions; then [`Engine::admit_update`]: the locked record in the
/// caller's edit scope, the admission entry and stage 1a), in the caller's write transaction
/// `tx`. A route that writes one record's state as an update would (a credential test, spec
/// p3/05 C15) admits through it, so it answers as that `PATCH`: a row outside the edit scope is
/// `404`, a refused permission `403`. The stored record.
#[allow(clippy::too_many_arguments)]
pub async fn admit_update<G: Gate>(
    gate: &G,
    engine: &Engine,
    tx: &mut TenantTx<'_>,
    caller: &G::Caller,
    collection: &Collection,
    id: &str,
    correlation_id: Option<&str>,
    client: Option<&kn_audit::Client>,
) -> Result<core_metadata::store::Record, ApiError> {
    let scope = gate.access(caller, tx, collection, Operation::Update).await?;
    let admissions = gate.admissions(caller, collection, Operation::Update)?;
    let actor = gate.actor(caller).ok_or_else(ApiError::unauthorized)?;
    let request = Request::caller(&actor, &admissions, correlation_id, client);
    let entry = admissions.entry(collection.name());
    engine
        .admit_update(tx, &request, collection, id, scope.conditions())
        .await
        .map_err(|e| ApiError::from(redacted(e, entry.as_deref())))
}

/// A read decision: the collection a list of it reads, and the records the caller may see.
#[derive(Clone, Debug)]
pub struct ReadDecision {
    /// The collection, resolved.
    pub collection: core_model::Collection,
    /// What the caller may read of it.
    pub scope: ReadScope,
}

/// The read decisions of one caller (see [`read_decisions`]).
#[derive(Debug)]
pub struct ReadDecisions {
    /// Whether the caller holds the permission asked about.
    pub holds: bool,
    /// One answer per collection asked, in order: the decision, or the list path's error
    /// (`404 NOT_FOUND`, `403 FORBIDDEN`, …).
    pub collections: Vec<Result<ReadDecision, ApiError>>,
}

/// **The list path's read decision** for each of `names`, the same steps a
/// `GET /{slug}/api/{name}` runs before its query (4: the caller; 5: the collection; 7: the
/// access stage), in one read snapshot, with the C21 retry of a changed definition in a second
/// one. The caller is read once: a missing or inactive user is the whole answer's `401`. The
/// realtime subscribe and its scope recompute run it for a socket's identity (spec p2/02 → The
/// subscribe decision): one function for both paths. `holds` answers whether the caller holds
/// `permission` (the socket's `API_ACCESS` re-check).
pub async fn read_decisions<G: Gate>(
    gate: &G,
    engine: &Engine,
    db: &Db,
    identity: &G::Identity,
    names: &[String],
    permission: &str,
) -> Result<ReadDecisions, ApiError> {
    let refreshed = gate.refresh_identity(identity).await?;
    let identity = refreshed.as_ref().unwrap_or(identity);
    let scope = gate.scope(identity);
    let mut answers: Vec<Option<Result<ReadDecision, ApiError>>> = names.iter().map(|_| None).collect();
    let mut holds = false;
    for fresh in [Fresh::Registry, Fresh::Database { lock: false }] {
        let mut tx = db
            .begin_tenant_read(&scope, gate.binding(identity))
            .await
            .map_err(db_error)?;
        let caller = gate.caller(identity, &mut tx).await?;
        holds = gate.permission_result(&caller, permission)?;
        for (name, answer) in names.iter().zip(answers.iter_mut()) {
            if answer.is_some() {
                continue;
            }
            let admitted = match admit_collection(
                gate,
                engine,
                &mut tx,
                &caller,
                name,
                fresh,
                Operation::Read,
                Borrow::None,
            )
            .await
            {
                Ok((resolved, scope)) => engine
                    .check_definition(&mut tx, &resolved)
                    .await
                    .map(|()| (resolved, scope))
                    .map_err(Failure::from),
                Err(failure) => Err(failure),
            };
            *answer = match admitted {
                Ok((resolved, scope)) => Some(Ok(ReadDecision {
                    collection: resolved.collection,
                    scope,
                })),
                Err(Failure::Api(error)) => Some(Err(error)),
                // C21: retried once from the database, in the next snapshot.
                Err(Failure::Stale) if fresh == Fresh::Registry => None,
                Err(Failure::Stale) => Some(Err(ApiError::busy(&format!("the definition of {name} changed twice")))),
            };
        }
        tx.commit().await.map_err(db_error)?;
        if answers.iter().all(Option::is_some) {
            break;
        }
    }
    Ok(ReadDecisions {
        holds,
        collections: answers
            .into_iter()
            .map(|a| a.unwrap_or_else(|| Err(ApiError::busy("the definition changed twice"))))
            .collect(),
    })
}

/// The list path's read decision for `name` (steps 5 and 7) for `caller`, in the caller's own
/// transaction `tx`, the definition read from the database: search's admission of each
/// collection (spec p2/32 §9.4 step 3), in the request's one snapshot.
pub async fn read_decision_in<G: Gate>(
    gate: &G,
    engine: &Engine,
    tx: &mut TenantTx<'_>,
    caller: &G::Caller,
    name: &str,
) -> Result<ReadDecision, ApiError> {
    match admit_collection(
        gate,
        engine,
        tx,
        caller,
        name,
        Fresh::Database { lock: false },
        Operation::Read,
        Borrow::None,
    )
    .await
    {
        Ok((resolved, scope)) => Ok(ReadDecision {
            collection: resolved.collection,
            scope,
        }),
        Err(Failure::Api(error)) => Err(error),
        Err(Failure::Stale) => Err(ApiError::busy(&format!("the definition of {name} changed"))),
    }
}

/// One attempt, steps 4 to 11: the request's own transaction (step 4), [`within`] it, then the
/// commit and the answer.
async fn attempt<G: Gate>(call: &Call<'_, G>, fresh: Fresh) -> Result<Response, Failure> {
    let Call {
        state,
        ctx,
        identity,
        op,
        ..
    } = *call;
    let scope = state.gate.scope(identity);
    let tenant = scope.id();
    let operation = op.operation();
    // Kn-dev spec p9/03 R36, p9/05 R13–R16, R25: off the root, a `root` collection, the forms
    // that do not read within a reach and a `root-write` collection's writes are refused before
    // any read.
    if let Some(refused) = refused_off_root(
        state.gate.at_root(identity),
        op,
        state
            .engine
            .pipeline()
            .registry()
            .get(call.name)
            // Kn-dev spec p9/07 R33: a node admin's literal operation on an org-tree collection
            // is not refused here (its scope is the node admin's). Any other request treats a
            // node admin's placed collection (`org-assignments`) as `root`; kn-dev spec p9/06's
            // placed system collections keep `node`.
            .filter(|_| !state.gate.node_admin(call.name))
            // Kn-dev spec p11/02 R10: the write judge decides the write of an owned row.
            .filter(|collection| !(collection.owned_below_root() && operation.is_write() && !op.history()))
            .map(|collection| core_model::tree::below_root_scope(call.name, collection.tree.scope)),
    ) {
        return Err(refused.into());
    }
    // 4.
    let resource = match op {
        Op::Update(id, _) | Op::Transition(id, _) | Op::Delete(id) | Op::Revert(id, _) => Some(id.as_str()),
        _ => None,
    };
    if operation.is_write() {
        // Kn-dev spec p4/11 → Before the transaction: the write's bindings are resolved from the
        // cached definition and their code is compiled and pinned before a connection is taken.
        let bindings = state
            .engine
            .bindings(scope.id(), call.name, matches!(op, Op::Delete(_)));
        if let (false, Some(runtime)) = (bindings.is_empty(), state.engine.pipeline().hooks().extensions()) {
            runtime.prepare(scope.id(), call.session, &bindings).await;
        }
    }
    let stored = resource
        .and_then(|id| state.engine.pipeline().stored_id(call.name, id))
        .map(|id| id.to_string());
    let (mut tx, prepared_evidence) = if operation.is_write() {
        state
            .gate
            .begin_write(
                &state.db,
                identity,
                scope,
                call.name,
                stored.as_deref().or(resource),
                operation,
            )
            .await?
    } else {
        (
            state
                .db
                .begin_tenant_read(&scope, state.gate.binding(identity))
                .await
                .map_err(db_error)?,
            None,
        )
    };
    let wrote = match within(call, &mut tx, prepared_evidence, fresh).await? {
        Entered::Read(mut answer) => {
            tx.commit().await.map_err(db_error)?;
            // Kn-dev spec p9/06 R57, R58: audited before the answer is sent, or not sent.
            if let Some(rows) = answer
                .rows
                .take()
                .filter(|rows| !rows.nodes.is_empty() || rows.touch.is_some())
            {
                state
                    .gate
                    .ancestor_read(identity, state.engine.pipeline(), (*rows).clone())
                    .await?;
                // Kn-dev spec p10/19 R12: the record-read touch, also before the answer is sent.
                if rows.touch.is_some() {
                    state.gate.record_read(identity, state.engine.pipeline(), *rows).await?;
                }
            }
            return Ok(answer.respond(ctx));
        }
        Entered::Write(wrote) => *wrote,
    };
    // 11.
    let Wrote {
        written,
        data,
        tag,
        input,
    } = wrote;
    // Kn-dev spec p10/02 R22: the registered group checks over this one write, before the commit.
    single_write_checks(state, &mut tx, op, call.name, &written).await?;
    state.commit(tx, written.pending).await?;
    let Some(mut data) = data else {
        return Ok(ctx.no_content());
    };
    // Kn-dev spec p8/25 Q9: said after the commit, to the writer who just assigned someone.
    if let (Some(access), Some(field), Some(pair)) = (
        &state.assignee_access,
        state.gate.assigned_field(call.name),
        state.gate.record_scope_of(call.name),
    ) && assigns(op, field)
    {
        let users = |id: &str| state.stored_id("users", id);
        crate::assigned::mark_unreadable(&**access, tenant, &pair, field, users, &mut data).await;
    }
    if let Op::Revert(id, bytes) = op {
        // Spec p2/40 A14: the request created a `metadata-reverts` resource; the reverted record
        // is included, its ETag in `meta.etag`. It has no read URL, so no `Location` (A23).
        let new_version = written.version.unwrap_or_default();
        let mut included = data;
        if let (Some(tag), Value::Object(map)) = (&tag, &mut included) {
            let meta = map.entry("meta").or_insert_with(|| json!({}));
            if let Value::Object(meta) = meta {
                meta.insert("etag".into(), json!(String::from_utf8_lossy(tag.as_bytes())));
            }
        }
        let revert = kn_jsonapi::Resource::new("metadata-reverts", format!("{id}:{new_version}"))
            .attribute("version", body::revert_version(bytes)?)
            .attribute("newVersion", new_version)
            .relationship(
                "record",
                kn_jsonapi::Relationship::to_one(Some(kn_jsonapi::Identifier::new(call.name, id.clone()))),
            )
            .self_link(ctx.links.path(&[call.name, id, "_revert"]))
            .build()
            .map_err(document_error)?;
        let document = Document::resource(revert).include([included]);
        return Ok(ctx.document(StatusCode::CREATED, &document.to_value()));
    }
    let created = matches!(op, Op::Create(_));
    let status = if created || matches!(op, Op::Transition(..)) {
        StatusCode::CREATED
    } else {
        StatusCode::OK
    };
    let location = data
        .pointer("/links/self")
        .and_then(Value::as_str)
        .and_then(|l| HeaderValue::from_str(l).ok());
    let mut document = json!({ "data": data });
    let mut meta = serde_json::Map::new();
    // Spec p2/26 C1: the true `WARNING` rules of a stored write.
    if !written.warnings.is_empty() {
        meta.insert("validationWarnings".into(), json!(written.warnings));
    }
    // Spec p3/05 C4: what the write's hooks report (`secretCleared`).
    let reported = input.as_ref().map(|i| i.reported()).unwrap_or_default();
    let secret_written = input.as_ref().is_some_and(|i| !i.is_empty()) || !reported.is_empty();
    meta.extend(reported);
    if !meta.is_empty() {
        document["meta"] = Value::Object(meta);
    }
    let mut response = ctx.document(status, &document);
    if secret_written {
        // Spec p3/05 C4: no cache holds an answer to a secret write.
        response
            .headers_mut()
            .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    }
    if let Some(tag) = tag {
        response.headers_mut().insert(header::ETAG, tag);
    }
    if created && let Some(location) = location {
        // Spec p2/40 A11: `Location` is the new resource's `links.self`.
        response.headers_mut().insert(header::LOCATION, location);
    }
    Ok(response)
}

/// Whether `op` is a create, or an update whose body names the relationship `field`.
fn assigns(op: &Op, field: &str) -> bool {
    match op {
        Op::Create(_) => true,
        Op::Update(_, body) => serde_json::from_slice::<Value>(body)
            .is_ok_and(|body| body.pointer(&format!("/data/relationships/{field}")).is_some()),
        _ => false,
    }
}

/// What steps 4 to 10 produced in a borrowed transaction, nothing committed (kn-dev spec p3/06 C3).
enum Entered {
    /// A read's answer.
    Read(Answer),
    /// A write and its answer, its events pending.
    Write(Box<Wrote>),
}

/// A write [`within`] a transaction, before the commit.
struct Wrote {
    /// The write, its events pending.
    written: core_metadata::Written,
    /// The resource the answer serves (projected by the caller's read scope, or a receipt);
    /// `None` after a delete.
    data: Option<Value>,
    /// The answer's `ETag` (R12).
    tag: Option<HeaderValue>,
    /// The write's input-only attributes (spec p3/05 C3).
    input: Option<Arc<core_metadata::InputOnly>>,
}

/// A read's answer before it is a response: its document and `ETag`, served with `200`.
struct Answer {
    document: Value,
    tag: Option<HeaderValue>,
    /// The rows' nodes, for the ancestor-read audit (kn-dev spec p9/06 R57).
    rows: Option<Box<NodeRows>>,
}

impl Answer {
    /// `document`, without an `ETag`.
    fn of(document: Value) -> Self {
        Self {
            document,
            tag: None,
            rows: None,
        }
    }

    /// With the rows' nodes the answer returned.
    fn at(mut self, rows: Option<NodeRows>) -> Self {
        self.rows = rows.map(Box::new);
        self
    }

    /// The `200` response.
    fn respond(self, ctx: &Context) -> Response {
        let mut response = ctx.document(StatusCode::OK, &self.document);
        if let Some(tag) = self.tag {
            response.headers_mut().insert(header::ETAG, tag);
        }
        response
    }
}

/// **The record entry in a borrowed transaction** (kn-dev spec p3/06 C3): steps 4 to 10 in `tx`,
/// which the caller opened (a request: its own, with `prepared_evidence` from
/// [`Gate::begin_write`]; a record tool: a savepoint of its step's transaction, with none). It
/// locks the caller's row, reads the caller, resolves the collection, checks read-only and a
/// tool's flow access, runs the access stage, the field admissions, the authorization fence, the
/// operation and the definition check, and returns the answer and its pending events. It commits
/// nothing and never waits.
async fn within<G: Gate>(
    call: &Call<'_, G>,
    tx: &mut TenantTx<'_>,
    prepared_evidence: Option<Arc<dyn core_metadata::UserAuthorization>>,
    fresh: Fresh,
) -> Result<Entered, Failure> {
    let Call {
        state,
        ctx,
        identity,
        op,
        ..
    } = *call;
    let operation = op.operation();
    if operation.is_write() {
        state.gate.lock_caller(identity, tx).await?;
    }
    let guest = state.gate.is_guest(identity);
    if guest {
        state.gate.guest_head(identity, tx).await?;
    }
    // Kn-dev spec p3/12 C6: a list or an aggregate of the record API may be record-scoped, by the
    // request's own parameters.
    let listed = matches!((op, call.origin), (Op::List | Op::Aggregate, Origin::Http));
    let request = if listed { query_params(call.head) } else { Vec::new() };
    let listing = listed.then_some(Listing {
        request: &request,
        list: matches!(op, Op::List),
    });
    let admitted = admit(
        &*state.gate,
        &state.engine,
        tx,
        identity,
        call.name,
        fresh,
        operation,
        call.origin,
        listing,
        match (op, call.origin) {
            (Op::Get(id), Origin::Http) => Some(id.as_str()),
            _ => None,
        },
    )
    .await;
    let Admitted {
        caller,
        resolved,
        scope,
        scoped,
    } = match admitted {
        // The bundle moved since the preflight: the same answer, never the collection's own.
        Err(Failure::Api(error)) if guest && error.status().is_client_error() => {
            return Err(ApiError::no_credential().into());
        }
        other => other?,
    };
    let collection = &resolved.collection;
    let actor = state.gate.actor(&caller);
    let admissions = if operation.is_write() {
        Some(state.gate.admissions(&caller, collection, operation)?)
    } else {
        None
    };
    // P6: a transaction that will bump the revision compares now, under its exclusive lock.
    let stamp = admissions.as_ref().and_then(Admissions::stamp);
    if tx.has_security_metadata_guard() || guest {
        state.gate.fence(tx, stamp).await?;
    }
    // Evidence lives only in this attempt's private engine/pipeline clone. Nested writes
    // inherit it; the global state and other concurrent callers never retain it.
    let source_evidence = prepared_evidence.clone();
    let mut request_state = state.clone();
    let evidence = prepared_evidence.or_else(|| state.gate.authorization(identity, &caller));
    if evidence.is_none() && state.gate.authorization_converging(&caller) {
        // The snapshot the collection was resolved against closed before the evidence could be
        // taken. The write has not run: the whole attempt runs again within the refresh wait.
        return Err(ApiError::busy("authorization snapshot unavailable").into());
    }
    request_state.engine = state.engine.with_user_authorization(evidence);
    // Spec p3/05 C3: the collection's input-only attributes leave the body here, before the
    // field gate, the body parser and the pipeline; only this write's hooks see them.
    let extension = state.extension(collection.name()).cloned();
    let mut input = None;
    let stripped;
    let op = match (op, &extension) {
        (Op::Create(bytes) | Op::Update(_, bytes), Some(extension)) => {
            let (bytes, taken) = record_extension::take(bytes, extension.input_only());
            // A route that handed this write its own input-only values (kn-dev spec p6/09 C5:
            // the bulk create's parsed file) keeps them when the body carried none.
            let routed = taken.is_empty() && request_state.engine.pipeline().input_only(collection.name()).is_some();
            if !routed {
                let only = Arc::new(core_metadata::InputOnly::new(collection.name(), taken));
                request_state.engine = request_state.engine.with_input_only(only.clone());
                input = Some(only);
            }
            stripped = match op {
                Op::Update(id, _) => Op::Update(id.clone(), bytes),
                _ => Op::Create(bytes),
            };
            &stripped
        }
        _ => op,
    };
    let request_call = Call {
        state: &request_state,
        ctx,
        head: call.head,
        identity,
        view: call.view,
        formula: call.formula,
        name: call.name,
        op,
        params: call.params,
        origin: call.origin,
        session: call.session,
    };
    // Kn-dev spec p4/11 C12: a stale pod never runs a removed binding. A bound collection's
    // definition version is read before the first call; if it moved, the attempt starts again
    // from the database before any guest runs.
    if operation.is_write() && !collection.extensions.is_empty() {
        state.engine.check_definition(tx, &resolved).await?;
    }
    // Kn-dev spec p11/02 R11: read before the write changes what is stored; a refusal waits for
    // the write's own rules, which say who may know.
    let saved = match &extension {
        Some(extension) => save_checked(&request_call, tx, collection, &caller, &**extension).await,
        None => Ok(serde_json::Map::new()),
    };
    // 8 to 10.
    let done = match performed(
        &request_call,
        tx,
        collection,
        &caller,
        actor.as_ref(),
        admissions.as_ref(),
        &scope,
        scoped.as_ref(),
    )
    .await
    {
        Ok(done) => done,
        // A nested write refused under a guest answers as the top-level one (spec p2/25).
        Err(Failure::Api(error)) if guest && error.is_denial() => return Err(ApiError::no_credential().into()),
        Err(failure) => return Err(explain(state, tx, &resolved, failure).await),
    };
    for (member, value) in saved? {
        if let Some(input) = &input {
            input.report(&member, value);
        }
    }
    state.engine.check_definition(tx, &resolved).await?;
    let (mut written, fired) = match done {
        Done::Read(answer) => return Ok(Entered::Read(answer)),
        Done::Write(written) => (written, None),
        Done::Transition(fired) => {
            let core_metadata::lifecycles::Fired { written, row } = *fired;
            (written, Some(row))
        }
    };
    // Spec p2/24 R11: a write response is projected like a read, by the caller's read scope, and
    // never echoes the stored row. Without READ on the written row it is a receipt.
    let mut sealed = Sealed::default();
    let read_scope = if matches!(op, Op::Delete(_)) {
        None
    } else {
        let access = match state.gate.access(&caller, tx, collection, Operation::Read).await {
            Ok(read_scope) => Ok(read_scope),
            // Kn-dev spec p8/19 R18: a create's answer may be of the caller's own row.
            Err(error) if error.is_denial() && matches!(op, Op::Create(_) | Op::Update(..)) => {
                match state.gate.written_scope(&caller, collection) {
                    Some(scope) => Ok(scope),
                    None if matches!(op, Op::Create(_)) => state.gate.own_scope(&caller, collection)?.ok_or(error),
                    None => Err(error),
                }
            }
            Err(error) => Err(error),
        };
        match access {
            Ok(read_scope) => {
                let id = written
                    .record
                    .get("id")
                    .and_then(serde_json::Value::as_str)
                    .ok_or_else(|| ApiError::internal(&"written record has no identity"))?;
                if read_scope.is_all() && !collection.has_protected() {
                    Some(read_scope)
                } else {
                    // Spec p2/21 R6: the same read gives the ciphertext the scope admits.
                    // The written record's own id is stored form; the engine takes the wire id.
                    let wire = collection.prefixes.wire(collection.name(), id);
                    match state.engine.get_sealed(tx, collection, &wire, &read_scope).await {
                        Ok((_, found)) => {
                            sealed = found;
                            Some(read_scope)
                        }
                        Err(EngineError::RecordNotFound { .. }) => None,
                        Err(error) => return Err(error.into()),
                    }
                }
            }
            Err(error) if error.is_denial() => None,
            Err(error) => return Err(error.into()),
        }
    };
    let mut data = if matches!(op, Op::Delete(_)) {
        None
    } else if let Some(read_scope) = &read_scope {
        let mut reads = crate::related::Reads::default();
        let mut resource = call
            .sealing(
                crate::formulas::Projection::new(collection, call.formula)?,
                state.engine.field_keys(),
                tx.tenant().as_uuid(),
            )
            .relate(
                tx,
                &state.engine,
                &mut related_scopes(state, &caller, read_scope),
                &mut reads,
                &[&written.record],
                None,
                read_scope,
            )
            .await?
            .warm(tx, std::iter::once(&written.record))
            .await
            .resource_sealed(&written.record, &sealed, None, read_scope, &ctx.links)?;
        if let Some(extension) = &extension {
            let ids = record_extension::ids([&resource]);
            let reader = CallerReader {
                gate: &*state.gate,
                engine: &state.engine,
                caller: &caller,
            };
            let computed = extension.computed_for(tx, &ids, &reader).await?;
            record_extension::decorate([&mut resource], &computed);
            detail_into(state, tx, &caller, &**extension, &mut resource).await?;
        }
        Some(resource)
    } else {
        Some(jsonapi::receipt(collection, &written.record, &ctx.links).map_err(document_error)?)
    };
    // Kn-dev spec p10/01 R14: a firing answers with the transition record, and the record's new
    // `ETag` in `meta.record`.
    if let Some(row) = &fired {
        let record_tag = read_scope
            .as_ref()
            .filter(|scope| scope.admits_field("updatedAt"))
            .and_then(|_| etag::header_of(&written.record));
        data = Some(transition_resource(row, &ctx.links, record_tag.as_ref()));
    }
    state.engine.check_definition(tx, &resolved).await?;
    // Kn-dev spec p5/02 C3, p5/06: the lockout guard, once, after a write of a collection that can
    // change whether a method is usable and before the commit.
    core_metadata::auth_methods::guard_in(tx, [collection.name()])
        .await
        .map_err(ApiError::from)?;
    request_state
        .engine
        .pipeline()
        .check_security_commit(tx)
        .await
        .map_err(ApiError::from)?;
    // P6: every other write holds the revision shared up to its commit.
    if !tx.has_security_metadata_guard() {
        state.gate.fence(tx, stamp).await?;
    }
    // Finalize the canonical source trigger only after all effects/definition checks. No
    // security mutation follows this point; source generation and 201 receipt are identical.
    if matches!(op, Op::Create(_)) && collection.name() == "users" {
        let initiator = state.gate.invitation_initiator(identity).ok_or_else(|| {
            ApiError::new(
                StatusCode::SERVICE_UNAVAILABLE,
                "SERVICE_UNAVAILABLE",
                "Verified creation provenance unavailable",
            )
        })?;
        let user = written
            .record
            .get("id")
            .and_then(Value::as_str)
            .and_then(|id| Uuid::parse_str(id).ok())
            .ok_or_else(|| ApiError::internal(&"created user has no identity"))?;
        let created = written
            .creation_identity()
            .ok_or_else(|| ApiError::busy("runtime creation identity unavailable"))?;
        if !state
            .gate
            .invitation_source_unprotected(tx, source_evidence.as_deref(), created, user)
        {
            return Err(ApiError::busy("runtime creation protection proof unavailable").into());
        }
        let target = core_identity_data::security::target(tx, user)
            .await
            .map_err(|e| ApiError::internal(&e))?
            .ok_or_else(|| ApiError::internal(&"created user generation unavailable"))?;
        let work = core_events::invitations::WorkReference {
            id: Uuid::now_v7(),
            subject_generation: target.subject_generation,
        };
        let context = kn_nats::EventContext {
            correlation_id: Some(ctx.request_id.as_str().to_owned()),
            user_id: actor.as_ref().and_then(|a| a.stamp(tx.tenant())),
            org_node: None,
        };
        written.pending.push(
            core_events::invitations::emit(
                state.engine.pipeline().emitter(),
                tx,
                &context,
                user,
                &work,
                core_events::invitations::Origin::RuntimeUser,
                &initiator,
            )
            .await
            .map_err(|e| ApiError::internal(&e))?,
        );
        if let Some(Value::Object(resource)) = &mut data {
            let meta = resource.entry("meta").or_insert_with(|| json!({}));
            meta.as_object_mut()
                .ok_or_else(|| ApiError::internal(&"resource meta is not an object"))?
                .insert("identityWork".into(), json!(work));
        }
    }
    // R12: an `ETag` is `updatedAt`, so it follows that field's visibility.
    let tag = read_scope
        .as_ref()
        .filter(|scope| scope.admits_field("updatedAt"))
        .filter(|_| fired.is_none())
        .and_then(|_| etag::header_of(&written.record));
    Ok(Entered::Write(Box::new(Wrote {
        written,
        data,
        tag,
        input,
    })))
}

/// Steps 8 to 10 in `tx`: the content type, the body or the query, and the operation.
/// The caller's redaction of a refused write, when the write has an admission entry.
fn redacted(error: EngineError, entry: Option<&core_metadata::WriteAdmission>) -> EngineError {
    match entry {
        Some(entry) => field_gate::redact(error, entry),
        None => error,
    }
}

/// Kn-dev spec p3/12 C1: each registered member of a single-record read's `meta`, for a signed-in
/// user only (never a guest or a platform caller).
async fn record_metas<G: Gate>(
    call: &Call<'_, G>,
    tx: &mut TenantTx<'_>,
    collection: &Collection,
    caller: &G::Caller,
    id: Uuid,
    data: &mut Value,
) -> Result<(), Failure> {
    let state = call.state;
    if state.metas.is_empty() || state.gate.is_guest(call.identity) {
        return Ok(());
    }
    let Some(Actor::User { user_id, .. }) = state.gate.actor(caller) else {
        return Ok(());
    };
    let mut prepared = Vec::new();
    for meta in state.metas.iter() {
        if let Some(value) = meta.prepare(tx, collection.name(), id).await? {
            prepared.push((meta, value));
        }
    }
    if prepared.is_empty() {
        return Ok(());
    }
    // The update gate as a write would run it: the collection's `edit` decision, then its row
    // scope over this record. A refusal is no error here: it is `may_update: false`.
    let may_update = match state.gate.access(caller, tx, collection, Operation::Update).await {
        Ok(scope) => state.engine.readable(tx, collection, &scope, id).await?,
        Err(_) => false,
    };
    let owner = state
        .gate
        .admissions(caller, collection, Operation::Update)
        .ok()
        .and_then(|admissions| admissions.entry(collection.name()).map(|entry| entry.owner()));
    let gate = state.gate.clone();
    let holds = move |permission: &str| gate.permission_result(caller, permission).unwrap_or(false);
    let facts = crate::record_meta::MetaCaller {
        user: user_id,
        prefixes: &collection.prefixes,
        holds: &holds,
        may_update,
        edit_exempt: owner.is_some_and(|owner| owner.edit_exempt),
        delete_exempt: owner.is_some_and(|owner| owner.delete_exempt),
    };
    let mut members = serde_json::Map::new();
    for (meta, value) in prepared {
        members.insert(meta.member().to_owned(), meta.finish(tx, value, &facts).await?);
    }
    if let Some(resource) = data.as_object_mut() {
        let slot = resource
            .entry("meta")
            .or_insert_with(|| Value::Object(serde_json::Map::new()));
        if let Some(meta) = slot.as_object_mut() {
            meta.extend(members);
        }
    }
    Ok(())
}

/// The audit log's collection (kn-dev spec p10/19 R20).
const AUDIT_EVENTS: &str = "audit-events";

/// What a request for a record's trail names (kn-dev spec p10/19 R20).
#[derive(Debug, PartialEq, Eq)]
enum Trail {
    /// `filter[targetType]=record` with the record's collection (`filter[targetName]`) and id.
    Record { collection: String, id: Uuid },
    /// A trail request whose target does not name one readable record.
    Unreadable,
}

/// The value of `filter[<name>]` or `filter[<name>][eq]`, last wins.
fn filter_value<'a>(params: &'a [(String, String)], name: &str) -> Option<&'a str> {
    let plain = format!("filter[{name}]");
    let eq = format!("filter[{name}][eq]");
    params
        .iter()
        .rev()
        .find(|(key, _)| *key == plain || *key == eq)
        .map(|(_, value)| value.as_str())
}

/// R20: a list of `audit-events` filtered to one record's trail (`targetType` `record` with a
/// `targetId`): the record's collection is `targetName`. `None` for any other list.
fn trail_target(params: &[(String, String)], prefixes: &core_model::Prefixes) -> Option<Trail> {
    if filter_value(params, "targetType") != Some("record") {
        return None;
    }
    let id = filter_value(params, "targetId")?;
    let Some(collection) = filter_value(params, "targetName") else {
        return Some(Trail::Unreadable);
    };
    let Some(id) = prefixes
        .stored(collection, id)
        .ok()
        .or_else(|| Uuid::try_parse(id).ok())
    else {
        return Some(Trail::Unreadable);
    };
    Some(Trail::Record {
        collection: collection.to_owned(),
        id,
    })
}

/// Audit targets can also be natural keys or opaque strings. Match a known wire ID as sent
/// and as the UUID held by historical audit rows. The record-trail check still admits the caller.
fn match_audit_target_ids(filters: &mut [grammar::Condition], prefixes: &core_model::Prefixes) {
    use grammar::{Condition, Typed};

    for condition in filters {
        if let Condition::Compare {
            field,
            op: core_query::Operator::Eq,
            value: Typed::Text(wire),
        } = condition
            && field.name == "targetId"
            && let Ok((prefix, id)) = kn_wire_id::decode(wire)
            && prefixes.collection_of(prefix).is_some()
        {
            *condition = Condition::In {
                field: field.clone(),
                values: vec![Typed::Text(wire.clone()), Typed::Text(id.to_string())],
            };
        }
    }
}

/// Kn-dev spec p10/01 R19: whether a list asks for `meta.transitions` (`withTransitions=true`).
fn wants_transitions(params: &[(String, String)]) -> bool {
    params
        .iter()
        .rev()
        .find(|(key, _)| key == "withTransitions")
        .is_some_and(|(_, value)| value == "true")
}

/// Kn-dev spec p10/04 R22: whether a list asks for `meta.runningBalance` (`runningBalance=true`).
fn wants_running(params: &[(String, String)]) -> bool {
    params
        .iter()
        .rev()
        .find(|(key, _)| key == running::PARAMETER)
        .is_some_and(|(_, value)| value == "true")
}

/// R19: `400 pageTooLarge` when a page that asks for transitions is past
/// `lifecycles.max-list-transitions` rows.
fn transitions_page(size: u64, cap: u64) -> Result<(), Failure> {
    if size > cap {
        return Err(ApiError::new(
            StatusCode::BAD_REQUEST,
            "pageTooLarge",
            format!("withTransitions=true serves at most {cap} rows per page"),
        )
        .with_source(kn_jsonapi::Source::Parameter("page[size]".to_owned()))
        .into());
    }
    Ok(())
}

/// Kn-dev spec p10/01 R19: `meta.transitions` on the resources of a read of a collection with an
/// active lifecycle: for each lifecycle, the state and the transitions the caller may fire now
/// (the record's `edit` gate, the permission held explicitly, the guard on the stored values).
/// `records` and `resources` are the same rows in the same order. Advisory: a firing re-checks.
async fn transition_metas<G: Gate>(
    call: &Call<'_, G>,
    tx: &mut TenantTx<'_>,
    collection: &Collection,
    caller: &G::Caller,
    records: &[core_metadata::store::Record],
    resources: &mut [Value],
) -> Result<(), Failure> {
    let state = call.state;
    if collection.lifecycles.is_empty() || collection.origin != core_model::Origin::User {
        return Ok(());
    }
    let update = state.gate.access(caller, tx, collection, Operation::Update).await.ok();
    let admissions = state.gate.admissions(caller, collection, Operation::Update).ok();
    let holds = |permission: &str| {
        admissions
            .as_ref()
            .and_then(|admissions| admissions.entry(collection.name()))
            .is_some_and(|entry| entry.holds(permission))
    };
    for (record, resource) in records.iter().zip(resources.iter_mut()) {
        let id = record
            .get("id")
            .and_then(Value::as_str)
            .and_then(|id| Uuid::parse_str(id).ok());
        let may_edit = match (&update, id) {
            (Some(scope), Some(id)) => state.engine.readable(tx, collection, scope, id).await?,
            _ => false,
        };
        let guards = if may_edit {
            state.engine.transition_guards(tx.tenant(), collection, record).await?
        } else {
            std::collections::BTreeMap::new()
        };
        let listed = core_metadata::lifecycles::listing(collection, record, may_edit, &holds, &guards);
        if let Some(object) = resource.as_object_mut() {
            let slot = object
                .entry("meta")
                .or_insert_with(|| Value::Object(serde_json::Map::new()));
            if let Some(meta) = slot.as_object_mut() {
                meta.insert("transitions".into(), Value::Array(listed));
            }
        }
    }
    Ok(())
}

/// The operation of `call`, boxed. A module's hook reads a record inside a write, so the record entry
/// is on the stack twice: a read of one record has a function of its own, and does not pay for
/// everything [`perform`] holds.
#[allow(clippy::too_many_arguments)]
fn performed<'a, G: Gate>(
    call: &'a Call<'_, G>,
    tx: &'a mut TenantTx<'_>,
    collection: &'a Collection,
    caller: &'a G::Caller,
    actor: Option<&'a Actor>,
    admissions: Option<&'a Admissions>,
    scope: &'a ReadScope,
    scoped: Option<&'a Scoped>,
) -> BoxFuture<'a, Result<Done, Failure>> {
    match call.op {
        Op::Get(id) => Box::pin(read_one(call, tx, collection, caller, actor, scope, scoped, id)),
        _ => Box::pin(perform(call, tx, collection, caller, actor, admissions, scope, scoped)),
    }
}

/// Who asked, for the audit: the client's address and its user agent, when either is known.
fn client_of<G: Gate>(call: &Call<'_, G>) -> Option<kn_audit::Client> {
    let agent = call
        .head
        .headers
        .get(axum::http::header::USER_AGENT)
        .and_then(|value| value.to_str().ok());
    let ip = call.state.gate.client_ip(call.identity);
    (ip.is_some() || agent.is_some()).then(|| kn_audit::Client::new(ip, agent))
}

/// Kn-dev spec p9/06 R57, R60: an HTTP read's rows, for the ancestor-read audit.
fn read_rows<G: Gate>(call: &Call<'_, G>, collection: &Collection, actor: Option<&Actor>) -> Option<NodeRows> {
    matches!(call.origin, Origin::Http).then(|| NodeRows {
        collection: collection.name().to_owned(),
        nodes: Vec::new(),
        actor: actor.cloned(),
        correlation: Some(call.ctx.request_id.as_str().to_owned()),
        client: client_of(call),
        touch: None,
    })
}

/// [`Op::Get`]: one record as the caller reads it.
#[allow(clippy::too_many_arguments)]
async fn read_one<G: Gate>(
    call: &Call<'_, G>,
    tx: &mut TenantTx<'_>,
    collection: &Collection,
    caller: &G::Caller,
    actor: Option<&Actor>,
    scope: &ReadScope,
    scoped: Option<&Scoped>,
    id: &str,
) -> Result<Done, Failure> {
    let Call { state, ctx, params, .. } = *call;
    let params = scoped.map_or(params, |scoped| scoped.rest.as_slice());
    let mut rows = read_rows(call, collection, actor);
    // The set's items have per-key visibility (kn-dev spec p10/11 R28, R35).
    let include_items = collection.name() == core_metadata::defined_sets::SETS
        && params
            .iter()
            .filter(|(name, _)| name == "include")
            .map(|(_, value)| value.as_str())
            .eq(["items"]);
    let ordinary_params;
    let scan_params = if include_items {
        ordinary_params = params
            .iter()
            .filter(|(name, _)| name != "include")
            .cloned()
            .collect::<Vec<_>>();
        ordinary_params.as_slice()
    } else {
        params
    };
    let included = scanned(call, tx, collection, caller, scope, scan_params, &[]).await?;
    let fields = grammar::get_params(params, collection).map_err(ApiError::from)?;
    let (record, sealed) = state.engine.get_sealed(tx, collection, id, scope).await?;
    let mut reads = crate::related::Reads::default();
    let fetched = match &included {
        Some(included) => Some(
            included
                .fetch(call, tx, collection, std::slice::from_ref(&record), &mut reads)
                .await?,
        ),
        None => None,
    };
    let data = call
        .sealing(
            crate::formulas::Projection::new(collection, call.formula)?,
            state.engine.field_keys(),
            tx.tenant().as_uuid(),
        )
        .relate(
            tx,
            &state.engine,
            &mut related_scopes(state, caller, scope),
            &mut reads,
            &[&record],
            fields.as_ref(),
            scope,
        )
        .await?
        .warm(tx, std::iter::once(&record))
        .await
        .unseal(std::iter::once(&sealed))
        .await
        .resource_sealed(&record, &sealed, fields.as_ref(), scope, &ctx.links)?;
    let mut data = data;
    if fields.is_none() {
        computed_into(state, tx, collection, caller, std::slice::from_mut(&mut data)).await?;
        if let Some(extension) = state.extension(collection.name()) {
            detail_into(state, tx, caller, &**extension, &mut data).await?;
        }
    }
    if matches!(call.origin, Origin::Http)
        && collection.origin == core_model::Origin::User
        && let Ok(id) = collection.prefixes.stored_or_bare(collection.name(), id)
    {
        record_metas(call, tx, collection, caller, id, &mut data).await?;
    }
    if matches!(call.origin, Origin::Http) {
        transition_metas(
            call,
            tx,
            collection,
            caller,
            std::slice::from_ref(&record),
            std::slice::from_mut(&mut data),
        )
        .await?;
    }
    if matches!(call.origin, Origin::Http | Origin::Documents | Origin::Forms) {
        state
            .gate
            .label_relationships(tx, collection, std::slice::from_mut(&mut data))
            .await?;
    }
    let mut document = json!({ "data": data });
    if let Some(rows) = rows.as_mut() {
        rows.add(collection, std::slice::from_ref(&record));
        // Kn-dev spec p10/19 R12: a get by a profile marked `reads-and-writes`.
        if collection.origin == core_model::Origin::User
            && let Some(Actor::User { user_id, .. }) = actor
            && let Ok(record_id) = collection.prefixes.stored_or_bare(collection.name(), id)
            && core_metadata::touch::tenant_mode_of(tx, *user_id)
                .await
                .map_err(|e| ApiError::busy(&e.to_string()))?
                >= core_metadata::touch::READS_AND_WRITES
        {
            rows.touch = Some(core_metadata::touch::ReadTouch {
                user: *user_id,
                record: record_id,
                node: record
                    .get(core_model::tree::ORG_NODE_FIELD)
                    .and_then(Value::as_str)
                    .and_then(|node| Uuid::parse_str(node).ok())
                    .unwrap_or_else(|| tx.node()),
            });
        }
    }
    if let (Some(included), Some(fetched)) = (included, fetched) {
        included
            .compound(
                call,
                tx,
                collection,
                caller,
                fetched,
                &mut reads,
                &mut document,
                &mut rows,
            )
            .await?;
    }
    if include_items {
        let set = document
            .pointer("/data/id")
            .and_then(Value::as_str)
            .and_then(|id| collection.prefixes.stored_or_bare(collection.name(), id).ok())
            .ok_or_else(|| ApiError::internal(&"a definition set has no valid id"))?;
        let holds = |permission: &str| state.gate.holds(caller, permission);
        let set_document = core_metadata::defined_serve::serve_set(
            &mut core_metadata::store::Tx::Tenant(tx),
            slug_of(call.head.uri.path()),
            &collection.prefixes,
            set,
            &holds,
            holds("CUSTOMIZE_APPLICATION"),
        )
        .await
        .map_err(ApiError::from)?
        .ok_or_else(|| ApiError::new(StatusCode::NOT_FOUND, "NOT_FOUND", "no such definition set"))?;
        let items = set_document["included"]
            .as_array()
            .ok_or_else(|| ApiError::internal(&"definition set items are missing"))?;
        if fields.is_none() {
            document["data"]["relationships"]["items"] = json!({"data": items.iter().map(|item| {
                json!({"type": item["type"], "id": item["id"]})
            }).collect::<Vec<_>>()});
        }
        document["included"] = set_document["included"].clone();
    }
    // A record read without `updatedAt` has no tag (R12): its column was not selected.
    Ok(Done::Read(Answer {
        document,
        tag: etag::header_of(&record),
        rows: rows.map(Box::new),
    }))
}

#[allow(clippy::too_many_arguments)]
async fn perform<G: Gate>(
    call: &Call<'_, G>,
    tx: &mut TenantTx<'_>,
    collection: &Collection,
    caller: &G::Caller,
    actor: Option<&Actor>,
    admissions: Option<&Admissions>,
    scope: &ReadScope,
    scoped: Option<&Scoped>,
) -> Result<Done, Failure> {
    let Call {
        state,
        ctx,
        head,
        identity,
        view,
        op,
        params,
        ..
    } = *call;
    // Kn-dev spec p3/12 C6: a record-scoped read parses the request's own parameters without the
    // two filters its scope already holds; its links keep them.
    let (params, link_params) = match scoped {
        Some(scoped) => (scoped.rest.as_slice(), scoped.request.as_slice()),
        None => (params, params),
    };
    let client = client_of(call);
    // Kn-dev spec p8/16 R12: a derivation's lookups read as the caller (a flow's run identity).
    let lookups = CallerReader {
        gate: &*state.gate,
        engine: &state.engine,
        caller,
    };
    // A write needs an actor; a read does not. A record tool's is the run's (kn-dev spec p3/06 C5).
    let request =
        || match (actor, admissions, call.origin) {
            (Some(actor), Some(admissions), Origin::Http | Origin::Composed(_) | Origin::Atomic) => Ok(
                Request::caller(actor, admissions, Some(ctx.request_id.as_str()), client.as_ref())
                    .within(call.session)
                    .with_lookups(&lookups)
                    .with_cascade_max(view.u64_or(CASCADE_MAX_RECORDS, 10_000)),
            ),
            (Some(actor), Some(admissions), Origin::Bulk(bulk)) => {
                Ok(
                    Request::bulk(actor, admissions, Some(ctx.request_id.as_str()), bulk.job)
                        .within(call.session)
                        .with_lookups(&lookups)
                        .with_cascade_max(view.u64_or(CASCADE_MAX_RECORDS, 10_000)),
                )
            }
            (Some(actor), Some(admissions), Origin::Calculation(calc)) => {
                Ok(
                    Request::calculation(actor, admissions, Some(ctx.request_id.as_str()), calc.run, calc.events)
                        .within(call.session)
                        .with_lookups(&lookups)
                        .with_cascade_max(view.u64_or(CASCADE_MAX_RECORDS, 10_000)),
                )
            }
            (Some(actor), Some(admissions), Origin::Tool(tool)) => Ok(Request::workflow(
                actor,
                admissions,
                Some(ctx.request_id.as_str()),
                tool.run,
                collection.name(),
                tool.literal,
            )
            .within(call.session)
            .with_lookups(&lookups)
            .with_cascade_max(view.u64_or(CASCADE_MAX_RECORDS, 10_000))),
            _ => Err(ApiError::unauthorized()),
        };
    // The caller's entry for this collection: a write has one, or fails closed.
    let entry = || {
        admissions
            .and_then(|admissions| admissions.entry(collection.name()))
            .ok_or_else(|| ApiError::forbidden(op.operation().action(), collection.name()))
    };
    // Option A (spec p2/19 annex §5): a config type's history is setup history, read only by a
    // caller who may read the setup now, besides the collection's read the access stage checked.
    if op.is_history() && core_metadata::schema::is_config_type(collection) && !state.gate.setup_history(caller)? {
        return Err(ApiError::new(StatusCode::FORBIDDEN, "FORBIDDEN", SETUP_HISTORY_REQUIRED).into());
    }
    // A definition row outside the caller's view is not writable either (spec p2/24 §6).
    let definition = |id: Option<&str>, sent: Option<&core_metadata::store::Record>| {
        // Decode with the engine's resolved collection prefix before checking the scope and
        // authorization bundle, which hold stored row UUIDs. A malformed URL remains the
        // engine's ordinary RecordIdInvalid answer; the original id stays on the write path.
        let id = id
            .map(|raw| core_query::engine::record_id(collection, raw))
            .transpose()?;
        let refused = id.is_some_and(|id| scope.excludes(id))
            || state.gate.definition_refused(
                caller,
                &field_gate::DefinitionChange {
                    collection: collection.name(),
                    id,
                    sent,
                },
            )?;
        if refused {
            Err(ApiError::forbidden(op.operation().action(), collection.name()))
        } else {
            Ok(())
        }
    };
    // Kn-dev spec p9/06 R57, R60: an HTTP read's rows, for the ancestor-read audit.
    let mut rows = read_rows(call, collection, actor);
    let written = match op {
        Op::List => {
            // Kn-dev spec p10/19 R20: a record's trail needs read access to that record, else `404`.
            if collection.name() == AUDIT_EVENTS
                && let Some(trail) = trail_target(params, &collection.prefixes)
            {
                let readable = match &trail {
                    Trail::Record { collection: target, id } => {
                        record_extension::Reader::readable(&lookups, tx, target, &[*id])
                            .await?
                            .contains(id)
                    }
                    Trail::Unreadable => false,
                };
                if !readable {
                    return Err(EngineError::RecordNotFound {
                        collection: "audit-events".to_owned(),
                        id: filter_value(params, "targetId").unwrap_or_default().to_owned(),
                    }
                    .into());
                }
            }
            // Kn-dev spec p11/07 R7, R22: the filters the collection's extension answers.
            let extension = state.extension(collection.name());
            let (rest, given) =
                record_extension::split(params, extension.map_or(&[], |extension| extension.list_filters()));
            let params = rest.as_slice();
            let kept = match extension.filter(|_| !given.is_empty()) {
                Some(extension) => extension.listed(tx, &given, &lookups).await?,
                None => record_extension::Kept::default(),
            };
            // 9.
            let in_max = usize::try_from(view.u64_or(IN_MAX_VALUES, 200)).unwrap_or(usize::MAX);
            // Spec p2/03: the include paths, resolved before any query runs.
            state.gate.query_refused(collection.name(), params)?;
            let included = scanned(call, tx, collection, caller, scope, params, &["sort"]).await?;
            let related = match call.origin {
                Origin::Http => related_sorts(call, tx, collection, caller, scope, params).await?,
                Origin::Tool(_)
                | Origin::Bulk(_)
                | Origin::Calculation(_)
                | Origin::Documents
                | Origin::Forms
                | Origin::Composed(_)
                | Origin::Export
                | Origin::Atomic => std::collections::BTreeMap::new(),
            };
            let mut query =
                grammar::parse_with_related_sorts(params, collection, in_max, &related).map_err(ApiError::from)?;
            if collection.name() == AUDIT_EVENTS {
                match_audit_target_ids(&mut query.filters, &collection.prefixes);
            }
            // Kn-dev spec p10/04 R22: a running balance reads the ledger's fixed order.
            let running = match (&collection.ledger, wants_running(params)) {
                (Some(spec), true) => {
                    let code = running::check(collection, spec, params, &query).map_err(ApiError::from)?;
                    query.sort = running::order(collection, spec).map_err(ApiError::from)?;
                    Some((spec, code))
                }
                _ => None,
            };
            // Kn-dev spec p2/42 R11, R14: every step of a walk meets the read scope.
            let depth = view.u64_or(HIERARCHY_MAX_DEPTH, core_query::hierarchy::DEFAULT_MAX_DEPTH);
            core_query::hierarchy::bind(&mut query.filters, scope.conditions(), depth);
            // The read decision's scope narrows the list (spec p2/02).
            query.filters.extend(scope.conditions().iter().cloned());
            query.filters.extend(kept.conditions);
            let limits = match call.origin {
                Origin::Http => PageLimits {
                    default_size: view.u64_or(PAGE_SIZE_DEFAULT, 20),
                    max_size: view.u64_or(PAGE_SIZE_MAX_HTTP, 200),
                },
                Origin::Tool(_)
                | Origin::Bulk(_)
                | Origin::Calculation(_)
                | Origin::Documents
                | Origin::Forms
                | Origin::Composed(_)
                | Origin::Export
                | Origin::Atomic => PageLimits {
                    default_size: view.u64_or(FLOWS_PAGE_SIZE, 200),
                    max_size: view.u64_or(PAGE_SIZE_MAX_INTERNAL, 1000),
                },
            };
            let with_transitions =
                matches!(call.origin, Origin::Http) && wants_transitions(params) && !collection.lifecycles.is_empty();
            let transition_cap = view.u64_or(core_metadata::lifecycles::MAX_LIST_TRANSITIONS, 100);
            if let Some(after) = query.page_after.as_deref() {
                // Kn-dev spec ops/db-query-load C1–C4: a cursor page, HTTP only.
                if !matches!(call.origin, Origin::Http) {
                    return Err(ApiError::from(core_query::QueryError::new(
                        core_query::cursor::AFTER,
                        "page[after] is for HTTP lists",
                    ))
                    .into());
                }
                let target = scope.view(collection);
                let order = core_query::cursor::order(&target, &query).map_err(ApiError::from)?;
                let position = core_query::cursor::decode(&target, &order, after).map_err(ApiError::from)?;
                let sized = Page::parse(None, query.page_size.as_deref(), &limits);
                let size = sized.size;
                if with_transitions {
                    transitions_page(size, transition_cap)?;
                }
                let found = state
                    .engine
                    .list_after(tx, &target, &query, &order, position.as_ref(), size)
                    .await?;
                let mut reads = crate::related::Reads::default();
                let fetched = match &included {
                    Some(included) => Some(included.fetch(call, tx, collection, &found.records, &mut reads).await?),
                    None => None,
                };
                let projection = call
                    .sealing(
                        crate::formulas::Projection::new(collection, call.formula)?,
                        state.engine.field_keys(),
                        tx.tenant().as_uuid(),
                    )
                    .relate(
                        tx,
                        &state.engine,
                        &mut related_scopes(state, caller, scope),
                        &mut reads,
                        &found.records.iter().collect::<Vec<_>>(),
                        query.fields.as_ref(),
                        scope,
                    )
                    .await?
                    .warm(tx, found.records.iter())
                    .await
                    .unseal(&found.sealed)
                    .await;
                let mut resources = found
                    .records
                    .iter()
                    .zip(&found.sealed)
                    .map(|(record, sealed)| {
                        projection.resource_sealed(record, sealed, query.fields.as_ref(), scope, &ctx.links)
                    })
                    .collect::<Result<Vec<_>, _>>()?;
                if query.fields.is_none() {
                    computed_into(state, tx, collection, caller, &mut resources).await?;
                    record_extension::decorate(resources.iter_mut(), &kept.attributes);
                }
                if with_transitions {
                    transition_metas(call, tx, collection, caller, &found.records, &mut resources).await?;
                }
                state.gate.label_relationships(tx, collection, &mut resources).await?;
                omit_listed(collection, &mut resources);
                let next = found
                    .next
                    .as_ref()
                    .map(|n| core_query::cursor::encode(&target, &order, n));
                let path = ctx.links.path(&[collection.name()]);
                let mut document = json!({
                    "data": resources,
                    "meta": {"page": match sized.requested {
                        Some(requested) => json!({"size": size, "requestedSize": requested, "clamped": true}),
                        None => json!({"size": size}),
                    }},
                    "links": kn_jsonapi::LinkBuilder::cursor_links(&path, link_params, size, next.as_deref()),
                });
                if state.engine.truncated(tx, collection, &query).await? {
                    document["meta"]["truncated"] = json!(true);
                }
                if let Some(rows) = rows.as_mut() {
                    rows.add(collection, &found.records);
                }
                if let (Some(included), Some(fetched)) = (included, fetched) {
                    included
                        .compound(
                            call,
                            tx,
                            collection,
                            caller,
                            fetched,
                            &mut reads,
                            &mut document,
                            &mut rows,
                        )
                        .await?;
                }
                return Ok(Done::Read(Answer::of(document).at(rows)));
            }
            let page = Page::parse(query.page_number.as_deref(), query.page_size.as_deref(), &limits);
            if with_transitions {
                transitions_page(page.size, transition_cap)?;
            }
            if let Origin::Tool(_)
            | Origin::Bulk(_)
            | Origin::Calculation(_)
            | Origin::Documents
            | Origin::Forms
            | Origin::Composed(_)
            | Origin::Export = call.origin
            {
                // Kn-dev spec p3/06 C9: one row ahead instead of a count; no include.
                let ahead = state
                    .engine
                    .list_ahead(tx, &scope.view(collection), &query, &page)
                    .await?;
                let mut reads = crate::related::Reads::default();
                let projection = call
                    .sealing(
                        crate::formulas::Projection::new(collection, call.formula)?,
                        state.engine.field_keys(),
                        tx.tenant().as_uuid(),
                    )
                    .relate(
                        tx,
                        &state.engine,
                        &mut related_scopes(state, caller, scope),
                        &mut reads,
                        &ahead.records.iter().collect::<Vec<_>>(),
                        query.fields.as_ref(),
                        scope,
                    )
                    .await?
                    .warm(tx, ahead.records.iter())
                    .await
                    .unseal(&ahead.sealed)
                    .await;
                let mut resources = ahead
                    .records
                    .iter()
                    .zip(&ahead.sealed)
                    .map(|(record, sealed)| {
                        projection.resource_sealed(record, sealed, query.fields.as_ref(), scope, &ctx.links)
                    })
                    .collect::<Result<Vec<_>, _>>()?;
                if query.fields.is_none() {
                    computed_into(state, tx, collection, caller, &mut resources).await?;
                    record_extension::decorate(resources.iter_mut(), &kept.attributes);
                }
                omit_listed(collection, &mut resources);
                let mut document = json!({
                    "data": resources,
                    "meta": {"page": {"number": page.number, "size": page.size}, "hasMore": ahead.more},
                });
                if state.engine.truncated(tx, collection, &query).await? {
                    document["meta"]["truncated"] = json!(true);
                }
                return Ok(Done::Read(Answer::of(document)));
            }
            // 10.
            let listed = state.engine.list(tx, &scope.view(collection), &query, &page).await?;
            let mut reads = crate::related::Reads::default();
            let fetched = match &included {
                Some(included) => Some(
                    included
                        .fetch(call, tx, collection, &listed.records, &mut reads)
                        .await?,
                ),
                None => None,
            };
            let projection = call
                .sealing(
                    crate::formulas::Projection::new(collection, call.formula)?,
                    state.engine.field_keys(),
                    tx.tenant().as_uuid(),
                )
                .relate(
                    tx,
                    &state.engine,
                    &mut related_scopes(state, caller, scope),
                    &mut reads,
                    &listed.records.iter().collect::<Vec<_>>(),
                    query.fields.as_ref(),
                    scope,
                )
                .await?
                .warm(tx, listed.records.iter())
                .await
                .unseal(&listed.sealed)
                .await;
            let mut resources = listed
                .records
                .iter()
                .zip(&listed.sealed)
                .map(|(record, sealed)| {
                    projection.resource_sealed(record, sealed, query.fields.as_ref(), scope, &ctx.links)
                })
                .collect::<Result<Vec<_>, _>>()?;
            if query.fields.is_none() {
                computed_into(state, tx, collection, caller, &mut resources).await?;
                record_extension::decorate(resources.iter_mut(), &kept.attributes);
            }
            if with_transitions {
                transition_metas(call, tx, collection, caller, &listed.records, &mut resources).await?;
            }
            if let Some((spec, code)) = &running {
                let ids: Vec<String> = listed
                    .records
                    .iter()
                    .filter_map(|r| r.get("id").and_then(Value::as_str).map(str::to_owned))
                    .collect();
                let max = view.u64_or(running::MAX_ROWS, running::DEFAULT_MAX_ROWS);
                let sums = running::balances(tx, collection, spec, &query.filters, scope, &ids, max).await?;
                let exponent = collection
                    .field(&spec.amount)
                    .and_then(|f| f.currency_table().exponent(code))
                    .unwrap_or(2);
                for (record, resource) in listed.records.iter().zip(resources.iter_mut()) {
                    let sum = record
                        .get("id")
                        .and_then(Value::as_str)
                        .and_then(|id| sums.get(id))
                        .and_then(|sum| sum.parse::<i128>().ok());
                    if let (Some(sum), Some(object)) = (sum, resource.as_object_mut()) {
                        let slot = object
                            .entry("meta")
                            .or_insert_with(|| Value::Object(serde_json::Map::new()));
                        if let Some(meta) = slot.as_object_mut() {
                            meta.insert("runningBalance".into(), running::money_object(sum, exponent, code));
                        }
                    }
                }
            }
            state.gate.label_relationships(tx, collection, &mut resources).await?;
            omit_listed(collection, &mut resources);
            let mut document =
                jsonapi::list_resources(collection, resources, listed.total, &page, &ctx.links, link_params);
            // Kn-dev spec p2/42 R14.
            if state.engine.truncated(tx, collection, &query).await? {
                if let Some(meta) = document.get_mut("meta").and_then(Value::as_object_mut) {
                    meta.insert("truncated".into(), json!(true));
                } else {
                    document["meta"] = json!({"truncated": true});
                }
            }
            if let Some(rows) = rows.as_mut() {
                rows.add(collection, &listed.records);
            }
            if let (Some(included), Some(fetched)) = (included, fetched) {
                included
                    .compound(
                        call,
                        tx,
                        collection,
                        caller,
                        fetched,
                        &mut reads,
                        &mut document,
                        &mut rows,
                    )
                    .await?;
            }
            return Ok(Done::Read(Answer::of(document).at(rows)));
        }
        Op::Get(id) => {
            return Box::pin(read_one(call, tx, collection, caller, actor, scope, scoped, id)).await;
        }
        Op::Aggregate => {
            let AggregateRead {
                mut query,
                max_groups,
                avg_scale,
            } = aggregate_read(&*state.gate, identity, view, collection, scope, params, &[])?;
            if let Some(scoped) = scoped {
                query.canonical.extend(scoped.consumed.iter().cloned());
                query.canonical.sort_by(|a, b| a.0.cmp(&b.0));
            }
            let groups = state
                .engine
                .aggregate(tx, collection, &query, scope, max_groups, avg_scale)
                .await?;
            let collection_id = state.engine.collection_id(tx, collection).await?;
            let document =
                jsonapi::aggregate(collection, collection_id, &query, &groups, &ctx.links).map_err(document_error)?;
            return Ok(Done::Read(Answer::of(document)));
        }
        Op::History(id) => {
            let page = history_page(params, view);
            let found = state.engine.history(tx, collection, id, &page, scope).await?;
            let data = found
                .versions
                .iter()
                .map(|v| jsonapi::version(collection, id, v, &ctx.links))
                .collect::<Result<Vec<_>, _>>()
                .map_err(document_error)?;
            let data = omit_versions(collection, data);
            let path = ctx.links.path(&[collection.name(), id, "_history"]);
            let document = jsonapi::paged(&path, data, found.total, &page, params);
            return Ok(Done::Read(Answer::of(document)));
        }
        Op::CollectionHistory => {
            // A deleted record has no live row to test a predicate on, so this read is all-row only.
            if !scope.is_all() {
                return Err(ApiError::forbidden(op.operation().action(), collection.name()).into());
            }
            let filter = history_filter(params, collection)?;
            let page = history_page(params, view);
            let found = state
                .engine
                .collection_history(tx, collection, &filter, &page, scope)
                .await?;
            let data = found
                .versions
                .iter()
                .map(|v| {
                    jsonapi::version(
                        collection,
                        &collection.prefixes.wire(collection.name(), &v.record_id.to_string()),
                        v,
                        &ctx.links,
                    )
                })
                .collect::<Result<Vec<_>, _>>()
                .map_err(document_error)?;
            let data = omit_versions(collection, data);
            let path = ctx.links.path(&[collection.name(), "_history"]);
            let document = jsonapi::paged(&path, data, found.total, &page, params);
            return Ok(Done::Read(Answer::of(document)));
        }
        Op::Version(id, raw) => {
            let version = match raw.parse::<i64>() {
                Ok(n) if n >= 1 => state.engine.version(tx, collection, id, n, scope).await?,
                _ => {
                    // A version names itself only on a record the caller may read (spec p2/30).
                    if let Some(identity) = &collection.identity {
                        state
                            .engine
                            .history_record(tx, collection, identity.id, id, scope)
                            .await?;
                    }
                    return Err(EngineError::VersionNotFound {
                        collection: collection.name().to_owned(),
                        id: id.clone(),
                        version: raw.clone(),
                    }
                    .into());
                }
            };
            let data = jsonapi::version(collection, id, &version, &ctx.links).map_err(document_error)?;
            return Ok(Done::Read(Answer::of(json!({ "data": data }))));
        }
        Op::Diff(id) => {
            let from = match diff_version(params, "fromVersion", false)? {
                DiffTarget::Version(n) => n,
                DiffTarget::Current => unreachable!("fromVersion never takes current"),
            };
            let to = diff_version(params, "toVersion", true)?;
            let changes = state.engine.diff(tx, collection, id, from, to, scope).await?;
            let data = jsonapi::diff(collection, id, from, to, &changes, &ctx.links).map_err(document_error)?;
            return Ok(Done::Read(Answer::of(json!({ "data": data }))));
        }
        Op::Create(bytes) => {
            // 8.
            let target = Target::Create(collection.name());
            if state.gate.is_guest(identity) {
                field_gate::guest_names(bytes, target, collection, &*entry()?)?;
            } else {
                field_gate::names(bytes, target, collection, &*entry()?, Write::Create, &head.headers)?;
            }
            let sent = body::sent(bytes, target, collection)?;
            definition(None, Some(&sent.attributes))?;
            let relationships = body::reference_fields(collection);
            let guest = state.gate.is_guest(identity);
            let created = match call.origin {
                // Kn-dev spec p9/12 R11: a seed takes the id its command derived.
                Origin::Composed(Some(id)) => {
                    state
                        .engine
                        .create_identified(tx, &request()?, collection, sent.attributes, id)
                        .await
                }
                _ => state.engine.create(tx, &request()?, collection, sent.attributes).await,
            };
            created.map_err(|e| redacted(e, entry().ok().as_deref())).map_err(|e| {
                if guest && field_gate::refuses_reference(&e) {
                    ApiError::guest_refused().into()
                } else {
                    Failure::from(e).at_relationships(&relationships)
                }
            })?
        }
        Op::Update(id, bytes) => {
            let target = Target::Update(collection.name(), id);
            field_gate::names(bytes, target, collection, &*entry()?, Write::Update, &head.headers)?;
            let sent = body::sent(bytes, target, collection)?;
            definition(Some(id), Some(&sent.attributes))?;
            let relationships = body::reference_fields(collection);
            let if_match = etag::if_match(&head.headers);
            state
                .engine
                .update(
                    tx,
                    &request()?,
                    collection,
                    id,
                    sent.attributes,
                    if_match.as_deref(),
                    scope.conditions(),
                )
                .await
                .map_err(|e| redacted(e, entry().ok().as_deref()))
                .map_err(|e| Failure::from(e).at_relationships(&relationships))?
        }
        Op::Transition(id, bytes) => {
            let (_, _, firing) = body::transition(bytes)?;
            definition(Some(id), None)?;
            let if_match = etag::if_match(&head.headers);
            let fired = state
                .engine
                .transition(
                    tx,
                    &request()?,
                    collection,
                    id,
                    &firing,
                    if_match.as_deref(),
                    scope.conditions(),
                )
                .await
                .map_err(|e| redacted(e, entry().ok().as_deref()))?;
            return Ok(Done::Transition(Box::new(fired)));
        }
        Op::Revert(id, bytes) => {
            // p10/11 R32 opens data reverts on collections that store defined values. Other
            // data collections retain p2/30's refusal before any version is read.
            if collection.identity.is_some() && core_metadata::defined_write::fields(collection).next().is_none() {
                return Err(EngineError::RecordNotFound {
                    collection: collection.name().to_owned(),
                    id: id.clone(),
                }
                .into());
            }
            let version = body::revert_version(bytes)?;
            // §5.4: `newVersion` would show whether a snapshot equals the current row, and the
            // check uses the definition and the grants, never the stored values.
            let admission = entry()?;
            let restricted = core_metadata::history::revert_fields(collection).any(|f| {
                admission.restricts(f.name()) || scope.denied_keys(f.name()).is_some_and(|keys| !keys.is_empty())
            });
            if !admission.can_read() || restricted {
                return Err(ApiError::forbidden(op.operation().action(), collection.name()).into());
            }
            field_gate::preconditions(&admission, &head.headers, "edit", collection)?;
            definition(Some(id), None)?;
            state
                .engine
                .revert(tx, &request()?, collection, id, version, scope)
                .await?
        }
        Op::Delete(id) => {
            field_gate::preconditions(&*entry()?, &head.headers, "delete", collection)?;
            definition(Some(id), None)?;
            let if_match = etag::if_match(&head.headers);
            let options = DeleteOptions {
                if_match: if_match.as_deref(),
                confirmed: params.iter().any(|(k, v)| k == "confirmDestructive" && v == "true"),
                cascade_max: view.u64_or(CASCADE_MAX_RECORDS, 10_000),
                conditions: scope.conditions(),
            };
            state.engine.delete(tx, &request()?, collection, id, options).await?
        }
    };
    Ok(Done::Write(written))
}

/// Step 3 of a read (spec p2/24 §7): every sent parameter that names a hidden field, `naming`
/// listing those beside `filter`, and the include paths. A hidden name beats any `400`.
async fn scanned<G: Gate>(
    call: &Call<'_, G>,
    tx: &mut TenantTx<'_>,
    collection: &Collection,
    caller: &G::Caller,
    scope: &ReadScope,
    params: &[(String, String)],
    naming: &[&str],
) -> Result<Option<Includes>, Failure> {
    if call.state.gate.is_guest(call.identity) {
        return guest_scanned(call, tx, collection, caller, scope, params, naming).await;
    }
    let hidden = grammar::hidden_names(params, collection, scope, naming).map_err(ApiError::from)?;
    let mut refused: Vec<ApiError> = hidden.into_iter().map(ApiError::from).collect();
    let included = match Includes::plan(call, tx, collection, caller, scope, params).await {
        Ok(included) => Some(included),
        Err(Failure::Api(error)) if error.status() == StatusCode::FORBIDDEN => {
            refused.push(error);
            None
        }
        Err(other) if refused.is_empty() => return Err(other),
        Err(_) => None,
    };
    if let Some(refused) = ApiError::all(refused) {
        return Err(refused.into());
    }
    Ok(included.flatten())
}

/// [`scanned`] for a guest (spec p2/25 → Guest answers): one pass, in which hidden and absent are
/// one class, so every sent name outside the guest's readable set answers alike, sorted by
/// parameter. A name of an included type is judged by that level's scope.
async fn guest_scanned<G: Gate>(
    call: &Call<'_, G>,
    tx: &mut TenantTx<'_>,
    collection: &Collection,
    caller: &G::Caller,
    scope: &ReadScope,
    params: &[(String, String)],
    naming: &[&str],
) -> Result<Option<Includes>, Failure> {
    let mut refused: std::collections::BTreeSet<String> = grammar::guest_names(params, collection, scope, naming)
        .into_iter()
        .map(|error| error.parameter)
        .collect();
    let included = match Includes::plan(call, tx, collection, caller, scope, params).await {
        Ok(included) => included,
        Err(Failure::Api(error)) if error.status().is_client_error() => {
            refused.insert("include".to_owned());
            None
        }
        Err(other) => return Err(other),
    };
    for (key, value) in params {
        let Some(kind) = key.strip_prefix("fields[").and_then(|rest| rest.strip_suffix(']')) else {
            continue;
        };
        if kind == collection.name() {
            continue;
        }
        let level = included.as_ref().and_then(|included| {
            included
                .plan
                .levels
                .iter()
                .find(|level| level.target.name() == kind)
                .and_then(|level| level.scope.as_ref().map(|scope| (&level.target, scope)))
        });
        let readable = level.is_some_and(|(target, scope)| grammar::guest_reads_all(target, scope, value));
        if !readable {
            refused.insert(key.clone());
        }
    }
    let answer = refused
        .into_iter()
        .map(|parameter| ApiError::from(core_query::QueryError::guest_name(&parameter)))
        .collect();
    match ApiError::all(answer) {
        Some(refused) => Err(refused.into()),
        None => Ok(included),
    }
}

/// The collections and read scopes include paths reach (spec p2/03 → Include contract, step
/// 3): the request's resolution (step 5) and access stage (step 7) in its transaction. A
/// collection the caller may not read is denied (`None`), never the request's `403` (D4).
struct RequestTargets<'r, 't, 'c, G: Gate> {
    gate: &'r G,
    engine: &'r Engine,
    tx: &'t mut TenantTx<'c>,
    caller: &'r G::Caller,
    stamp: Option<core_model::AuthorizationVersion>,
}

impl<G: Gate> include::Targets for RequestTargets<'_, '_, '_, G> {
    type Error = Failure;

    fn target<'a>(&'a mut self, name: &'a str) -> BoxFuture<'a, Result<Option<include::Target>, Failure>> {
        Box::pin(async move {
            let resolved = match self.engine.resolve(self.tx, name, Fresh::Registry).await {
                Ok(resolved) => resolved,
                Err(EngineError::CollectionNotFound(_)) => return Ok(None),
                Err(other) => return Err(other.into()),
            };
            let collection = resolved.collection;
            // Kn-dev spec p9/07 R33: a node admin's operation includes the collections it opens.
            let at_root = self.tx.is_root() || self.gate.node_admin(name);
            if let Err(refused) = include_reaches(at_root, name, &collection) {
                return Err(refused.into());
            }
            let scope = match self
                .gate
                .access(self.caller, self.tx, &collection, Operation::Read)
                .await
            {
                // P4: one bundle per request; a level from another is a replica converging.
                Ok(scope) if scope.stamp() != self.stamp => {
                    return Err(ApiError::busy("authorization changed during the request").into());
                }
                Ok(scope) => Some(scope),
                Err(error) if matches!(error.status(), StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN) => None,
                Err(error) => return Err(error.into()),
            };
            Ok(Some(include::Target { collection, scope }))
        })
    }
}

/// [`RelatedScopes`] for `caller`, whose read of the primary data `scope` decided.
fn related_scopes<'r, G: Gate>(
    state: &'r RecordsState<G>,
    caller: &'r G::Caller,
    scope: &ReadScope,
) -> RelatedScopes<'r, G> {
    RelatedScopes {
        gate: &*state.gate,
        engine: &state.engine,
        caller,
        stamp: scope.stamp(),
    }
}

/// The targets of a response's formula paths (kn-dev spec p8/40 R47): the access stage of an
/// include, whose refusal is a formula's error and never the request's.
struct RelatedScopes<'r, G: Gate> {
    gate: &'r G,
    engine: &'r Engine,
    caller: &'r G::Caller,
    stamp: Option<core_model::AuthorizationVersion>,
}

impl<G: Gate> crate::related::Scopes for RelatedScopes<'_, G> {
    fn scope<'a>(
        &'a mut self,
        tx: &'a mut TenantTx<'_>,
        name: &'a str,
    ) -> BoxFuture<'a, Result<Option<include::Target>, ApiError>> {
        Box::pin(async move {
            let system = self.engine.pipeline().registry().get(name).is_some();
            // Kn-dev spec p9/03 R23: off the root, the binding reads nothing of a system collection.
            if system && !tx.is_root() && !self.gate.node_admin(name) {
                return Ok(None);
            }
            let mut targets = RequestTargets {
                gate: self.gate,
                engine: self.engine,
                tx,
                caller: self.caller,
                stamp: self.stamp,
            };
            match include::Targets::target(&mut targets, name).await {
                Ok(target) => Ok(target),
                Err(Failure::Api(error)) => Err(error),
                Err(Failure::Stale) => Err(ApiError::busy(&format!("the definition of {name} changed"))),
            }
        })
    }
}

/// Kn-dev spec p9/03 R23: off the root, an include never reaches a `root` collection (every
/// system collection): the binding reads nothing of it, so the path is the parameter's `400`.
fn include_reaches(at_root: bool, name: &str, collection: &Collection) -> Result<(), core_query::QueryError> {
    if at_root || collection.origin == core_model::Origin::User {
        return Ok(());
    }
    Err(core_query::QueryError::new(
        "include",
        format!("Collection '{name}' cannot be included at this org node"),
    ))
}

/// Resolves one-hop to-one sort fields with the same access stage as an include.
async fn related_sorts<G: Gate>(
    call: &Call<'_, G>,
    tx: &mut TenantTx<'_>,
    collection: &Collection,
    caller: &G::Caller,
    scope: &ReadScope,
    params: &[(String, String)],
) -> Result<std::collections::BTreeMap<String, grammar::RelatedSort>, Failure> {
    use core_query::include::Targets as _;

    let mut sorts = std::collections::BTreeMap::new();
    let mut targets = RequestTargets {
        gate: call.state.gate.as_ref(),
        engine: &call.state.engine,
        tx,
        caller,
        stamp: scope.stamp(),
    };
    for (name, _) in grammar::sort_entries(params) {
        let Some((relationship, field_name)) = name.split_once('.') else {
            continue;
        };
        if sorts.contains_key(name) || field_name.contains('.') {
            continue;
        }
        if scope.hides(collection, relationship) {
            return Err(ApiError::from(core_query::QueryError::hidden("sort", collection.name())).into());
        }
        let Some(include::Relation::ToOne { column, target, .. }) = include::to_one(collection, relationship) else {
            continue;
        };
        let Some(target) = targets.target(&target).await? else {
            continue;
        };
        let Some(read) = target.scope else {
            return Err(ApiError::from(core_query::QueryError::hidden("sort", target.collection.name())).into());
        };
        if read.hides(&target.collection, field_name) {
            return Err(ApiError::from(core_query::QueryError::hidden("sort", target.collection.name())).into());
        }
        let Some(field) = grammar::query_field(&target.collection, field_name).filter(|field| !field.config.many)
        else {
            continue;
        };
        let source = core_query::sql::Source::of(targets.tx, &target.collection).map_err(db_error)?;
        sorts.insert(
            name.to_owned(),
            grammar::RelatedSort {
                foreign_key: column,
                source,
                conditions: read.conditions().to_vec(),
                field,
                options: grammar::option_order(&target.collection, field_name),
            },
        );
    }
    Ok(sorts)
}

/// The record entry's caller as a [`record_extension::Reader`] (kn-dev spec p6/09 C22).
#[derive(Debug)]
pub struct CallerReader<'a, G: Gate> {
    gate: &'a G,
    engine: &'a Engine,
    caller: &'a G::Caller,
}

impl<'a, G: Gate> CallerReader<'a, G> {
    /// The reader of a request that has its caller.
    pub fn new(gate: &'a G, engine: &'a Engine, caller: &'a G::Caller) -> Self {
        Self { gate, engine, caller }
    }
}

impl<G: Gate> CallerReader<'_, G> {
    async fn scope(&self, tx: &mut TenantTx<'_>, name: &str) -> Result<Option<(Collection, ReadScope)>, ApiError> {
        let resolved = match self.engine.resolve(tx, name, Fresh::Registry).await {
            Ok(resolved) => resolved,
            Err(EngineError::CollectionNotFound(_)) => return Ok(None),
            Err(error) => return Err(error.into()),
        };
        match self
            .gate
            .access(self.caller, tx, &resolved.collection, Operation::Read)
            .await
        {
            Ok(scope) => Ok(Some((resolved.collection, scope))),
            Err(error) if error.is_denial() => Ok(None),
            Err(error) => Err(error),
        }
    }
}

impl<G: Gate> record_extension::Reader for CallerReader<'_, G> {
    fn user(&self) -> Option<Uuid> {
        match self.gate.actor(self.caller) {
            Some(Actor::User { user_id, .. }) => Some(user_id),
            _ => None,
        }
    }

    fn holds(&self, permission: &str) -> bool {
        self.gate.permission_result(self.caller, permission).unwrap_or(false)
    }

    fn hidden<'a>(
        &'a self,
        tx: &'a mut TenantTx<'_>,
        collection: &'a str,
    ) -> BoxFuture<'a, Result<Option<std::collections::BTreeSet<String>>, ApiError>> {
        Box::pin(async move {
            let Some((collection, scope)) = self.scope(tx, collection).await? else {
                return Ok(None);
            };
            Ok(Some(
                collection
                    .spec
                    .fields
                    .iter()
                    .map(|field| field.name.clone())
                    .filter(|name| scope.hides(&collection, name))
                    .collect(),
            ))
        })
    }

    fn wire_id<'a>(
        &'a self,
        tx: &'a mut TenantTx<'_>,
        collection: &'a str,
        id: Uuid,
    ) -> BoxFuture<'a, Result<String, ApiError>> {
        Box::pin(async move {
            match self.engine.resolve(tx, collection, Fresh::Registry).await {
                Ok(resolved) => Ok(resolved.collection.prefixes.wire(collection, &id.to_string())),
                Err(EngineError::CollectionNotFound(_)) => Ok(id.to_string()),
                Err(error) => Err(error.into()),
            }
        })
    }

    fn readable<'a>(
        &'a self,
        tx: &'a mut TenantTx<'_>,
        collection: &'a str,
        ids: &'a [Uuid],
    ) -> BoxFuture<'a, Result<std::collections::BTreeSet<Uuid>, ApiError>> {
        Box::pin(async move {
            let mut readable = std::collections::BTreeSet::new();
            let Some((collection, scope)) = self.scope(tx, collection).await? else {
                return Ok(readable);
            };
            for id in ids {
                if self.engine.readable(tx, &collection, &scope, *id).await? {
                    readable.insert(*id);
                }
            }
            Ok(readable)
        })
    }

    fn decision<'a>(
        &'a self,
        tx: &'a mut TenantTx<'_>,
        collection: &'a str,
    ) -> BoxFuture<'a, Result<Option<ReadDecision>, ApiError>> {
        Box::pin(async move {
            match read_decision_in(self.gate, self.engine, tx, self.caller, collection).await {
                Ok(decision) => Ok(Some(decision)),
                Err(error) if matches!(error.status(), StatusCode::FORBIDDEN | StatusCode::NOT_FOUND) => Ok(None),
                Err(error) => Err(error),
            }
        })
    }

    fn row_writes<'a>(
        &'a self,
        tx: &'a mut TenantTx<'_>,
        collection: &'a str,
        id: Uuid,
    ) -> BoxFuture<'a, Result<record_extension::RowWrites, ApiError>> {
        Box::pin(async move {
            match self.engine.pipeline().registry().get(collection) {
                Some(collection) => self.gate.row_writes(self.caller, tx, collection, id).await,
                None => Ok(record_extension::RowWrites::default()),
            }
        })
    }
}

/// Kn-dev spec p8/16 R12, R14: a derivation's lookup reads with the writer's read scope, the
/// decision its `GET /api/{target}/{id}` would make; a flow's caller is its run identity.
impl<G: Gate> core_metadata::derive::LookupScope for CallerReader<'_, G> {
    fn hidden<'a>(
        &'a self,
        tx: &'a mut TenantTx<'_>,
        collection: &'a str,
    ) -> BoxFuture<'a, Result<Option<std::collections::BTreeSet<String>>, WriteError>> {
        Box::pin(async move {
            record_extension::Reader::hidden(self, tx, collection)
                .await
                .map_err(lookup_error)
        })
    }

    fn readable<'a>(
        &'a self,
        tx: &'a mut TenantTx<'_>,
        collection: &'a str,
        id: Uuid,
    ) -> BoxFuture<'a, Result<bool, WriteError>> {
        Box::pin(async move {
            record_extension::Reader::readable(self, tx, collection, &[id])
                .await
                .map(|readable| readable.contains(&id))
                .map_err(lookup_error)
        })
    }
}

/// A lookup read that failed: the write fails with it, naming nothing of the record.
fn lookup_error(error: ApiError) -> WriteError {
    WriteError::Internal(format!("a derivation's lookup read failed: {}", error.status()))
}

/// The computed attributes of `collection`'s extension into `resources` (spec p3/05 C5), for
/// `reader` (kn-dev spec p6/09 C22).
/// What a write's body asks of `extension` before the write (kn-dev spec p11/02 R11). Boxed, as
/// [`detail_into`]: a module's hook reads records inside a write, so what the record entry holds
/// inline is on the stack twice.
fn save_checked<'a, G: Gate>(
    call: &'a Call<'_, G>,
    tx: &'a mut TenantTx<'_>,
    collection: &'a Collection,
    caller: &'a G::Caller,
    extension: &'a dyn RecordExtension,
) -> BoxFuture<'a, Result<serde_json::Map<String, Value>, ApiError>> {
    Box::pin(async move {
        let (id, bytes) = match call.op {
            Op::Create(bytes) => (None, bytes),
            Op::Update(id, bytes) => (collection.prefixes.stored_or_bare(collection.name(), id).ok(), bytes),
            _ => return Ok(serde_json::Map::new()),
        };
        let attributes = record_extension::attributes_of(bytes);
        let saving = record_extension::Saving {
            id,
            attributes: &attributes,
        };
        let writer = CallerReader::new(&*call.state.gate, &call.state.engine, caller);
        extension.check_save(tx, saving, &writer).await
    })
}

/// Writes what `extension` says of the one record `resource` into it (kn-dev spec p11/02 R25).
fn detail_into<'a, G: Gate>(
    state: &'a RecordsState<G>,
    tx: &'a mut TenantTx<'_>,
    caller: &'a G::Caller,
    extension: &'a dyn RecordExtension,
    resource: &'a mut Value,
) -> BoxFuture<'a, Result<(), ApiError>> {
    Box::pin(async move {
        let Some(id) = record_extension::ids([&*resource]).first().copied() else {
            return Ok(());
        };
        let reader = CallerReader::new(&*state.gate, &state.engine, caller);
        if let Some(detail) = extension.detail_for(tx, id, &reader).await? {
            detail.into_resource(resource);
        }
        Ok(())
    })
}

async fn computed_into<G: Gate>(
    state: &RecordsState<G>,
    tx: &mut TenantTx<'_>,
    collection: &Collection,
    caller: &G::Caller,
    resources: &mut [Value],
) -> Result<(), Failure> {
    // Kn-dev spec p8/25 R17: the record each entry is about.
    crate::assigned::label_records(&*state.gate, &state.engine, tx, collection, caller, resources).await?;
    let Some(extension) = state.extension(collection.name()) else {
        return Ok(());
    };
    let ids = record_extension::ids(resources.iter());
    if ids.is_empty() {
        return Ok(());
    }
    let reader = CallerReader {
        gate: &*state.gate,
        engine: &state.engine,
        caller,
    };
    let computed = extension.computed_for(tx, &ids, &reader).await?;
    record_extension::decorate(resources.iter_mut(), &computed);
    Ok(())
}

/// A list's or a get's include paths, resolved, and the fieldsets of the types they reach.
struct Includes {
    plan: include::Plan,
    fieldsets: std::collections::BTreeMap<String, std::collections::BTreeSet<String>>,
}

impl Includes {
    /// Steps 1–4 of the include contract, before any query: `None` when the request has no
    /// `include` parameter.
    async fn plan<G: Gate>(
        call: &Call<'_, G>,
        tx: &mut TenantTx<'_>,
        collection: &Collection,
        caller: &G::Caller,
        scope: &ReadScope,
        params: &[(String, String)],
    ) -> Result<Option<Self>, Failure> {
        let Some((_, value)) = params.iter().rev().find(|(k, _)| k == "include") else {
            return Ok(None);
        };
        let view = call.view;
        let paths = include::parse(value)?;
        include::limits(
            &paths,
            usize::try_from(view.u64_or(include::MAX_PATHS, 10)).unwrap_or(usize::MAX),
            usize::try_from(view.u64_or(include::MAX_DEPTH, 3)).unwrap_or(usize::MAX),
        )?;
        let mut targets = RequestTargets {
            gate: &*call.state.gate,
            engine: &call.state.engine,
            tx,
            caller,
            stamp: scope.stamp(),
        };
        let plan = include::plan(collection, scope, &paths, &mut targets).await?;
        let fieldsets = include::fieldsets(params, collection, &plan)?;
        Ok(Some(Self { plan, fieldsets }))
    }

    /// Steps 5–8: the included rows of `data`, read before the primary data renders, so its
    /// formulas reuse them (kn-dev spec p8/40 R45): they go into `reads`.
    async fn fetch<G: Gate>(
        &self,
        call: &Call<'_, G>,
        tx: &mut TenantTx<'_>,
        collection: &Collection,
        data: &[core_metadata::store::Record],
        reads: &mut crate::related::Reads,
    ) -> Result<include::Included, Failure> {
        let max = call.view.u64_or(include::MAX_RESOURCES, 5000);
        let found = call.state.engine.include(tx, &self.plan, collection, data, max).await?;
        for (index, record) in &found.resources {
            reads.seed(self.plan.levels[*index].target.name(), std::iter::once(record));
        }
        Ok(found)
    }

    /// Steps 5–9: the included resources of `data`, and the to-many linkage they bring, into
    /// `document` (its `data` already rendered): `included` is present, `[]` when nothing is
    /// related (C5).
    #[allow(clippy::too_many_arguments)]
    async fn compound<G: Gate>(
        self,
        call: &Call<'_, G>,
        tx: &mut TenantTx<'_>,
        collection: &Collection,
        caller: &G::Caller,
        found: include::Included,
        reads: &mut crate::related::Reads,
        document: &mut Value,
        rows: &mut Option<NodeRows>,
    ) -> Result<(), Failure> {
        let links = &call.ctx.links;
        let mut included = Vec::with_capacity(found.resources.len());
        let mut projections = std::collections::BTreeMap::new();
        for (index, record) in &found.resources {
            let level = &self.plan.levels[*index];
            let target = &level.target;
            // Kn-dev spec p9/06 R57: an included row counts as a returned row.
            if let Some(rows) = rows.as_mut() {
                rows.add(target, std::slice::from_ref(record));
            }
            // The fieldset of the type, within the level's read-scope field set (Access, item 3).
            let mut fields = self.fieldsets.get(target.name()).cloned();
            if let Some(allowed) = level.scope.as_ref().and_then(ReadScope::fields) {
                fields = Some(match fields {
                    Some(f) => f.intersection(allowed).cloned().collect(),
                    None => allowed.clone(),
                });
            }
            let target_scope = level
                .scope
                .as_ref()
                .ok_or_else(|| ApiError::internal(&"included row has no read scope"))?;
            if !projections.contains_key(index) {
                let level_records: Vec<&core_metadata::store::Record> = found
                    .resources
                    .iter()
                    .filter(|(at, _)| at == index)
                    .map(|(_, record)| record)
                    .collect();
                let projection = call
                    .sealing(
                        crate::formulas::Projection::new(target, call.formula)?,
                        call.state.engine.field_keys(),
                        tx.tenant().as_uuid(),
                    )
                    .relate(
                        tx,
                        &call.state.engine,
                        &mut related_scopes(call.state, caller, target_scope),
                        reads,
                        &level_records,
                        fields.as_ref(),
                        target_scope,
                    )
                    .await?;
                projections.insert(*index, projection);
            }
            let projection = projections
                .get(index)
                .ok_or_else(|| ApiError::internal(&"included projection missing"))?;
            let id = record.get("id").and_then(Value::as_str).unwrap_or_default();
            let sealed = found
                .sealed
                .get(&(target.name().to_owned(), id.to_owned()))
                .cloned()
                .unwrap_or_default();
            projection.ensure_row(&sealed).await;
            let mut value = projection.resource_sealed(record, &sealed, fields.as_ref(), target_scope, links)?;
            jsonapi::link_to_many(&mut value, &found.to_many, &collection.prefixes);
            // A sparse fieldset of the type names fields only: no computed attribute (C5).
            if !self.fieldsets.contains_key(target.name())
                && let Some(extension) = call.state.extension(target.name())
            {
                let ids = record_extension::ids([&value]);
                // No caller here: an included resource's reader-dependent attributes withhold.
                let computed = extension.computed_for(tx, &ids, &record_extension::Withholding).await?;
                record_extension::decorate([&mut value], &computed);
            }
            // A label comes only from attributes that survived the caller's projection and fieldset.
            if let Some(label) = target
                .spec
                .display_field
                .as_ref()
                .and_then(|name| value["attributes"].get(name))
                .and_then(Value::as_str)
                .filter(|label| !label.is_empty())
                .map(str::to_owned)
            {
                value["meta"]["displayLabel"] = Value::String(label);
            }
            included.push(value);
        }
        match document.get_mut("data") {
            Some(Value::Array(resources)) => {
                for value in resources {
                    jsonapi::link_to_many(value, &found.to_many, &collection.prefixes);
                }
            }
            Some(value) => jsonapi::link_to_many(value, &found.to_many, &collection.prefixes),
            None => {}
        }
        if let Value::Object(map) = document {
            map.insert("included".into(), Value::Array(included));
        }
        Ok(())
    }
}

/// A failure based on a cached user collection can change when its definition moves (C21).
/// In particular a newly active seal takes precedence over a stale ETag (p2/47 R13).
async fn explain<G: Gate>(
    state: &RecordsState<G>,
    tx: &mut TenantTx<'_>,
    resolved: &Resolved,
    failure: Failure,
) -> Failure {
    match failure {
        Failure::Api(error)
            if (matches!(
                error.status(),
                StatusCode::BAD_REQUEST | StatusCode::UNPROCESSABLE_ENTITY
            ) || error.code() == "STALE_WRITE")
                && resolved.definition.is_some() =>
        {
            match state.engine.check_definition(tx, resolved).await {
                Err(EngineError::StaleDefinition(_)) => Failure::Stale,
                _ => Failure::Api(error),
            }
        }
        other => other,
    }
}

/// The tenant's settings and the formula context a call of the entry runs with, read before its
/// transaction opens (a settings read may take a connection).
async fn environment<G: Gate>(
    state: &RecordsState<G>,
    identity: &G::Identity,
) -> Result<(View, crate::formulas::FormulaContext), ApiError> {
    let tenant = state.gate.scope(identity).id();
    let view = state
        .settings
        .tenant(tenant)
        .await
        .map_err(|e| ApiError::internal(&e))?;
    let options = core_metadata::formulas::FormulaOptions::from_view(&view).map_err(ApiError::from)?;
    let environment = core_formula::Environment::new(&jiff::Timestamp::now().to_string(), &options.time_zone)
        .map_err(|_| ApiError::internal(&"invalid formula request environment"))?;
    Ok((view, crate::formulas::FormulaContext { environment, options }))
}

/// Steps 2 to 11, with the C21 retry.
async fn serve<G: Gate>(
    state: &RecordsState<G>,
    ctx: &Context,
    head: &RequestHead,
    name: &str,
    op: &Op,
    params: &[(String, String)],
) -> Result<Response, ApiError> {
    // 2.
    let identity = state.gate.identify(head).await?;
    // 3.
    state.gate.preflight(&identity, name, op.guest_route())?;
    let guest = state.gate.is_guest(&identity);
    let (view, formula) = environment(state, &identity).await?;
    let session = core_metadata::extensions::WriteSession::new();
    let call = Call {
        state,
        ctx,
        head,
        identity: &identity,
        view: &view,
        formula: &formula,
        name,
        op,
        params,
        origin: Origin::Http,
        session: &session,
    };
    let mut fresh = Fresh::Registry;
    // A 503 DATABASE_BUSY is a replica still converging (the bundle was rebuilt between the
    // caller's evidence and the collection, or is being rebuilt): the attempt rolled back, so
    // the whole attempt runs again within the refresh wait before the client sees the 503.
    let converge_until = tokio::time::Instant::now()
        + state
            .settings
            .platform()
            .millis_or(AUTHZ_REFRESH_WAIT, Duration::from_millis(5000));
    loop {
        state.metrics.attempts.add(1, &[]);
        match attempt(&call, fresh).await {
            Ok(response) => return Ok(response),
            Err(Failure::Api(error))
                // A guest is answered at once: a flood must not hold connections (spec p2/25).
                if !guest
                    && error.status() == StatusCode::SERVICE_UNAVAILABLE
                    && error.code() == "DATABASE_BUSY"
                    && tokio::time::Instant::now() < converge_until =>
            {
                state.metrics.retries.add(1, &[]);
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
            Err(Failure::Api(error)) => return Err(error),
            Err(Failure::Stale) if fresh == Fresh::Registry => {
                state.metrics.retries.add(1, &[]);
                fresh = Fresh::Database {
                    lock: op.operation().is_write(),
                };
            }
            Err(Failure::Stale) => return Err(ApiError::busy(&format!("the definition of {name} changed twice"))),
        }
    }
}

/// The whole request under `api.request-timeout-seconds` (finding 20).
async fn handle<G: Gate>(
    state: &RecordsState<G>,
    request_id: RequestId,
    head: RequestHead,
    name: &str,
    op: Op,
) -> Response {
    let params = params(&head);
    handle_with(state, request_id, head, name, op, &params).await
}

/// [`handle`] with `params` as the query parameters.
async fn handle_with<G: Gate>(
    state: &RecordsState<G>,
    request_id: RequestId,
    head: RequestHead,
    name: &str,
    op: Op,
    params: &[(String, String)],
) -> Response {
    let ctx = context(request_id, &head, &state.settings);
    let seconds = state.settings.platform().u64_or(REQUEST_TIMEOUT_SECONDS, 25);
    let served = serve(state, &ctx, &head, name, &op, params);
    let mut response = match tokio::time::timeout(Duration::from_secs(seconds), served).await {
        Ok(Ok(response)) => response,
        Ok(Err(error)) => ctx.error(error),
        Err(_) => ctx.error(ApiError::timeout()),
    };
    if let Ok(id) = HeaderValue::from_str(ctx.request_id.as_str()) {
        response.headers_mut().insert(kn_service::REQUEST_ID_HEADER, id);
    }
    response
}

/// `GET /{slug}/api/{collection}`.
pub async fn list<G: Gate>(
    State(state): State<RecordsState<G>>,
    request_id: RequestId,
    head: RequestHead,
    Path((_, collection)): Path<(String, String)>,
) -> Response {
    handle(&state, request_id, head, &collection, Op::List).await
}

/// Drops the collection's `listOmit` attributes from listed resources (kn-dev spec p6/12 C9): a
/// page of a type's items is never a page of its large values, whatever `fields[…]` asks.
fn omit_listed(collection: &Collection, resources: &mut [Value]) {
    if collection.list_omit().is_empty() {
        return;
    }
    for resource in resources {
        if let Some(attributes) = resource.get_mut("attributes").and_then(Value::as_object_mut) {
            for name in collection.list_omit() {
                attributes.remove(name);
            }
        }
    }
}

/// Drops the collection's `listOmit` values from a `_history` list's snapshots (kn-dev spec
/// p6/12 C9); a single version's read answers them.
fn omit_versions(collection: &Collection, mut versions: Vec<Value>) -> Vec<Value> {
    if collection.list_omit().is_empty() {
        return versions;
    }
    for version in &mut versions {
        if let Some(snapshot) = version
            .pointer_mut("/attributes/snapshot")
            .and_then(Value::as_object_mut)
        {
            for name in collection.list_omit() {
                snapshot.remove(name);
            }
        }
    }
    versions
}

/// The query parameters of `head`, decoded, in order, repeats kept.
pub fn query_params(head: &RequestHead) -> Vec<(String, String)> {
    params(head)
}

/// [`list`] of `collection` with `params` in place of the request's query parameters: a route
/// that defaults or narrows a list passes them here and leaves the request's URI alone, since
/// the edge's assertion signs it.
pub async fn list_with<G: Gate>(
    State(state): State<RecordsState<G>>,
    request_id: RequestId,
    head: RequestHead,
    collection: &str,
    params: &[(String, String)],
) -> Response {
    handle_with(&state, request_id, head, collection, Op::List, params).await
}

/// [`get`] of `collection`'s record `id` with `params` in place of the request's query
/// parameters (see [`list_with`]).
pub async fn get_with<G: Gate>(
    State(state): State<RecordsState<G>>,
    request_id: RequestId,
    head: RequestHead,
    collection: &str,
    id: String,
    params: &[(String, String)],
) -> Response {
    handle_with(&state, request_id, head, collection, Op::Get(id), params).await
}

/// `GET /{slug}/api/{collection}/_aggregate` (spec p2/03 → Aggregate contract).
pub async fn aggregate<G: Gate>(
    State(state): State<RecordsState<G>>,
    request_id: RequestId,
    head: RequestHead,
    Path((_, collection)): Path<(String, String)>,
) -> Response {
    handle(&state, request_id, head, &collection, Op::Aggregate).await
}

/// `POST /{slug}/api/{collection}`.
pub async fn create<G: Gate>(
    State(state): State<RecordsState<G>>,
    request_id: RequestId,
    head: RequestHead,
    Path((_, collection)): Path<(String, String)>,
    bytes: Bytes,
) -> Response {
    handle(&state, request_id, head, &collection, Op::Create(bytes)).await
}

/// `POST /{slug}/api/record-transitions` (kn-dev spec p10/01 R14): fires one transition on one
/// record. The body names the record, so the write is the record collection's own entry.
pub async fn record_transition<G: Gate>(
    State(state): State<RecordsState<G>>,
    request_id: RequestId,
    head: RequestHead,
    bytes: Bytes,
) -> Response {
    // A caller with no subject is refused before the body is read.
    match state.gate.identify(&head).await {
        Ok(identity) if state.gate.subject(&identity).is_none() => {
            return context(request_id, &head, &state.settings).error(ApiError::no_credential());
        }
        Err(error) => return context(request_id, &head, &state.settings).error(error),
        Ok(_) => {}
    }
    match body::transition(&bytes) {
        Ok((collection, id, _)) => handle(&state, request_id, head, &collection, Op::Transition(id, bytes)).await,
        Err(error) => context(request_id, &head, &state.settings).error(error),
    }
}

/// `GET /{slug}/api/record-transitions`: the generic list of the collection (kn-dev spec p10/01
/// R28); the create's own path would otherwise answer a `GET` `405`, since a static path wins
/// over `/{slug}/api/{collection}` for every method.
pub async fn record_transitions_list<G: Gate>(
    state: State<RecordsState<G>>,
    request_id: RequestId,
    head: RequestHead,
    Path(slug): Path<String>,
) -> Response {
    list(
        state,
        request_id,
        head,
        Path((slug, core_model::RECORD_TRANSITIONS.to_owned())),
    )
    .await
}

/// The transition record a firing wrote, as a resource object (kn-dev spec p10/01 R14, R25).
fn transition_resource(
    row: &core_metadata::lifecycles::FiredRow,
    links: &LinkBuilder,
    record_tag: Option<&HeaderValue>,
) -> Value {
    let id = row.id.to_string();
    let to_one =
        |kind: &str, id: Option<Uuid>| json!({ "data": id.map(|id| json!({ "type": kind, "id": id.to_string() })) });
    let mut resource = json!({
        "type": "record-transitions",
        "id": id,
        "attributes": {
            "collection": row.collection,
            "lifecycle": row.lifecycle,
            "transition": row.transition,
            "fromState": row.from_state,
            "toState": row.to_state,
            "reason": row.reason,
            "effectiveDate": row.effective_date,
            "recordVersion": row.record_version,
            "changeSource": row.change_source,
        },
        "relationships": {
            "record": { "data": { "type": row.collection, "id": row.record_id } },
            "actor": to_one("users", row.actor),
            "flowRun": to_one("flow-runs", row.flow_run),
            "approvalRequest": to_one("approval-requests", row.approval_request),
        },
        "links": { "self": links.path(&["record-transitions", &id]) },
    });
    if let Some(tag) = record_tag {
        resource["meta"] = json!({ "record": { "etag": String::from_utf8_lossy(tag.as_bytes()) } });
    }
    resource
}

/// `GET /{slug}/api/{collection}/{id}`.
pub async fn get<G: Gate>(
    State(state): State<RecordsState<G>>,
    request_id: RequestId,
    head: RequestHead,
    Path((_, collection, id)): Path<(String, String, String)>,
) -> Response {
    handle(&state, request_id, head, &collection, Op::Get(id)).await
}

/// `PATCH /{slug}/api/{collection}/{id}`.
pub async fn update<G: Gate>(
    State(state): State<RecordsState<G>>,
    request_id: RequestId,
    head: RequestHead,
    Path((_, collection, id)): Path<(String, String, String)>,
    bytes: Bytes,
) -> Response {
    handle(&state, request_id, head, &collection, Op::Update(id, bytes)).await
}

/// `DELETE /{slug}/api/{collection}/{id}`.
pub async fn delete<G: Gate>(
    State(state): State<RecordsState<G>>,
    request_id: RequestId,
    head: RequestHead,
    Path((_, collection, id)): Path<(String, String, String)>,
) -> Response {
    handle(&state, request_id, head, &collection, Op::Delete(id)).await
}

/// `GET /{slug}/api/{collection}/{id}/_history` (spec p1/03 → History contract).
pub async fn history<G: Gate>(
    State(state): State<RecordsState<G>>,
    request_id: RequestId,
    head: RequestHead,
    Path((_, collection, id)): Path<(String, String, String)>,
) -> Response {
    handle(&state, request_id, head, &collection, Op::History(id)).await
}

/// `GET /{slug}/api/{collection}/_history` (spec p2/30 C15).
pub async fn collection_history<G: Gate>(
    State(state): State<RecordsState<G>>,
    request_id: RequestId,
    head: RequestHead,
    Path((_, collection)): Path<(String, String)>,
) -> Response {
    handle(&state, request_id, head, &collection, Op::CollectionHistory).await
}

/// `GET /{slug}/api/{collection}/{id}/_history/{version}`.
pub async fn version<G: Gate>(
    State(state): State<RecordsState<G>>,
    request_id: RequestId,
    head: RequestHead,
    Path((_, collection, id, version)): Path<(String, String, String, String)>,
) -> Response {
    handle(&state, request_id, head, &collection, Op::Version(id, version)).await
}

/// `GET /{slug}/api/{collection}/{id}/_diff?fromVersion=…&toVersion=…`.
pub async fn diff<G: Gate>(
    State(state): State<RecordsState<G>>,
    request_id: RequestId,
    head: RequestHead,
    Path((_, collection, id)): Path<(String, String, String)>,
) -> Response {
    handle(&state, request_id, head, &collection, Op::Diff(id)).await
}

/// `POST /{slug}/api/{collection}/{id}/_revert`.
pub async fn revert<G: Gate>(
    State(state): State<RecordsState<G>>,
    request_id: RequestId,
    head: RequestHead,
    Path((_, collection, id)): Path<(String, String, String)>,
    bytes: Bytes,
) -> Response {
    handle(&state, request_id, head, &collection, Op::Revert(id, bytes)).await
}

#[cfg(test)]
mod tests {
    use super::*;

    /// R31: `meta.path` is the path without the tenant prefix.
    #[test]
    fn meta_path_has_no_slug() {
        assert_eq!(path_without_tenant("/acme/api/gadgets/1"), "/api/gadgets/1");
        assert_eq!(path_without_tenant("/acme/api"), "/api");
        assert_eq!(path_without_tenant("/internal/x"), "/internal/x");
    }

    /// Kn-dev spec p9/03 R23: below the root an include path never reaches a system collection
    /// (`treeScope: root`): the parameter's `400`, naming it. A user collection is included at
    /// every binding (its rows are narrowed to the reach, R20), and the root includes both.
    #[test]
    fn root_collection_include_is_refused_off_root() {
        let system = crate::testing::gadgets();
        assert_ne!(system.origin, core_model::Origin::User);
        assert_eq!(system.tree.scope, core_model::TreeScope::Root);
        let user = {
            let mut user = system.clone();
            user.origin = core_model::Origin::User;
            user.tree = core_model::Tree::default();
            user
        };
        let refused = include_reaches(false, "gadgets", &system).unwrap_err();
        assert_eq!(refused.parameter, "include");
        assert_eq!(
            refused.detail,
            "Collection 'gadgets' cannot be included at this org node"
        );
        assert!(!refused.forbidden, "a 400, not a 403");
        let answer = ApiError::from(refused);
        assert_eq!(answer.status(), StatusCode::BAD_REQUEST);
        assert!(include_reaches(false, "gadgets", &user).is_ok());
        assert!(include_reaches(true, "gadgets", &system).is_ok());
        assert!(include_reaches(true, "gadgets", &user).is_ok());
    }

    /// Kn-dev spec p9/03 R36, p9/05 R9–R16, R25: behind the edge, core itself refuses a binding
    /// below the root `403 ORG_NODE_NOT_ENFORCED` on the collection's `_history` and `_revert`
    /// of any collection, and on every form of a `root` collection: metrics, sandboxes, users,
    /// profiles. `_aggregate` and a record's history, versions and diff of a user collection read
    /// within the reach. `list-views` is `root-write`: read below the root, its writes `403
    /// ORG_NODE_READ_ONLY`. Kn-dev spec p9/06: a `node` system collection (flow runs, bulk jobs
    /// and their results, approvals) is served like a user collection. `attempt` and the tool
    /// entry ask this before step 4, so nothing is read.
    #[test]
    fn non_root_refused_on_subresources() {
        use core_model::TreeScope;
        let id = || "0190c0de-0000-7000-8000-000000000001".to_string();
        let body = || Bytes::from_static(b"{}");
        let code = |at_root: bool, op: &Op, tree: Option<TreeScope>| {
            refused_off_root(at_root, op, tree).map(|refused| refused.code().to_owned())
        };
        let subresources = [
            ("_aggregate", Op::Aggregate),
            ("{id}/_history", Op::History(id())),
            ("_history", Op::CollectionHistory),
            ("{id}/_history/{version}", Op::Version(id(), "1".to_string())),
            ("{id}/_diff", Op::Diff(id())),
            ("{id}/_revert", Op::Revert(id(), body())),
        ];
        let records = [
            ("list", Op::List),
            ("get", Op::Get(id())),
            ("create", Op::Create(body())),
            ("update", Op::Update(id(), body())),
            ("delete", Op::Delete(id())),
        ];

        // A user collection (kn-dev spec p9/05 R9, R12–R14): `_aggregate` and per-record
        // history read within the reach; the collection's `_history` and `_revert` stay refused
        // below the root; the record routes are admitted; the root is refused nothing (R28).
        for (form, op) in &subresources {
            let refused = matches!(op, Op::CollectionHistory | Op::Revert(..));
            assert_eq!(
                code(false, op, None).is_some(),
                refused,
                "{form} of a user collection below the root"
            );
            assert_eq!(code(true, op, None), None, "{form} refused at the root");
        }
        for (form, op) in &records {
            assert_eq!(code(false, op, None), None, "{form} of a user collection refused");
        }

        // A `root` collection: every form, below the root only.
        let registry = crate::testing::registry();
        for name in ["metrics", "sandboxes", "users", "profiles", "gadgets"] {
            let collection = registry
                .get(name)
                .unwrap_or_else(|| panic!("{name} is a system collection"));
            assert_eq!(collection.tree.scope, TreeScope::Root, "{name}");
            for (form, op) in subresources.iter().chain(&records) {
                assert_eq!(
                    code(false, op, Some(TreeScope::Root)).as_deref(),
                    Some("ORG_NODE_NOT_ENFORCED"),
                    "{form} of {name} admitted below the root"
                );
                assert_eq!(
                    code(true, op, Some(TreeScope::Root)),
                    None,
                    "{form} of {name} refused at the root"
                );
            }
        }

        // `list-views`, `root-write` (R25): read below the root, written only at it.
        let list_views = registry.get("list-views").expect("list-views is a system collection");
        assert_eq!(list_views.tree.scope, TreeScope::RootWrite);
        let tree = Some(TreeScope::RootWrite);
        for (form, op) in &records {
            let expected = op.operation().is_write().then_some("ORG_NODE_READ_ONLY");
            assert_eq!(
                code(false, op, tree).as_deref(),
                expected,
                "{form} of list-views below the root"
            );
            assert_eq!(code(true, op, tree), None, "{form} of list-views at the root");
        }
        assert_eq!(
            code(false, &Op::Aggregate, tree),
            None,
            "_aggregate of list-views below the root"
        );

        // Kn-dev spec p9/06 R9, R26, R30, R32: a packaged `node` collection is served like a user
        // collection below the root, its `_aggregate` too (the table's row policies narrow it);
        // its history stays refused (R16: the system history path checks no row condition).
        for name in ["flow-runs", "bulk-jobs", "bulk-job-results", "approval-requests"] {
            let collection = registry
                .get(name)
                .unwrap_or_else(|| panic!("{name} is a system collection"));
            assert_eq!(collection.tree.scope, TreeScope::Node, "{name}");
        }
        let node = Some(TreeScope::Node);
        for (form, op) in &records {
            assert_eq!(code(false, op, node), None, "{form} of a node collection refused");
        }
        assert_eq!(code(false, &Op::Aggregate, node), None);
        for (form, op) in &subresources {
            if op.history() {
                assert_eq!(
                    code(false, op, node).as_deref(),
                    Some("ORG_NODE_NOT_ENFORCED"),
                    "{form} of a node collection below the root"
                );
            }
        }

        let refused = ApiError::org_node_not_enforced();
        assert_eq!(refused.status(), StatusCode::FORBIDDEN);
        assert_eq!(refused.code(), "ORG_NODE_NOT_ENFORCED");
        let read_only = ApiError::org_node_read_only();
        assert_eq!(read_only.status(), StatusCode::FORBIDDEN);
        assert_eq!(read_only.code(), "ORG_NODE_READ_ONLY");
    }

    /// Kn-dev spec p9/05 R16: the system history path checks the scope's id exclusions only,
    /// never its row conditions, so every history form of a system collection is refused below
    /// the root, whatever its `treeScope` (`root-write` included), before any version is read.
    /// A user collection's per-record history is not: it checks the live record in its reach.
    #[test]
    fn system_history_refused_off_root() {
        use core_model::TreeScope;
        let id = || "0190c0de-0000-7000-8000-000000000001".to_string();
        let history = [
            Op::History(id()),
            Op::Version(id(), "1".to_string()),
            Op::Diff(id()),
            Op::CollectionHistory,
            Op::Revert(id(), Bytes::from_static(b"{}")),
        ];
        for op in &history {
            for tree in [TreeScope::Root, TreeScope::RootWrite] {
                let refused = refused_off_root(false, op, Some(tree)).expect("a system history form below the root");
                assert_eq!(refused.code(), "ORG_NODE_NOT_ENFORCED", "{tree:?}");
                assert!(
                    refused_off_root(true, op, Some(tree)).is_none(),
                    "the root reads it (R28)"
                );
            }
        }
        for op in &history[..3] {
            assert!(
                refused_off_root(false, op, None).is_none(),
                "a user record's history is reach-scoped"
            );
        }
    }
}

// ---- Record tools (kn-dev spec p3/06 C3) ---------------------------------------------------

/// The operation a record tool asks of the record entry: the matching route's, with its body or
/// query parameters.
#[derive(Clone, Debug)]
pub enum ToolOperation {
    /// `POST /{collection}` with this JSON:API document.
    Create(Bytes),
    /// `PATCH /{collection}/{id}` with this JSON:API document.
    Update(String, Bytes),
    /// `DELETE /{collection}/{id}`.
    Delete(String),
    /// `GET /{collection}` with these query parameters.
    List(Vec<(String, String)>),
    /// `GET /{collection}/_aggregate` with these query parameters.
    Aggregate(Vec<(String, String)>),
    /// `GET /{collection}/{id}`.
    Get(String),
    /// `POST /record-transitions` for the record `id` with this JSON:API document (kn-dev spec
    /// p10/01 R21): the collection is the record's.
    Transition(String, Bytes),
}

impl ToolOperation {
    /// Whether the operation writes.
    pub fn is_write(&self) -> bool {
        matches!(
            self,
            Self::Create(_) | Self::Update(..) | Self::Delete(_) | Self::Transition(..)
        )
    }
}

/// One record tool call of the record entry.
#[derive(Debug)]
pub struct ToolCall<'a> {
    /// The tenant's slug: the base of the answer's links.
    pub slug: &'a str,
    /// The collection.
    pub collection: &'a str,
    /// What the tool asks.
    pub operation: ToolOperation,
    /// The run whose step calls: a write's `flowRun` (C11).
    pub run: Uuid,
    /// The root run's id: a write's `correlationId` (C11).
    pub correlation_id: Uuid,
    /// The attribute names the task writes literally: the system-maintained fields a write may
    /// hold (C5).
    pub literal: &'a std::collections::BTreeSet<String>,
    /// A module install's principal reads, not a flow (kn-dev spec p4/11 → Host functions): the
    /// collection's flow access does not apply, since a module reads records as the public API
    /// lets its principal, and only a list or a get is served.
    pub module_read: bool,
}

/// What [`tool_ready`] read before the step's transaction.
pub struct ToolReady {
    view: View,
    formula: crate::formulas::FormulaContext,
}

impl std::fmt::Debug for ToolReady {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ToolReady").finish_non_exhaustive()
    }
}

/// What a record tool's call answered; its write is not committed.
#[derive(Debug)]
pub struct ToolAnswer {
    /// The document the route answers with `200` or `201`; `None` after a delete.
    pub document: Option<Value>,
    /// The write's events: the step's transaction commits them (`Outbox::commit_all`).
    pub pending: Vec<kn_outbox::PendingReceipt>,
    /// The stored record written by this call, for checks over a group of writes.
    pub touched: Option<core_metadata::Touched>,
    /// The true `WARNING` rules of the write (spec p2/26 C1); an atomic result reports them
    /// (kn-dev spec p8/32 R13a).
    pub warnings: Vec<core_metadata::hooks::RuleWarning>,
}

/// **The record entry's part before a step's transaction** (C3): the actor's authorization has
/// converged now ([`Gate::ready`]: `503 DATABASE_BUSY` at once otherwise), and the tenant's
/// settings and formula context are read. Nothing here waits.
///
/// # Errors
/// `503 DATABASE_BUSY` while authorization converges; `500` on unreadable settings.
pub async fn tool_ready<G: Gate>(state: &RecordsState<G>, identity: &G::Identity) -> Result<ToolReady, ApiError> {
    state.gate.ready(identity).await?;
    let (view, formula) = environment(state, identity).await?;
    Ok(ToolReady { view, formula })
}

/// **The record entry's part in a step's transaction** (C3): `call` as `identity`, in `tx` (a
/// savepoint of the step's transaction), through the route's own steps ([`within`]): its answer
/// and pending events, nothing committed. Each attempt runs in a nested savepoint: a definition
/// that changed under the first is read again from the database once; a second change is `503`.
/// It never waits or sleeps.
///
/// # Errors
/// The route's answer: the status and code it would serve.
pub async fn tool_call<G: Gate>(
    state: &RecordsState<G>,
    identity: &G::Identity,
    ready: &ToolReady,
    tx: &mut TenantTx<'_>,
    call: &ToolCall<'_>,
) -> Result<ToolAnswer, ApiError> {
    tool_call_in(state, identity, ready, tx, call, true, None).await
}

/// [`tool_call`] for one write of a group (kn-dev spec p10/02 R25: a flow's `record.transaction`):
/// the registered group checks are not run over this write alone; the caller runs them once over
/// the whole group ([`run_group_checks`]).
///
/// # Errors
/// The route's answer: the status and code it would serve.
pub async fn grouped_tool_call<G: Gate>(
    state: &RecordsState<G>,
    identity: &G::Identity,
    ready: &ToolReady,
    tx: &mut TenantTx<'_>,
    call: &ToolCall<'_>,
) -> Result<ToolAnswer, ApiError> {
    tool_call_in(state, identity, ready, tx, call, false, None).await
}

/// [`grouped_tool_call`] under the group's one `session` (kn-dev spec p10/04 R10: a flow's
/// `ledger.post` stamps each entry on it, as the atomic route does).
///
/// # Errors
/// The route's answer: the status and code it would serve.
pub async fn session_tool_call<G: Gate>(
    state: &RecordsState<G>,
    identity: &G::Identity,
    ready: &ToolReady,
    tx: &mut TenantTx<'_>,
    call: &ToolCall<'_>,
    session: &core_metadata::extensions::WriteSession,
) -> Result<ToolAnswer, ApiError> {
    tool_call_in(state, identity, ready, tx, call, false, Some(session)).await
}

/// The registered group checks (kn-dev spec p10/02 R22) once over `touched`, in `tx`.
///
/// # Errors
/// The first check's refusal: its error and the operation it names.
pub async fn run_group_checks<G: Gate>(
    state: &RecordsState<G>,
    tx: &mut TenantTx<'_>,
    touched: &[core_metadata::Touched],
) -> Result<(), core_metadata::Refusal> {
    state.engine.pipeline().group_checks().run(tx, touched).await
}

async fn tool_call_in<G: Gate>(
    state: &RecordsState<G>,
    identity: &G::Identity,
    ready: &ToolReady,
    tx: &mut TenantTx<'_>,
    call: &ToolCall<'_>,
    checks: bool,
    session: Option<&core_metadata::extensions::WriteSession>,
) -> Result<ToolAnswer, ApiError> {
    if call.module_read && !matches!(call.operation, ToolOperation::List(_) | ToolOperation::Get(_)) {
        let action = match call.operation {
            ToolOperation::Create(_) => Operation::Create,
            ToolOperation::Update(..) | ToolOperation::Transition(..) => Operation::Update,
            ToolOperation::Delete(_) => Operation::Delete,
            ToolOperation::List(_) | ToolOperation::Aggregate(_) | ToolOperation::Get(_) => Operation::Read,
        };
        return Err(ApiError::forbidden(action.action(), call.collection));
    }
    let origin = Origin::Tool(call);
    entry_call(
        state,
        identity,
        ready,
        tx,
        call.slug,
        call.collection,
        &call.operation,
        request_id_of(call.correlation_id),
        origin,
        EntryExtra {
            checks: checks && call.operation.is_write(),
            session,
            ..EntryExtra::default()
        },
    )
    .await
}

/// The request id a run's, job's or command's id names (kn-dev spec p3/06 C11).
fn request_id_of(id: Uuid) -> RequestId {
    RequestId::parse(&id.to_string()).unwrap_or_else(RequestId::generate)
}

/// What a non-HTTP caller adds to the synthetic request of [`entry_call`].
#[derive(Clone, Copy, Default)]
struct EntryExtra<'a> {
    /// The write's `If-Match`.
    if_match: Option<&'a str>,
    /// The request's `User-Agent`, for the audit client.
    user_agent: Option<&'a HeaderValue>,
    /// The request's one session (kn-dev spec p10/02 R8, R11), else the call has its own.
    session: Option<&'a core_metadata::extensions::WriteSession>,
    /// Whether the call runs the group checks over its one write (kn-dev spec p10/02 R22).
    checks: bool,
}

/// What a write of `op` did to its record, as the group checks name it (kn-dev spec p10/02 R22).
fn touched_by(op: &Op, collection: &str, written: &core_metadata::Written) -> Option<core_metadata::Touched> {
    use core_metadata::group_check::Change;
    let (change, id) = match op {
        Op::Create(_) => (Change::Add, None),
        Op::Update(id, _) | Op::Revert(id, _) => (Change::Update, Some(id.clone())),
        Op::Delete(id) => (Change::Remove, Some(id.clone())),
        _ => return None,
    };
    let id = id.or_else(|| written.record.get("id").and_then(Value::as_str).map(str::to_owned))?;
    // The group checks read stored ids (kn-dev spec p10/09 R30).
    let id = crate::body::stored_text(&id);
    Some(core_metadata::Touched {
        operation: 0,
        collection: collection.to_owned(),
        id,
        change,
    })
}

/// The registered group checks over one write (kn-dev spec p10/02 R22: none is skipped on the
/// single route); a refusal is the write's own refusal, answered.
async fn single_write_checks<G: Gate>(
    state: &RecordsState<G>,
    tx: &mut TenantTx<'_>,
    op: &Op,
    collection: &str,
    written: &core_metadata::Written,
) -> Result<(), ApiError> {
    let checks = state.engine.pipeline().group_checks();
    if checks.is_empty() {
        return Ok(());
    }
    let Some(touched) = touched_by(op, collection, written) else {
        return Ok(());
    };
    checks
        .run(tx, &[touched])
        .await
        .map_err(|refusal| ApiError::from(*refusal.error))
}

/// The record entry for a record tool's or a bulk row's `operation` on `collection`, with
/// `origin`: the route's request head, then [`within`] in nested savepoints.
#[allow(clippy::too_many_arguments)]
async fn entry_call<G: Gate>(
    state: &RecordsState<G>,
    identity: &G::Identity,
    ready: &ToolReady,
    tx: &mut TenantTx<'_>,
    slug: &str,
    collection: &str,
    operation: &ToolOperation,
    request_id: RequestId,
    origin: Origin<'_>,
    extra: EntryExtra<'_>,
) -> Result<ToolAnswer, ApiError> {
    let (method, path, op, params) = match operation {
        ToolOperation::Create(bytes) => (
            axum::http::Method::POST,
            collection.to_owned(),
            Op::Create(bytes.clone()),
            &[][..],
        ),
        ToolOperation::Update(id, bytes) => (
            axum::http::Method::PATCH,
            format!("{}/{id}", collection),
            Op::Update(id.clone(), bytes.clone()),
            &[][..],
        ),
        ToolOperation::Delete(id) => (
            axum::http::Method::DELETE,
            format!("{}/{id}", collection),
            Op::Delete(id.clone()),
            &[][..],
        ),
        ToolOperation::List(params) => (
            axum::http::Method::GET,
            collection.to_owned(),
            Op::List,
            params.as_slice(),
        ),
        ToolOperation::Aggregate(params) => (
            axum::http::Method::GET,
            format!("{}/_aggregate", collection),
            Op::Aggregate,
            params.as_slice(),
        ),
        ToolOperation::Get(id) => (
            axum::http::Method::GET,
            format!("{}/{id}", collection),
            Op::Get(id.clone()),
            &[][..],
        ),
        ToolOperation::Transition(id, bytes) => (
            axum::http::Method::POST,
            "record-transitions".to_owned(),
            Op::Transition(id.clone(), bytes.clone()),
            &[][..],
        ),
    };
    // Kn-dev spec p9/06 R18 with p9/03 R36, p9/05 R25: a run or bulk row below the root is refused
    // a `root` collection, the unscoped forms and a `root-write` write before any read, as the
    // route's own `attempt` refuses them.
    // A composed command's write (kn-dev spec p9/12 R9) is the caller's literal operation, as the
    // HTTP route's: a node admin's org-tree collection is not refused here (p9/07 R33).
    let composed_admin = matches!(origin, Origin::Composed(_)) && state.gate.node_admin(collection);
    if let Some(refused) = refused_off_root(
        state.gate.at_root(identity),
        &op,
        state
            .engine
            .pipeline()
            .registry()
            .get(collection)
            .filter(|_| !composed_admin)
            .filter(|c| !(c.owned_below_root() && op.operation().is_write() && !op.history()))
            .map(|c| core_model::tree::below_root_scope(collection, c.tree.scope)),
    ) {
        return Err(refused);
    }
    // A tool reads its own collection only: an include target would skip its flow access.
    if params.iter().any(|(key, _)| key == "include") {
        return Err(core_query::QueryError::new("include", "a record tool reads no included resources").into());
    }
    let mut target = format!("/{}/api/{path}", slug);
    if !params.is_empty() {
        target.push('?');
        target.push_str(
            &url::form_urlencoded::Serializer::new(String::new())
                .extend_pairs(params)
                .finish(),
        );
    }
    // The route's own query parameters and an empty header set: no `If-Match`, no client.
    let mut headers = axum::http::HeaderMap::new();
    // Kn-dev spec p10/02 R7: an atomic operation's `meta.ifMatch` is its `If-Match`; the request's
    // `User-Agent` is the audit client's.
    if let Some(tag) = extra.if_match.and_then(|tag| HeaderValue::from_str(tag).ok()) {
        headers.insert(header::IF_MATCH, tag);
    }
    if let Some(agent) = extra.user_agent {
        headers.insert(header::USER_AGENT, agent.clone());
    }
    let head = RequestHead {
        method,
        uri: target
            .parse()
            .map_err(|_| ApiError::from(EngineError::CollectionNotFound(collection.to_owned())))?,
        headers,
    };
    let ctx = context(request_id, &head, &state.settings);
    let own_session = core_metadata::extensions::WriteSession::new();
    let session = extra.session.unwrap_or(&own_session);
    let entry = Call {
        state,
        ctx: &ctx,
        head: &head,
        identity,
        view: &ready.view,
        formula: &ready.formula,
        name: collection,
        op: &op,
        params,
        origin,
        session,
    };
    let mut fresh = Fresh::Registry;
    loop {
        let savepoint = tx.savepoint().await.map_err(db_error)?;
        let failure = match within(&entry, tx, None, fresh).await {
            Ok(entered) => {
                // Kn-dev spec p10/02 R22: a single write hands the group checks one entry; a group's
                // caller runs them once over the whole group.
                if extra.checks
                    && let Entered::Write(wrote) = &entered
                    && let Err(error) = single_write_checks(state, tx, &op, collection, &wrote.written).await
                {
                    tx.rollback_to_savepoint(savepoint).await.map_err(db_error)?;
                    return Err(error);
                }
                tx.release_savepoint(savepoint).await.map_err(db_error)?;
                return Ok(match entered {
                    Entered::Read(answer) => ToolAnswer {
                        document: Some(answer.document),
                        pending: Vec::new(),
                        touched: None,
                        warnings: Vec::new(),
                    },
                    Entered::Write(wrote) => ToolAnswer {
                        touched: touched_by(&op, collection, &wrote.written),
                        document: wrote.data.map(|data| json!({ "data": data })),
                        pending: wrote.written.pending,
                        warnings: wrote.written.warnings,
                    },
                });
            }
            Err(failure) => failure,
        };
        tx.rollback_to_savepoint(savepoint).await.map_err(db_error)?;
        match failure {
            Failure::Api(error) => return Err(error),
            Failure::Stale if fresh == Fresh::Registry => {
                fresh = Fresh::Database {
                    lock: op.operation().is_write(),
                };
            }
            Failure::Stale => {
                return Err(ApiError::busy(&format!(
                    "the definition of {} changed twice",
                    collection
                )));
            }
        }
    }
}

// ---- Bulk record jobs (kn-dev spec p6/09 C3) -----------------------------------------------

/// One row of a bulk record job at the record entry: the record route's operation as the job's
/// owner, in a savepoint of the batch's transaction.
#[derive(Debug)]
pub struct BulkCall<'a> {
    /// The tenant's slug: the base of the answer's links.
    pub slug: &'a str,
    /// The job's collection.
    pub collection: &'a str,
    /// What the row asks: a create, update or delete, or the match's list.
    pub operation: ToolOperation,
    /// The job: a write's `bulkJob` and `correlationId` (C19).
    pub job: Uuid,
    /// The write's `If-Match`: the version a selection job read at create (kn-dev spec p8/26
    /// R16), so a row changed since answers `409 STALE_WRITE`. `None` sends none.
    pub if_match: Option<&'a str>,
}

/// **The record entry's part for one bulk row** (C3): `call` as `identity` (the job's owner, a
/// run identity), in `tx` (the batch's transaction), through the route's own steps ([`within`])
/// with `Origin::Bulk`: `API_ACCESS` is required as for a tool, the collection must be one
/// [`Gate::borrows`] admits, `flowAccess` is not consulted, and reads open no sealed value. Its
/// write's request is [`Request::bulk`]. `ready` is [`tool_ready`]'s, read before the batch's
/// transaction. Nothing is committed; each attempt runs in a nested savepoint.
///
/// # Errors
/// The route's answer: the status and code it would serve.
pub async fn bulk_call<G: Gate>(
    state: &RecordsState<G>,
    identity: &G::Identity,
    ready: &ToolReady,
    tx: &mut TenantTx<'_>,
    call: &BulkCall<'_>,
) -> Result<ToolAnswer, ApiError> {
    let origin = Origin::Bulk(call);
    entry_call(
        state,
        identity,
        ready,
        tx,
        call.slug,
        call.collection,
        &call.operation,
        request_id_of(call.job),
        origin,
        EntryExtra {
            if_match: call.if_match,
            checks: call.operation.is_write(),
            ..EntryExtra::default()
        },
    )
    .await
}

// ---- Calculation runs (kn-dev spec p10/06 R10, R18) ----------------------------------------

/// One result row of a calculation run at the record entry: a create as the run's owner, in a
/// savepoint of the chunk's transaction.
#[derive(Debug)]
pub struct CalculationCall<'a> {
    /// The tenant's slug: the base of the answer's links.
    pub slug: &'a str,
    /// The output collection.
    pub collection: &'a str,
    /// What the row asks.
    pub operation: ToolOperation,
    /// The run: a write's `CALCULATION` source and `correlationId`.
    pub run: Uuid,
    /// Whether this output publishes record events (p10/06 R34).
    pub events: bool,
    /// The session shared by all outputs for a subject. Its caller runs the group checks (R18).
    pub subject_session: Option<&'a core_metadata::extensions::WriteSession>,
}

/// **The record entry's part for one result row** (kn-dev spec p10/06 R10, R18, R22): `call` as
/// `identity` (the run's owner, a run identity), in `tx` (the chunk's transaction), through the
/// route's own steps ([`within`]) with `Origin::Calculation`: as [`bulk_call`], and the write's
/// request is [`Request::calculation`]. Nothing is committed; each attempt runs in a nested
/// savepoint.
///
/// # Errors
/// The route's answer: the status and code it would serve.
pub async fn calculation_call<G: Gate>(
    state: &RecordsState<G>,
    identity: &G::Identity,
    ready: &ToolReady,
    tx: &mut TenantTx<'_>,
    call: &CalculationCall<'_>,
) -> Result<ToolAnswer, ApiError> {
    entry_call(
        state,
        identity,
        ready,
        tx,
        call.slug,
        call.collection,
        &call.operation,
        request_id_of(call.run),
        Origin::Calculation(call),
        EntryExtra {
            checks: call.subject_session.is_none() && call.operation.is_write(),
            session: call.subject_session,
            ..EntryExtra::default()
        },
    )
    .await
}

// ---- Composed commands (kn-dev spec p9/12 R9, R11) -----------------------------------------

/// One write of a composed command: `POST /{collection}` with `body` (a JSON:API document) as the
/// identity, with `id` when the command derived it.
#[derive(Debug)]
pub struct ComposedCall<'a> {
    /// The tenant's slug: the base of the answer's links.
    pub slug: &'a str,
    /// The collection.
    pub collection: &'a str,
    /// The id the command derived (a seed's), else `None` for a new one.
    pub id: Option<Uuid>,
    /// The JSON:API document, references as relationships.
    pub body: Bytes,
    /// The command's request id.
    pub request: Uuid,
}

/// **One write of a composed command** (kn-dev spec p9/12 R9, R11): `call` as `identity` in `tx`
/// (the command's own transaction, which it commits), through every stage of the request's
/// `POST /{collection}` (`API_ACCESS`, the access stage, the field gate, the pipeline with its
/// hooks, history and events), with the request's caller as the writer. A relationship's refusal
/// keeps its `/data/relationships/<field>` pointer. Nothing is committed; each attempt runs in a
/// nested savepoint. `ready` is [`tool_ready`]'s, read before the transaction.
///
/// # Errors
/// The route's answer: the status and code it would serve.
pub async fn composed_call<G: Gate>(
    state: &RecordsState<G>,
    identity: &G::Identity,
    ready: &ToolReady,
    tx: &mut TenantTx<'_>,
    call: &ComposedCall<'_>,
) -> Result<ToolAnswer, ApiError> {
    entry_call(
        state,
        identity,
        ready,
        tx,
        call.slug,
        call.collection,
        &ToolOperation::Create(call.body.clone()),
        request_id_of(call.request),
        Origin::Composed(call.id),
        EntryExtra {
            checks: true,
            ..EntryExtra::default()
        },
    )
    .await
}

/// **One update of a composed command** (kn-dev spec p9/12 R20): `PATCH /{collection}/{id}` with
/// `body` as `identity` in `tx`, as [`composed_call`] runs its create: every stage of the
/// request's route, the caller the writer, nothing committed.
///
/// # Errors
/// The route's answer: the status and code it would serve.
pub async fn composed_update<G: Gate>(
    state: &RecordsState<G>,
    identity: &G::Identity,
    ready: &ToolReady,
    tx: &mut TenantTx<'_>,
    call: &ComposedCall<'_>,
    id: &str,
) -> Result<ToolAnswer, ApiError> {
    entry_call(
        state,
        identity,
        ready,
        tx,
        call.slug,
        call.collection,
        &ToolOperation::Update(id.to_owned(), call.body.clone()),
        request_id_of(call.request),
        Origin::Composed(None),
        EntryExtra {
            checks: true,
            ..EntryExtra::default()
        },
    )
    .await
}

// ---- Atomic requests (kn-dev spec p10/02) --------------------------------------------------

/// One operation of an atomic request at the record entry (kn-dev spec p10/02 R7).
#[derive(Debug)]
pub struct AtomicCall<'a> {
    /// The tenant's slug: the base of the answer's links.
    pub slug: &'a str,
    /// The collection.
    pub collection: &'a str,
    /// What the operation asks: a create, an update or a delete.
    pub operation: ToolOperation,
    /// The write's `If-Match` (`meta.ifMatch`).
    pub if_match: Option<&'a str>,
    /// The request's id: every write's `correlationId` (R8, R23).
    pub request_id: RequestId,
    /// The request's `User-Agent`, for the audit client.
    pub user_agent: Option<&'a HeaderValue>,
    /// The request's one instant and module-call budget (R8, R11).
    pub session: &'a core_metadata::extensions::WriteSession,
}

/// **One operation of an atomic request** (kn-dev spec p10/02 R7, R10): `POST`, `PATCH` or
/// `DELETE /{collection}[/{id}]` as `identity` in `tx` (the request's transaction, which the
/// caller commits), through every stage of the single route, with the request's one
/// [`core_metadata::extensions::WriteSession`]. The answer is the stored record as `GET` serves
/// it. Nothing is committed; each attempt runs in a nested savepoint, so a failed operation leaves
/// the transaction as it was before it. The group checks are not run: the caller runs them once.
///
/// # Errors
/// The route's answer: the status and code it would serve.
pub async fn atomic_call<G: Gate>(
    state: &RecordsState<G>,
    identity: &G::Identity,
    ready: &ToolReady,
    tx: &mut TenantTx<'_>,
    call: &AtomicCall<'_>,
) -> Result<ToolAnswer, ApiError> {
    let operation = match &call.operation {
        ToolOperation::Create(_) => Operation::Create,
        ToolOperation::Update(..) | ToolOperation::Transition(..) => Operation::Update,
        ToolOperation::Delete(_) => Operation::Delete,
        ToolOperation::List(_) | ToolOperation::Aggregate(_) | ToolOperation::Get(_) => {
            return Err(ApiError::forbidden(Operation::Read.action(), call.collection));
        }
    };
    state.gate.group_write_refused(identity, call.collection, operation)?;
    entry_call(
        state,
        identity,
        ready,
        tx,
        call.slug,
        call.collection,
        &call.operation,
        call.request_id.clone(),
        Origin::Atomic,
        EntryExtra {
            if_match: call.if_match,
            user_agent: call.user_agent,
            session: Some(call.session),
            checks: false,
        },
    )
    .await
}

/// **A read of the ledger routes** (kn-dev spec p10/04 R16): `GET /{collection}` with `call`'s query
/// as the caller, in `tx`, through every stage of the single route's read. A reversal reads the
/// group it reverses this way, so profile, field security and reach decide what it sees.
///
/// # Errors
/// The route's answer: the status and code it would serve.
pub async fn read_call<G: Gate>(
    state: &RecordsState<G>,
    identity: &G::Identity,
    ready: &ToolReady,
    tx: &mut TenantTx<'_>,
    call: &AtomicCall<'_>,
) -> Result<ToolAnswer, ApiError> {
    if !matches!(call.operation, ToolOperation::List(_)) {
        return Err(ApiError::forbidden(Operation::Read.action(), call.collection));
    }
    entry_call(
        state,
        identity,
        ready,
        tx,
        call.slug,
        call.collection,
        &call.operation,
        call.request_id.clone(),
        Origin::Atomic,
        EntryExtra {
            if_match: None,
            user_agent: call.user_agent,
            session: Some(call.session),
            checks: false,
        },
    )
    .await
}

// ---- Documents (kn-dev spec p6/12 C10) ------------------------------------------------------

/// One document's snapshot read at the record entry: the root record by id with the template's
/// include paths and sparse fieldsets.
#[derive(Debug)]
pub struct DocumentsRead<'a> {
    /// The tenant's slug: the base of the answer's links.
    pub slug: &'a str,
    /// The root collection.
    pub collection: &'a str,
    /// The root record's id.
    pub id: &'a str,
    /// `include` and `fields[<type>]` parameters.
    pub params: Vec<(String, String)>,
    /// The request's id.
    pub request: Uuid,
}

/// **The record entry's part for a document's snapshot** (kn-dev spec p6/12 C10): the `GET` of
/// `read.id` as `identity` in `tx` (a read-only `TenantTx` the caller opened and closes before
/// the render), through every stage of a request's `GET` with `include` and sparse fieldsets
/// (object grants, owner scope, row predicates, field visibility; each include level through
/// the access stage), labels on to-one relationships, `API_ACCESS` required, and **no field key**:
/// a sealed value is never opened. Its answer is the JSON:API document.
///
/// # Errors
/// The route's answer: `404` for a record that does not exist or that the caller cannot read.
pub async fn documents_read<G: Gate>(
    state: &RecordsState<G>,
    identity: &G::Identity,
    ready: &ToolReady,
    tx: &mut TenantTx<'_>,
    read: &DocumentsRead<'_>,
) -> Result<Value, ApiError> {
    record_read(state, identity, ready, tx, read, Origin::Documents).await
}

/// **The record entry's part for a form document** (kn-dev spec p6/17 R11, R32): as
/// [`documents_read`], but a sealed value the identity may read is opened. The caller never
/// answers one: a protected value leaves core only as a hint, or in a review's and a signed PDF.
///
/// # Errors
/// The route's answer: `404` for a record that does not exist or that the caller cannot read.
pub async fn form_read<G: Gate>(
    state: &RecordsState<G>,
    identity: &G::Identity,
    ready: &ToolReady,
    tx: &mut TenantTx<'_>,
    read: &DocumentsRead<'_>,
) -> Result<Value, ApiError> {
    record_read(state, identity, ready, tx, read, Origin::Forms).await
}

async fn record_read<G: Gate>(
    state: &RecordsState<G>,
    identity: &G::Identity,
    ready: &ToolReady,
    tx: &mut TenantTx<'_>,
    read: &DocumentsRead<'_>,
    origin: Origin<'_>,
) -> Result<Value, ApiError> {
    let op = Op::Get(read.id.to_owned());
    let mut target = format!("/{}/api/{}/{}", read.slug, read.collection, read.id);
    if !read.params.is_empty() {
        target.push('?');
        target.push_str(
            &url::form_urlencoded::Serializer::new(String::new())
                .extend_pairs(&read.params)
                .finish(),
        );
    }
    let head = RequestHead {
        method: axum::http::Method::GET,
        uri: target
            .parse()
            .map_err(|_| ApiError::from(EngineError::CollectionNotFound(read.collection.to_owned())))?,
        headers: axum::http::HeaderMap::new(),
    };
    let request_id = RequestId::parse(&read.request.to_string()).unwrap_or_else(RequestId::generate);
    let ctx = context(request_id, &head, &state.settings);
    let session = core_metadata::extensions::WriteSession::new();
    let entry = Call {
        state,
        ctx: &ctx,
        head: &head,
        identity,
        view: &ready.view,
        formula: &ready.formula,
        name: read.collection,
        op: &op,
        params: &read.params,
        origin,
        session: &session,
    };
    let mut fresh = Fresh::Registry;
    loop {
        let savepoint = tx.savepoint().await.map_err(db_error)?;
        let failure = match within(&entry, tx, None, fresh).await {
            Ok(Entered::Read(answer)) => {
                tx.release_savepoint(savepoint).await.map_err(db_error)?;
                return Ok(answer.document);
            }
            Ok(Entered::Write(_)) => {
                tx.rollback_to_savepoint(savepoint).await.map_err(db_error)?;
                return Err(ApiError::internal(&"a document's read wrote"));
            }
            Err(failure) => failure,
        };
        tx.rollback_to_savepoint(savepoint).await.map_err(db_error)?;
        match failure {
            Failure::Api(error) => return Err(error),
            Failure::Stale if fresh == Fresh::Registry => fresh = Fresh::Database { lock: false },
            Failure::Stale => {
                return Err(ApiError::busy(&format!(
                    "the definition of {} changed twice",
                    read.collection
                )));
            }
        }
    }
}

/// One read of a data snapshot's capture (kn-dev spec p10/07 R10): a record by id (or by a config
/// type's natural key) or one page of a filtered list, with `params`.
#[derive(Debug)]
pub struct SnapshotRead<'a> {
    /// The tenant's slug: the base of the answer's links.
    pub slug: &'a str,
    /// The collection (a config type is a system collection).
    pub collection: &'a str,
    /// The record's id or natural key; `None` is a list read.
    pub id: Option<&'a str>,
    /// `filter[..]`, `sort`, `page[size]` and `fields[..]` parameters.
    pub params: Vec<(String, String)>,
    /// The request's id.
    pub request: Uuid,
}

/// **The record entry's part for a capture** (kn-dev spec p10/07 R10): the same read as
/// [`documents_read`] (every stage of a request's `GET`, `API_ACCESS` required, **no field key**:
/// a sealed value is never opened, a withheld field has no value), for one record or one list
/// page. The caller's read-only `TenantTx` carries the capture's isolation.
///
/// # Errors
/// The route's answer: `404` for a record that does not exist or that the caller cannot read.
pub async fn snapshot_read<G: Gate>(
    state: &RecordsState<G>,
    identity: &G::Identity,
    ready: &ToolReady,
    tx: &mut TenantTx<'_>,
    read: &SnapshotRead<'_>,
) -> Result<Value, ApiError> {
    match read.id {
        Some(id) => {
            let one = DocumentsRead {
                slug: read.slug,
                collection: read.collection,
                id,
                params: read.params.clone(),
                request: read.request,
            };
            documents_read(state, identity, ready, tx, &one).await
        }
        None => {
            let op = Op::List;
            let mut target = format!("/{}/api/{}", read.slug, read.collection);
            if !read.params.is_empty() {
                target.push('?');
                target.push_str(
                    &url::form_urlencoded::Serializer::new(String::new())
                        .extend_pairs(&read.params)
                        .finish(),
                );
            }
            let head = RequestHead {
                method: axum::http::Method::GET,
                uri: target
                    .parse()
                    .map_err(|_| ApiError::from(EngineError::CollectionNotFound(read.collection.to_owned())))?,
                headers: axum::http::HeaderMap::new(),
            };
            let request_id = RequestId::parse(&read.request.to_string()).unwrap_or_else(RequestId::generate);
            let ctx = context(request_id, &head, &state.settings);
            let session = core_metadata::extensions::WriteSession::new();
            let entry = Call {
                state,
                ctx: &ctx,
                head: &head,
                identity,
                view: &ready.view,
                formula: &ready.formula,
                name: read.collection,
                op: &op,
                params: &read.params,
                origin: Origin::Documents,
                session: &session,
            };
            let mut fresh = Fresh::Registry;
            loop {
                let savepoint = tx.savepoint().await.map_err(db_error)?;
                let failure = match within(&entry, tx, None, fresh).await {
                    Ok(Entered::Read(answer)) => {
                        tx.release_savepoint(savepoint).await.map_err(db_error)?;
                        return Ok(answer.document);
                    }
                    Ok(Entered::Write(_)) => {
                        tx.rollback_to_savepoint(savepoint).await.map_err(db_error)?;
                        return Err(ApiError::internal(&"a capture's read wrote"));
                    }
                    Err(failure) => failure,
                };
                tx.rollback_to_savepoint(savepoint).await.map_err(db_error)?;
                match failure {
                    Failure::Api(error) => return Err(error),
                    Failure::Stale if fresh == Fresh::Registry => fresh = Fresh::Database { lock: false },
                    Failure::Stale => {
                        return Err(ApiError::busy(&format!(
                            "the definition of {} changed twice",
                            read.collection
                        )));
                    }
                }
            }
        }
    }
}

/// One page of an offboarding's export (kn-dev spec p9/12 R31): `GET /{collection}` with `params`
/// as the requester.
#[derive(Debug)]
pub struct ExportList<'a> {
    /// The tenant's slug: the base of the answer's links.
    pub slug: &'a str,
    /// The collection.
    pub collection: &'a str,
    /// The list's query parameters (a page of ids: `filter[id][in]`, `sort`, `page[size]`).
    pub params: Vec<(String, String)>,
    /// The export job's id, the read's correlation id.
    pub request: Uuid,
}

/// **An export page's read** (kn-dev spec p9/12 R31): `list` as `identity` (the requester's run
/// identity at its root assignment) in `tx`, through the list route's own steps: the access stage,
/// the read scope's rows and fields, the field gate, sealed values opened as the HTTP read opens
/// them. Nothing is written; the read runs in a nested savepoint. `ready` is [`tool_ready`]'s.
///
/// # Errors
/// The route's answer: the status and code it would serve.
pub async fn export_list<G: Gate>(
    state: &RecordsState<G>,
    identity: &G::Identity,
    ready: &ToolReady,
    tx: &mut TenantTx<'_>,
    list: &ExportList<'_>,
) -> Result<Value, ApiError> {
    let op = Op::List;
    let mut target = format!("/{}/api/{}", list.slug, list.collection);
    if !list.params.is_empty() {
        target.push('?');
        target.push_str(
            &url::form_urlencoded::Serializer::new(String::new())
                .extend_pairs(&list.params)
                .finish(),
        );
    }
    let head = RequestHead {
        method: axum::http::Method::GET,
        uri: target
            .parse()
            .map_err(|_| ApiError::from(EngineError::CollectionNotFound(list.collection.to_owned())))?,
        headers: axum::http::HeaderMap::new(),
    };
    let request_id = RequestId::parse(&list.request.to_string()).unwrap_or_else(RequestId::generate);
    let ctx = context(request_id, &head, &state.settings);
    let session = core_metadata::extensions::WriteSession::new();
    let entry = Call {
        state,
        ctx: &ctx,
        head: &head,
        identity,
        view: &ready.view,
        formula: &ready.formula,
        name: list.collection,
        op: &op,
        params: &list.params,
        origin: Origin::Export,
        session: &session,
    };
    let mut fresh = Fresh::Registry;
    loop {
        let savepoint = tx.savepoint().await.map_err(db_error)?;
        let failure = match within(&entry, tx, None, fresh).await {
            Ok(Entered::Read(answer)) => {
                tx.release_savepoint(savepoint).await.map_err(db_error)?;
                return Ok(answer.document);
            }
            Ok(Entered::Write(_)) => {
                tx.rollback_to_savepoint(savepoint).await.map_err(db_error)?;
                return Err(ApiError::internal(&"an export page wrote"));
            }
            Err(failure) => failure,
        };
        tx.rollback_to_savepoint(savepoint).await.map_err(db_error)?;
        match failure {
            Failure::Api(error) => return Err(error),
            Failure::Stale if fresh == Fresh::Registry => fresh = Fresh::Database { lock: false },
            Failure::Stale => {
                return Err(ApiError::busy(&format!(
                    "the definition of {} changed twice",
                    list.collection
                )));
            }
        }
    }
}

/// A record as a record tool answers it (kn-dev spec p3/06 C8): the API's resource object without
/// its links, each to-one relationship's linkage under `references` (a to-many one has none). Run
/// state is served as JSON:API attribute values, which never hold a `relationships` or `links`
/// member.
pub fn tool_resource(value: &Value) -> Value {
    let mut resource = value.as_object().cloned().unwrap_or_default();
    resource.remove("links");
    if let Some(Value::Object(relationships)) = resource.remove("relationships") {
        let references: serde_json::Map<String, Value> = relationships
            .into_iter()
            .filter_map(|(field, relationship)| Some((field, relationship.get("data")?.clone())))
            .collect();
        if !references.is_empty() {
            resource.insert("references".into(), Value::Object(references));
        }
    }
    Value::Object(resource)
}

/// A record event's values as one user reads them (kn-dev spec p3/07 C6): what a record run's
/// state holds for its actor. Built by [`tool_projection`].
#[derive(Clone, Debug)]
pub struct ToolProjection {
    collection: Collection,
    /// The fields the user reads.
    readable: std::collections::BTreeSet<String>,
    /// The read scope's row conditions (spec p2/25's owner scope among them); empty for every row.
    rows: Vec<core_query::Condition>,
}

impl ToolProjection {
    /// Every field and row of `collection`, for a collection whose records are read through
    /// another one (`record-entries`, kn-dev spec p8/25): the caller has checked that record.
    pub fn through_record(collection: &Collection) -> Self {
        Self {
            collection: collection.clone(),
            readable: collection
                .fields
                .iter()
                .filter(|f| !f.spec.server_only)
                .map(|f| f.name().to_owned())
                .collect(),
            rows: Vec::new(),
        }
    }

    /// Whether the user's read scope admits the stored record `values` (kn-dev spec p4/05 C12):
    /// the check a read through the API makes. Undecidable is outside.
    pub fn admits(&self, values: &core_metadata::store::Record) -> bool {
        self.rows.is_empty() || core_query::scope::in_scope(values, &self.rows)
    }

    /// Whether the user reads `field`: `changedFields` lists only these.
    pub fn reads(&self, field: &str) -> bool {
        self.readable.contains(field)
    }

    /// Whether `field`'s value enters the state: a field the user reads whose value an event
    /// holds, so no encrypted, formula or rollup field (a `record.get` step reads those).
    fn keeps(&self, field: &str) -> bool {
        self.reads(field)
            && self
                .collection
                .field(field)
                .is_none_or(|f| !f.spec.encrypted && !f.entry.computed)
    }

    /// `values` (a stored record: field names to stored values, references as ids) in the
    /// record tools' shape: `{type, id, attributes, references}`.
    pub fn resource(&self, values: &core_metadata::store::Record) -> Value {
        let built = core_metadata::resource::resource_with(
            &self.collection,
            &LinkBuilder::new(""),
            |name| self.keeps(name),
            |name| values.get(name).cloned(),
        );
        built.map_or_else(
            |_| json!({"type": self.collection.name(), "id": values.get("id")}),
            |resource| tool_resource(&resource),
        )
    }

    /// `values` as `previous` holds them: [`Self::resource`]'s `attributes` and `references`.
    pub fn previous(&self, values: &core_metadata::store::Record) -> Value {
        let mut resource = self.resource(values);
        if let Value::Object(members) = &mut resource {
            members.remove("type");
            members.remove("id");
            members.entry("attributes").or_insert_with(|| json!({}));
        }
        resource
    }
}

/// How `identity` reads records of `collection` (kn-dev spec p3/07 C6), in `tx`: the fields its
/// read scope admits, never a server-only one; `None` when it cannot read the collection, or flows
/// may not (spec p3/06 C12), so a run's `$.record` is the record's type and id only. Record-level
/// access is not checked: the writer just changed the record, and a run-as user is the flow
/// author's choice (D5).
///
/// # Errors
/// The gate's answer: authorization not converged (`503`), or a database error.
pub async fn tool_projection<G: Gate>(
    state: &RecordsState<G>,
    identity: &G::Identity,
    tx: &mut TenantTx<'_>,
    collection: &Collection,
) -> Result<Option<ToolProjection>, ApiError> {
    if !collection.spec.flow_access.reads() {
        return Ok(None);
    }
    reader_projection(state, identity, tx, collection).await
}

/// How `identity`, a module install's principal, reads records of `collection` (kn-dev spec p4/05
/// C12): [`tool_projection`]'s fields and the read scope's rows, whatever the collection's flow
/// access, since a module reads records through the API as its principal. `None` when it cannot
/// read the collection.
///
/// # Errors
/// The gate's answer: authorization not converged (`503`), or a database error.
pub async fn reader_projection<G: Gate>(
    state: &RecordsState<G>,
    identity: &G::Identity,
    tx: &mut TenantTx<'_>,
    collection: &Collection,
) -> Result<Option<ToolProjection>, ApiError> {
    state.gate.ready(identity).await?;
    let caller = state.gate.caller(identity, tx).await?;
    let scope = match state.gate.access(&caller, tx, collection, Operation::Read).await {
        Ok(scope) => scope,
        Err(refused) if refused.status().is_client_error() => return Ok(None),
        Err(error) => return Err(error),
    };
    let readable = collection
        .fields
        .iter()
        .filter(|f| !f.spec.server_only && scope.admits_field(f.name()))
        .map(|f| f.name().to_owned())
        .collect();
    Ok(Some(ToolProjection {
        collection: collection.clone(),
        readable,
        rows: scope.conditions().to_vec(),
    }))
}

/// The fields of `collection` that `identity`, a module install's principal, may write now (kn-dev
/// spec p4/11 → Stage 6b): what a hook's `change` may set, read per call because grants can
/// narrow after consent. `None` when it may not edit the collection at all.
///
/// # Errors
/// The gate's answer: authorization not converged (`503`), or a database error.
pub async fn writer_fields<G: Gate>(
    state: &RecordsState<G>,
    identity: &G::Identity,
    tx: &mut TenantTx<'_>,
    collection: &Collection,
    create: bool,
) -> Result<Option<std::collections::BTreeSet<String>>, ApiError> {
    state.gate.ready(identity).await?;
    let caller = state.gate.caller(identity, tx).await?;
    let operation = if create { Operation::Create } else { Operation::Update };
    match state.gate.access(&caller, tx, collection, operation).await {
        Ok(_) => {}
        Err(refused) if refused.status().is_client_error() => return Ok(None),
        Err(error) => return Err(error),
    }
    let admissions = match state.gate.admissions(&caller, collection, operation) {
        Ok(admissions) => admissions,
        Err(refused) if refused.status().is_client_error() => return Ok(None),
        Err(error) => return Err(error),
    };
    let Some(entry) = admissions.entry(collection.name()) else {
        return Ok(None);
    };
    Ok(Some(
        collection
            .fields
            .iter()
            .filter(|f| !f.spec.server_only && !entry.restricts(f.name()) && !entry.hides(f.name()))
            .map(|f| f.name().to_owned())
            .collect(),
    ))
}

// ---- Seed records (kn-dev spec p2/36 R15–R17) ----------------------------------------------

/// One seed record to insert under its derived id.
#[derive(Clone, Debug)]
pub struct SeedWrite {
    /// The collection.
    pub collection: String,
    /// The derived id (R17).
    pub id: Uuid,
    /// The attributes, references as ids.
    pub body: core_metadata::store::Record,
    /// For a definition set, the config natural key of its field.
    pub definition_field: Option<String>,
}

/// Inserts `records` in one transaction of their own, as the request's caller, through the record
/// engine: the same admission, access stage, pipeline and events as `POST /{collection}` (R15).
/// The config apply has committed and echoed before this runs, so a collection it created
/// resolves. A definition that moved under the attempt, or evidence still converging, runs the
/// whole attempt again until `deadline`. Records go in the given order, references first.
///
/// # Errors
/// The first refusal; nothing of the batch is kept (R16).
pub async fn seed<G: Gate>(
    state: &RecordsState<G>,
    head: &RequestHead,
    records: &[SeedWrite],
    deadline: tokio::time::Instant,
) -> Result<(), ApiError> {
    let Some(first) = records.first() else {
        return Ok(());
    };
    let identity = state.gate.identify(head).await?;
    let mut fresh = Fresh::Registry;
    loop {
        let attempt = seed_attempt(state, &identity, &first.collection, records, fresh).await;
        match attempt {
            Ok(()) => return Ok(()),
            Err(Failure::Stale) if tokio::time::Instant::now() < deadline => {
                fresh = Fresh::Database { lock: true };
            }
            Err(Failure::Api(error))
                if error.status() == StatusCode::SERVICE_UNAVAILABLE && tokio::time::Instant::now() < deadline =>
            {
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
            Err(Failure::Stale) => return Err(ApiError::busy("the collection definition is converging")),
            Err(Failure::Api(error)) => return Err(error),
        }
    }
}

async fn seed_attempt<G: Gate>(
    state: &RecordsState<G>,
    identity: &G::Identity,
    first: &str,
    records: &[SeedWrite],
    fresh: Fresh,
) -> Result<(), Failure> {
    let scope = state.gate.scope(identity);
    let (mut tx, prepared) = state
        .gate
        .begin_write(&state.db, identity, scope, first, None, Operation::Create)
        .await?;
    state.gate.lock_caller(identity, &mut tx).await?;
    let caller = state.gate.caller(identity, &mut tx).await?;
    let actor = state.gate.actor(&caller).ok_or_else(ApiError::unauthorized)?;
    let evidence = prepared.or_else(|| state.gate.authorization(identity, &caller));
    if evidence.is_none() && state.gate.authorization_converging(&caller) {
        return Err(ApiError::busy("authorization snapshot unavailable").into());
    }
    let engine = state.engine.with_user_authorization(evidence);
    let mut pending = Vec::new();
    let mut stamps = Vec::new();
    let written_collections: Vec<String> = records.iter().map(|record| record.collection.clone()).collect();
    let mut publish = Vec::new();
    for record in records {
        let (resolved, _) = admit_collection(
            &*state.gate,
            &state.engine,
            &mut tx,
            &caller,
            &record.collection,
            fresh,
            Operation::Create,
            Borrow::None,
        )
        .await?;
        let collection = &resolved.collection;
        let admissions = state.gate.admissions(&caller, collection, Operation::Create)?;
        stamps.push(admissions.stamp());
        if tx.has_security_metadata_guard() {
            state.gate.fence(&mut tx, admissions.stamp()).await?;
        }
        let lookups = CallerReader {
            gate: &*state.gate,
            engine: &state.engine,
            caller: &caller,
        };
        let request = Request::caller(&actor, &admissions, None, None).with_lookups(&lookups);
        let mut body = record.body.clone();
        if let Some(natural_key) = &record.definition_field {
            let (owner, field_name) = natural_key.split_once('.').ok_or_else(|| {
                ApiError::new(
                    StatusCode::UNPROCESSABLE_ENTITY,
                    "BUNDLE_INVALID",
                    "A definition field needs a collection and field name",
                )
            })?;
            let owner = engine.resolve(&mut tx, owner, fresh).await?;
            let field = owner
                .collection
                .field(field_name)
                .filter(|field| field.entry.is_defined_values())
                .and_then(|field| field.id)
                .ok_or_else(|| {
                    ApiError::new(
                        StatusCode::UNPROCESSABLE_ENTITY,
                        "BUNDLE_INVALID",
                        format!("{natural_key} is no defined-values field"),
                    )
                })?;
            body.insert("field".to_owned(), serde_json::json!(field));
        }
        if record.collection == core_metadata::defined_sets::SETS
            && let Some(status @ ("published" | "retired")) = body.get("status").and_then(Value::as_str)
        {
            publish.push((record.id, status == "retired"));
            body.insert("status".to_owned(), serde_json::json!("draft"));
        }
        let written = engine
            .create_identified(&mut tx, &request, collection, body, record.id)
            .await?;
        state.engine.check_definition(&mut tx, &resolved).await?;
        pending.extend(written.pending);
    }
    if !publish.is_empty() {
        let (resolved, access) = admit_collection(
            &*state.gate,
            &state.engine,
            &mut tx,
            &caller,
            core_metadata::defined_sets::SETS,
            fresh,
            Operation::Update,
            Borrow::None,
        )
        .await?;
        let collection = &resolved.collection;
        let admissions = state.gate.admissions(&caller, collection, Operation::Update)?;
        stamps.push(admissions.stamp());
        let request = Request::caller(&actor, &admissions, None, None);
        for (id, retire) in publish {
            let wire_id = state.wire_id(collection.name(), id);
            for status in ["published"].into_iter().chain(retire.then_some("retired")) {
                let body = serde_json::Map::from_iter([("status".to_owned(), serde_json::json!(status))]);
                let written = engine
                    .update(&mut tx, &request, collection, &wire_id, body, None, access.conditions())
                    .await?;
                pending.extend(written.pending);
            }
        }
    }
    // Kn-dev spec p5/02 C3, p5/06: the lockout guard, once per transaction that wrote a guarded
    // collection.
    core_metadata::auth_methods::guard_in(&mut tx, written_collections.iter().map(String::as_str))
        .await
        .map_err(ApiError::from)?;
    engine
        .pipeline()
        .check_security_commit(&mut tx)
        .await
        .map_err(ApiError::from)?;
    if !tx.has_security_metadata_guard() {
        for stamp in stamps {
            state.gate.fence(&mut tx, stamp).await?;
        }
    }
    Ok(state.commit(tx, pending).await?)
}

#[cfg(test)]
mod trail_tests {
    use super::*;

    fn params(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
        pairs.iter().map(|(k, v)| ((*k).to_owned(), (*v).to_owned())).collect()
    }

    /// R20: only a list filtered to `targetType` `record` and a `targetId` is a trail; one without
    /// the record's collection or with an id that is no id is refused as unreadable.
    #[test]
    fn a_trail_names_one_record() {
        let id = Uuid::now_v7();
        let mut prefixes = core_model::Prefixes::default();
        prefixes.insert("widgets", "wdg");
        let trail = |params: Vec<(String, String)>| trail_target(&params, &prefixes);
        let found = trail(params(&[
            ("filter[targetType][eq]", "record"),
            ("filter[targetId]", &id.to_string()),
            ("filter[targetName]", "widgets"),
        ]));
        assert_eq!(
            found,
            Some(Trail::Record {
                collection: "widgets".into(),
                id
            })
        );
        let wire = prefixes.wire("widgets", &id.to_string());
        assert_eq!(
            trail(params(&[
                ("filter[targetType]", "record"),
                ("filter[targetId]", &wire),
                ("filter[targetName]", "widgets"),
            ])),
            found
        );
        assert_eq!(
            trail(params(&[
                ("filter[targetType]", "record"),
                ("filter[targetId]", &wire),
                ("filter[targetName]", "others"),
            ])),
            Some(Trail::Unreadable)
        );
        assert_eq!(trail(params(&[("filter[eventType]", "x")])), None);
        assert_eq!(trail(params(&[("filter[targetType]", "record")])), None);
        assert_eq!(
            trail(params(&[
                ("filter[targetType]", "record"),
                ("filter[targetId]", &id.to_string())
            ])),
            Some(Trail::Unreadable)
        );
        assert_eq!(
            trail(params(&[
                ("filter[targetType]", "record"),
                ("filter[targetId]", "nope"),
                ("filter[targetName]", "widgets")
            ])),
            Some(Trail::Unreadable)
        );
    }
}
