//! The write pipeline (spec p1/03 → Write-pipeline contract): the stages every write to a
//! system collection runs, in order. Slice p1/08's engine calls it for API writes; `migrate`
//! and package installs call it as a platform actor. User collections run the same stages minus
//! history and `ConfigChanged` (their `kind` is `data`).
//!
//! 0. Field admission (`Actor::User`, spec p2/24): the access stage's entry for the collection
//!    refuses the whole write on one member it does not admit, before any stage below runs.
//! 1. Read-only (API callers).
//! 2. Server-only attributes dropped (API callers).
//! 3. Tenant column (C22).
//! 4. System-maintained fields (API callers, R6).
//! 5. Identity, audit and immutable fields (R3, R7, C8).
//! 6. Coerce (R13), normalize hooks, then defaults on create (defaults hooks, then field
//!    defaults, R14).
//!    6b. Module before-save hooks (kn-dev spec p4/11): a user collection's bindings
//!    ([`crate::extensions`]), each seeing the record as the earlier ones left it; a `change`
//!    sets fields that stage 7 then validates.
//!    6c. Derived values (kn-dev spec p8/16): every derived field on a create, and on an update
//!    those whose sources the write supplies, on the merged record in dependency order
//!    ([`crate::derive`]); the same writers as 8a. A non-editable derived field the writer sent
//!    is refused with the computed ones (R10).
//! 7. Validate (R8–R16). An error at a field a hook set last is the hook's (`MODULE_FAILED`
//!    `invalid-change`), unless the caller's own fields fail too.
//! 8. Validator hooks (R11, C21), then the module validators (kn-dev spec p4/11), which run only
//!    when stages 7 and 8 found nothing.
//!    8a. Validation rules (spec p2/26): the final merged record against the collection's rules
//!    ([`crate::rules`]); every actor but `Actor::Platform`, and not a cascade's lookup clear.
//!    8a′. Conditional fields (kn-dev spec p8/13): a field whose `applicableWhen` is false or
//!    blank on the merged record must be empty, and a `required` one that applies must be given
//!    ([`crate::conditions`]); the same writers as 8a, after its rules.
//!    8b. Quota (spec p2/06): a `count` quota on the collection refuses a write that would pass
//!    the tenant's limit ([`crate::quota`]); every actor but `Actor::Platform`, except self-signup's
//!    (`PlatformWriter::runs_quota`, kn-dev spec p5/11).
//!    8c. Node quotas (kn-dev spec p9/11 R4): a write that adds under a capped org node is
//!    refused past the node's cap ([`crate::quota::node`]); the same writers as 8b.
//! 9. Stamp (C25, C27): the request's one instant ([`crate::extensions::WriteSession`], kn-dev
//!    spec p4/11 C18), which is also what a guest's clock read.
//! 10. Store; then (10b) effect hooks.
//! 11. History (config kind, C12).
//! 12. Events: `ConfigChanged` (config kind) and the record-change event (every kind), in the
//!     write's transaction (C16).
//!
//! The caller commits with the returned receipts, then echoes them locally (C17).
//!
//! Deletes: read-only · delete guards (`409 CONFIRMATION_REQUIRED` unless confirmed) · module
//! before-delete hooks (kn-dev spec p4/11) · the guards' `prepare` (dependent rows deleted through
//! the pipeline) · delete · delete effects · history · events.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use core_catalogs::Relationship;
use core_events::{ConfigChange, ConfigChanged, emit_config_changed, emit_platform_config_changed};
use core_model::{Collection, Kind, SystemCollectionRegistry, Tenancy};
use core_outbox::{Emitter, Event, RecordChange, RecordWrite, record_key, record_subject};
use core_protection::FieldKeys;
use futures::FutureExt as _;
use futures::future::BoxFuture;
use kn_nats::EventContext;
use kn_outbox::{EventScope, PendingReceipt};
use serde_json::Value;
use uuid::Uuid;

use crate::actor::{Actor, PlatformWriter, UserAuthorization};
use crate::admission::{self, Admissions, CreateScope, Write};
use crate::apply::ApplyContext;
use crate::error::{FieldError, WriteError};
use crate::extensions::{Saved, StageCall, WriteSession};
use crate::graph::NodeId;
use crate::history::{self, ChangeType, NewVersion, RecordAccess};
use crate::hooks::{Access, EffectHook, HookContext, Hooks, RuleWarning};
use crate::input::InputOnly;
use crate::lock::{Editability, RecordLock};
use crate::messages::render;
use crate::personal;
use crate::protection::{self, Protected};
use crate::quota::{self, QuotaRules};
use crate::store::{self, Record, Tx};
use crate::validate::{self, Lookups, Mode};

/// A scoped creator supplied another owner (spec p2/25 R8).
pub const OWNER_MISMATCH: &str = "OWNER_MISMATCH";
/// A scoped caller changed or cleared a `LOOKUP` owner (spec p2/25 R9).
pub const OWNER_IMMUTABLE: &str = "OWNER_IMMUTABLE";

/// The code of an attribute the collection does not have (spec p2/08 C16).
pub const UNKNOWN_ATTRIBUTE: &str = "unknownAttribute";

/// What the pipeline needs to know about the request. Four constructors, one per kind of
/// writer (spec p2/24 → The model): [`Request::caller`] for a record session, with its
/// [`Admissions`]; [`Request::workflow`] for a flow's record tool acting as its run's actor (kn-dev
/// spec p3/06 C5); [`Request::platform`] for a typed platform writer; and
/// [`Request::platform_admin`] for tenant administration, which is not a record session.
#[derive(Clone, Copy, Debug)]
pub struct Request<'a> {
    /// Who writes.
    pub actor: &'a Actor,
    /// The caller's field admission; `None` for every other writer. An `Actor::User` without
    /// one is refused, so a forgotten path fails closed.
    admissions: Option<&'a Admissions>,
    /// The request id (`meta.requestId`), the events' `correlationId`.
    pub correlation_id: Option<&'a str>,
    /// The request's client, for the audit event of this write (spec p2/11); `None` for work with
    /// no request.
    pub client: Option<&'a kn_audit::Client>,
    /// Stage 10c does not run: the cascade recomputes each surviving parent once (spec p2/27).
    in_cascade: bool,
    /// Stage 8a does not run: the platform keeping integrity, not an edit (spec p2/26 C6).
    skips_rules: bool,
    /// A record tool's write (kn-dev spec p3/06 C5, C11): set only by [`Request::workflow`].
    workflow: Option<Workflow<'a>>,
    /// An approval outcome's write (kn-dev spec p3/11 C9, C10): set only by
    /// [`Request::approval_outcome`].
    approval: Option<Approval>,
    /// A bulk record job's row (kn-dev spec p6/09 C19): set only by [`Request::bulk`].
    bulk: Option<Uuid>,
    /// The transition this write fires (kn-dev spec p10/01 R11): the one writer of a bound field.
    /// Set only by [`Request::transitioning`].
    transition: Option<Transitioning<'a>>,
    /// What this request's writes share (kn-dev spec p4/11 C18): one instant, one budget. A write
    /// with none gets its own.
    session: Option<&'a WriteSession>,
    /// What a derivation's lookup may read for this writer (kn-dev spec p8/16 R12, R14): the
    /// record entry's caller. A scoped writer without one fails closed on a lookup.
    lookups: Option<crate::derive::LookupReader<'a>>,
    /// `query.cascade.max-records` for this writer (kn-dev spec p9/03 R29: a master's move takes
    /// its children); `None` is unbounded, for a writer that keeps integrity.
    cascade_max: Option<u64>,
}

/// The transition a write fires (kn-dev spec p10/01 R11, R14): stage 4b admits its lifecycle's
/// bound field, and stage 8a judges its guard.
#[derive(Clone, Copy, Debug)]
pub struct Transitioning<'a> {
    /// The lifecycle's name.
    pub lifecycle: &'a str,
    /// The transition's name.
    pub transition: &'a str,
}

/// What [`Request::approval_outcome`] adds to the `APPROVALS` writer: the request it acts for and
/// the user whose action it is, the attribution its stamp returns.
#[derive(Clone, Copy, Debug)]
struct Approval {
    /// The approval request.
    request: Uuid,
    /// The acting user's tenant.
    tenant: kn_db::TenantId,
    /// The acting user: the submitter, the deciding approver or the recalling user.
    user: Uuid,
    /// The service principal the acting user answered through (kn-dev spec p5/01 C21).
    via: Option<Uuid>,
}

/// What [`Request::workflow`] adds to a caller's write.
#[derive(Clone, Copy, Debug)]
struct Workflow<'a> {
    /// The run that writes.
    run: Uuid,
    /// The collection the task names.
    collection: &'a str,
    /// The attribute names the task writes literally, where its flow's save check saw them.
    literal: &'a std::collections::BTreeSet<String>,
}

impl<'a> Request<'a> {
    /// Whether this request's API caller may not see `field` of `collection`.
    pub fn hides(&self, collection: &str, field: &str) -> bool {
        self.actor.is_api_caller()
            && self
                .admissions
                .and_then(|admissions| admissions.entry(collection))
                .is_some_and(|entry| entry.hides(field))
    }

    /// A caller's write: `actor` admitted by `admissions`. Scan-pinned to the access stage's
    /// callers (`request_caller_is_used_only_by_the_access_stage`).
    pub fn caller(
        actor: &'a Actor,
        admissions: &'a Admissions,
        correlation_id: Option<&'a str>,
        client: Option<&'a kn_audit::Client>,
    ) -> Self {
        Self {
            actor,
            admissions: Some(admissions),
            correlation_id,
            client,
            skips_rules: false,
            lookups: None,
            cascade_max: None,
            session: None,
            in_cascade: false,
            workflow: None,
            approval: None,
            bulk: None,
            transition: None,
        }
    }

    /// A record tool's write in `collection` as the run's `actor`, admitted by `admissions` (kn-dev
    /// spec p3/06 C5, C11): its history source is `WORKFLOW` and it names the run `run`; stage 4
    /// takes a value of a system-maintained field of a user collection, set by the tenant and no
    /// computed kind, whose name is in `literal`: the task's literal attribute names. Every other
    /// stage runs as for the actor. Scan-pinned to the record entry
    /// (`workflow_source_is_set_only_by_its_constructor`).
    pub fn workflow(
        actor: &'a Actor,
        admissions: &'a Admissions,
        correlation_id: Option<&'a str>,
        run: Uuid,
        collection: &'a str,
        literal: &'a std::collections::BTreeSet<String>,
    ) -> Self {
        Self {
            actor,
            admissions: Some(admissions),
            correlation_id,
            client: None,
            skips_rules: false,
            lookups: None,
            cascade_max: None,
            session: None,
            in_cascade: false,
            workflow: Some(Workflow {
                run,
                collection,
                literal,
            }),
            approval: None,
            bulk: None,
            transition: None,
        }
    }

    /// The run that writes, on a record tool's write (kn-dev spec p3/06 C11).
    pub fn flow_run(&self) -> Option<Uuid> {
        self.workflow.map(|workflow| workflow.run)
    }

    /// The same request firing `transition` (kn-dev spec p10/01 R11): the transition engine's
    /// write of the bound field. Scan-pinned to [`crate::lifecycles`].
    #[must_use]
    pub(crate) fn transitioning(mut self, transition: Transitioning<'a>) -> Self {
        self.transition = Some(transition);
        self
    }

    /// The transition this write fires.
    pub fn transition(&self) -> Option<Transitioning<'a>> {
        self.transition
    }

    /// Whether the caller holds `permission` explicitly on `collection` (kn-dev spec p10/01 R16,
    /// p2/47 C3): no shortcut for a broad permission.
    pub fn holds(&self, collection: &str, permission: &str) -> bool {
        self.admissions
            .and_then(|admissions| admissions.entry(collection))
            .is_some_and(|entry| entry.holds(permission))
    }

    /// Whether this write's actor is a record session's, a flow's or a bulk row's, or the approvals
    /// writer: every writer that meets lifecycles (kn-dev spec p10/01 R11).
    pub(crate) fn meets_lifecycles(&self) -> bool {
        !matches!(self.actor, Actor::Platform(writer) if *writer != PlatformWriter::APPROVALS)
    }

    /// A bulk record job's row as the job's owner `actor`, admitted by `admissions` (kn-dev spec
    /// p6/09 C3, C19): every stage runs as for [`Request::caller`]; its history source is `BULK`
    /// and its version and record event name the job `job`. Scan-pinned to the record entry
    /// (`bulk_source_is_set_only_by_its_constructor`).
    pub fn bulk(actor: &'a Actor, admissions: &'a Admissions, correlation_id: Option<&'a str>, job: Uuid) -> Self {
        Self {
            actor,
            admissions: Some(admissions),
            correlation_id,
            client: None,
            skips_rules: false,
            lookups: None,
            cascade_max: None,
            session: None,
            in_cascade: false,
            workflow: None,
            approval: None,
            bulk: Some(job),
            transition: None,
        }
    }

    /// The bulk record job whose row writes (kn-dev spec p6/09 C19).
    pub fn bulk_job(&self) -> Option<Uuid> {
        self.bulk
    }

    /// An approval's write for request `request`, acted by `user` of `tenant` (kn-dev spec p3/11 C9,
    /// C10, C18): the `APPROVALS` writer, with no field admission, no Cedar gate and no owner scope,
    /// and every storage stage, the validation rules included. Its stamp is `user` in `tenant`
    /// alone, its history source `APPROVAL` naming the request; stage 4 takes a system-maintained
    /// field of a user collection that the tenant set and no computed kind writes. Scan-pinned to
    /// core-approvals (`approvals_writer_is_used_only_by_its_owner`).
    ///
    /// `via` is the service principal the acting user answered through, when a delegated request
    /// answered (kn-dev spec p5/01 C21): the answer stays the user's, and history names both.
    pub fn approval_outcome(
        request: Uuid,
        tenant: kn_db::TenantId,
        user: Uuid,
        via: Option<Uuid>,
        correlation_id: Option<&'a str>,
    ) -> Self {
        Self {
            actor: PlatformWriter::APPROVALS.actor(),
            admissions: None,
            correlation_id,
            client: None,
            skips_rules: false,
            lookups: None,
            cascade_max: None,
            session: None,
            in_cascade: false,
            workflow: None,
            approval: Some(Approval {
                request,
                tenant,
                user,
                via,
            }),
            bulk: None,
            transition: None,
        }
    }

    /// The approval request an approval's write acts for (kn-dev spec p3/11 C10).
    pub fn approval_request(&self) -> Option<Uuid> {
        self.approval.map(|approval| approval.request)
    }

    /// The user id stamped into `createdBy`, `updatedBy` and `changed_by`, and the envelope's
    /// `userId`: the actor's ([`Actor::stamp`]), or an approval's acting user when the write's
    /// tenant is that user's (kn-dev spec p3/11 C10). Nobody else is ever stamped.
    pub fn stamp(&self, tenant: kn_db::TenantId) -> Option<Uuid> {
        match self.approval {
            Some(approval) if approval.tenant == tenant => Some(approval.user),
            Some(_) => None,
            None => self.actor.stamp(tenant),
        }
    }

    /// The service principal stamped beside [`Self::stamp`] into `changed_via` and the record
    /// event's `via` (kn-dev spec p5/01 C17): the actor's ([`Actor::stamp_via`]), or the one an
    /// approval's acting user answered through. Only ever beside a stamped user.
    pub fn stamp_via(&self, tenant: kn_db::TenantId) -> Option<Uuid> {
        match self.approval {
            Some(approval) if approval.tenant == tenant => approval.via,
            Some(_) => None,
            None => self.actor.stamp_via(tenant),
        }
    }

    /// Whether stage 4 takes a value of `field`, a system-maintained field of `collection`: a
    /// platform writer that declares it, or a record tool whose task names it literally on a user
    /// collection, where the tenant set it and it is no computed kind: no formula, rollup or
    /// auto-number, whose value only the platform writes (kn-dev spec p3/06 C5).
    fn may_maintain(&self, collection: &Collection, field: &core_model::Field) -> bool {
        if self.actor.may_maintain(collection.name(), field.name()) {
            return true;
        }
        // Kn-dev spec p5/13 C24: the native module writes the fields its collection lists.
        if *self.actor == Actor::Platform(PlatformWriter::NATIVE_MODULE) {
            return native_write_field(collection, field.name());
        }
        // Kn-dev spec p3/11 C9: an approval's field updates, on a user collection.
        let settable = || {
            collection.origin == core_model::Origin::User
                && !field.audit
                && field.companion_of.is_none()
                && !field.entry.is_platform_derived()
                && field.spec.formula.is_none()
                && field.spec.rollup.is_none()
                && field.spec.auto_number.is_none()
        };
        if self.approval.is_some() {
            return settable();
        }
        self.workflow.is_some_and(|workflow| {
            collection.origin == core_model::Origin::User
                && workflow.collection == collection.name()
                && !field.audit
                && field.companion_of.is_none()
                && !field.entry.is_platform_derived()
                && field.spec.formula.is_none()
                && field.spec.rollup.is_none()
                && field.spec.auto_number.is_none()
                && workflow.literal.contains(field.name())
        })
    }

    /// A record version's `change_source`: `WORKFLOW` for a record tool's write, else the actor's
    /// (spec p2/30 C6).
    pub(crate) fn data_change_source(&self) -> history::ChangeSource {
        match (self.workflow, self.approval, self.bulk) {
            (Some(_), _, _) => history::ChangeSource::Workflow,
            (None, Some(_), _) => history::ChangeSource::Approval,
            (None, None, Some(_)) => history::ChangeSource::Bulk,
            (None, None, None) => self.actor.data_change_source(),
        }
    }

    /// A metadata version's `change_source`: `WORKFLOW` for a record tool's write, else the
    /// actor's.
    fn change_source(&self) -> history::ChangeSource {
        match self.workflow {
            Some(_) => history::ChangeSource::Workflow,
            None => self.actor.change_source(),
        }
    }

    /// A typed platform writer's write.
    pub fn platform(
        writer: PlatformWriter,
        correlation_id: Option<&'a str>,
        client: Option<&'a kn_audit::Client>,
    ) -> Self {
        Self {
            actor: writer.actor(),
            admissions: None,
            correlation_id,
            client,
            skips_rules: false,
            lookups: None,
            cascade_max: None,
            session: None,
            in_cascade: false,
            workflow: None,
            approval: None,
            bulk: None,
            transition: None,
        }
    }

    /// Tenant administration, provisioning included: not a record session, so no field admission
    /// applies (Q2); system-maintained fields still bind it (Q3). An `Actor::User` here has no
    /// admission and is refused.
    pub fn platform_admin(
        actor: &'a Actor,
        correlation_id: Option<&'a str>,
        client: Option<&'a kn_audit::Client>,
    ) -> Self {
        Self {
            actor,
            admissions: None,
            correlation_id,
            client,
            skips_rules: false,
            lookups: None,
            cascade_max: None,
            session: None,
            in_cascade: false,
            workflow: None,
            approval: None,
            bulk: None,
            transition: None,
        }
    }

    /// The same request under `admissions`: a cascade's child write.
    #[must_use]
    pub fn under(self, admissions: &'a Admissions) -> Self {
        Self {
            admissions: Some(admissions),
            ..self
        }
    }

    /// The same request for a write that keeps integrity and is no edit: the delete cascade's
    /// lookup clear, which the reference does in an `ON DELETE SET NULL` (spec p2/26 C6).
    #[must_use]
    pub fn keeping_integrity(self) -> Self {
        Self {
            skips_rules: true,
            ..self
        }
    }

    /// The same request for a delete of the cascade: stage 10c does not run, the cascade
    /// recomputes each surviving parent once, after its deletes (spec p2/27).
    #[must_use]
    pub fn in_cascade(self) -> Self {
        Self {
            in_cascade: true,
            ..self
        }
    }

    /// The same request within `session` (kn-dev spec p4/11 C18): every write of one request
    /// shares its instant, its budget and its call count.
    #[must_use]
    pub fn within(self, session: &'a WriteSession) -> Self {
        Self {
            session: Some(session),
            ..self
        }
    }

    /// The request's session, when its entry made one.
    pub fn session(&self) -> Option<&'a WriteSession> {
        self.session
    }

    /// The caller's admissions.
    pub fn admissions(&self) -> Option<&'a Admissions> {
        self.admissions
    }

    /// The same request whose derivations' lookups read as `reader` (kn-dev spec p8/16 R12).
    #[must_use]
    pub fn with_lookups(self, reader: &'a dyn crate::derive::LookupScope) -> Self {
        Self {
            lookups: Some(crate::derive::LookupReader(reader)),
            ..self
        }
    }

    /// The same request with a master's move bounded at `max` records (kn-dev spec p9/03 R29).
    #[must_use]
    pub fn with_cascade_max(self, max: u64) -> Self {
        Self {
            cascade_max: Some(max),
            ..self
        }
    }

    /// The bound on a master's move (R29).
    pub(crate) fn cascade_max(&self) -> Option<u64> {
        self.cascade_max
    }

    /// The same request without the bound: the nested moves of a move already counted.
    pub(crate) fn unbounded(self) -> Self {
        Self {
            cascade_max: None,
            ..self
        }
    }

    /// What a derivation's lookup may read for this writer.
    pub fn lookups(&self) -> Option<crate::derive::LookupReader<'a>> {
        self.lookups
    }

    /// Whether stage 8a, and with it stage 6c, skip this write (spec p2/26 C6).
    pub(crate) fn skips_rules(&self) -> bool {
        self.skips_rules
    }

    /// A test's write by any actor, its admissions open.
    #[cfg(any(test, feature = "testing"))]
    pub fn testing(actor: &'a Actor, correlation_id: Option<&'a str>, client: Option<&'a kn_audit::Client>) -> Self {
        static OPEN: std::sync::LazyLock<Admissions> = std::sync::LazyLock::new(Admissions::testing_open);
        Self {
            actor,
            admissions: Some(&OPEN),
            correlation_id,
            client,
            skips_rules: false,
            lookups: None,
            cascade_max: None,
            session: None,
            in_cascade: false,
            workflow: None,
            approval: None,
            bulk: None,
            transition: None,
        }
    }
}

/// Evidence minted only after this pipeline creates the exact tenant record. It cannot be
/// deserialized, publicly constructed or transferred to another physical transaction.
/// ```compile_fail
/// use core_metadata::pipeline::CreationIdentity;
/// let forged = CreationIdentity {};
/// ```
/// ```compile_fail
/// use core_metadata::pipeline::CreationIdentity;
/// fn serialize_evidence(value: &CreationIdentity) { let _ = serde_json::to_value(value); }
/// ```
#[derive(Debug)]
pub struct CreationIdentity {
    tenant: kn_db::TenantId,
    transaction: kn_db::TxId,
    collection: String,
    id: Uuid,
}
impl CreationIdentity {
    /// Test exact source identity without exposing an authority/grantee bag.
    pub fn identifies(&self, tenant: kn_db::TenantId, transaction: kn_db::TxId, collection: &str, id: Uuid) -> bool {
        self.tenant == tenant && self.transaction == transaction && self.collection == collection && self.id == id
    }
}

/// The outcome of a write.
#[derive(Debug)]
pub struct Written {
    creation: Option<CreationIdentity>,
    /// The stored record; the record as it was, for a delete.
    pub record: Record,
    /// The metadata version the write added.
    pub version: Option<i64>,
    /// The events enqueued; commit with them (`Outbox::commit`), then echo the receipts.
    pub pending: Vec<PendingReceipt>,
    /// Whether a tracked attribute changed (always on create and delete).
    pub changed: bool,
    /// The `WARNING` rules that were true (spec p2/26 C1).
    pub warnings: Vec<RuleWarning>,
}

impl Written {
    /// Actual source-generated identity, present only on a tenant record creation.
    pub fn creation_identity(&self) -> Option<&CreationIdentity> {
        self.creation.as_ref()
    }
}

/// The write pipeline, shared by every write path.
#[derive(Clone)]
pub struct Pipeline {
    registry: Arc<SystemCollectionRegistry>,
    hooks: Arc<Hooks>,
    emitter: Emitter,
    quota: Option<Arc<dyn QuotaRules>>,
    user_authorization: Option<Arc<dyn UserAuthorization>>,
    personal_owner: Option<Uuid>,
    field_keys: Option<Arc<FieldKeys>>,
    apply: Option<Arc<ApplyContext>>,
    input_only: Option<Arc<InputOnly>>,
    record_lock: Option<Arc<dyn RecordLock>>,
    judged_cycles: Option<Arc<BTreeSet<NodeId>>>,
    group_checks: crate::group_check::GroupChecks,
    host: Option<Arc<dyn crate::lookups::HostSource>>,
    settings: Option<kn_settings::Settings>,
}

impl std::fmt::Debug for Pipeline {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Pipeline")
            .field("hooks", &self.hooks.bindings())
            .finish_non_exhaustive()
    }
}

/// The `updatedAt` of an update (spec p1/08 C6; kn-dev spec p4/11 C18): the later of `now`, the
/// request's instant, and the stored value plus one microsecond, so two updates never share an
/// `ETag` and `updatedAt` still moves forward.
pub(crate) fn next_updated_at(stored: Option<&Value>, now: jiff::Timestamp) -> Value {
    let after = stored
        .and_then(Value::as_str)
        .and_then(|s| s.parse::<jiff::Timestamp>().ok())
        .and_then(|t| t.checked_add(jiff::SignedDuration::from_micros(1)).ok());
    match after {
        Some(after) if after > now => Value::String(after.to_string()),
        _ => Value::String(now.to_string()),
    }
}

/// A check of the locked stored record before any stage reads the body (spec p1/08 R30, Q8):
/// the `If-Match` of an update or delete. Its error answers.
pub type Precondition<'a> = &'a (dyn Fn(&Record) -> Result<(), WriteError> + Send + Sync);

/// The precondition that admits every record.
fn always(_: &Record) -> Result<(), WriteError> {
    Ok(())
}

fn is_blank(value: &Value) -> bool {
    match value {
        Value::Null => true,
        Value::String(s) => s.trim().is_empty(),
        _ => false,
    }
}

fn parse_id(record: &Record) -> Result<Uuid, WriteError> {
    record
        .get("id")
        .and_then(Value::as_str)
        .and_then(|s| Uuid::parse_str(s).ok())
        .ok_or_else(|| WriteError::Internal("a stored record without an id".into()))
}

/// The reference and unique checks against the write's transaction.
struct DbLookups<'x, 'a, 'db> {
    tx: &'x mut Tx<'a, 'db>,
    registry: &'x SystemCollectionRegistry,
    /// The record's org node after the write (kn-dev spec p9/03 R31).
    node: Option<Uuid>,
}

impl Lookups for DbLookups<'_, '_, '_> {
    fn unique_taken<'a>(
        &'a mut self,
        collection: &'a Collection,
        field: &'a core_model::Field,
        value: &'a Value,
        except: Option<Uuid>,
    ) -> BoxFuture<'a, Result<bool, sqlx::Error>> {
        async move {
            store::unique_taken(self.tx, collection, field, value, except, self.node)
                .await
                .map_err(to_sqlx)
        }
        .boxed()
    }

    fn reference_exists<'a>(
        &'a mut self,
        target: &'a str,
        id: Uuid,
    ) -> BoxFuture<'a, Result<Option<bool>, sqlx::Error>> {
        async move {
            if let Some(collection) = self.registry.get(target) {
                if id.is_nil() {
                    return Ok(Some(false));
                }
                return store::exists(self.tx, collection, id).await.map(Some).map_err(to_sqlx);
            }
            // A user collection of the write's tenant (spec p1/08): its definition, read in the
            // write's transaction, names its table.
            let Tx::Tenant(tenant_tx) = &mut *self.tx else {
                return Ok(None);
            };
            let Some(user) = core_storage::definition::load_by_name(tenant_tx, target, false)
                .await
                .map_err(|e| sqlx::Error::Protocol(e.to_string()))?
                .filter(|c| c.active)
            else {
                return Ok(None);
            };
            if id.is_nil() {
                return Ok(Some(false));
            }
            let collection = user
                .resolve(self.registry)
                .map_err(|problems| sqlx::Error::Protocol(problems.join("; ")))?;
            store::exists(self.tx, &collection, id).await.map(Some).map_err(to_sqlx)
        }
        .boxed()
    }
}

/// A direct caller that skipped the split fails closed (spec p2/21 Annex B, step 1). The message
/// names no field: this is a defect, and its body held a value.
fn refuse_protected(collection: &Collection, body: &Record) -> Result<(), WriteError> {
    if protection::named_in(collection, body) {
        return Err(WriteError::Internal(format!(
            "a write of {} names a protected field in its body",
            collection.name()
        )));
    }
    Ok(())
}

fn to_sqlx(error: WriteError) -> sqlx::Error {
    match error {
        WriteError::Database(e) => e,
        other => sqlx::Error::Protocol(other.to_string()),
    }
}

impl Pipeline {
    /// A pipeline over the system collections of `registry`, with `hooks`, enqueueing events
    /// through `emitter`.
    pub fn new(registry: Arc<SystemCollectionRegistry>, hooks: Arc<Hooks>, emitter: Emitter) -> Self {
        Self {
            registry,
            hooks,
            emitter,
            quota: None,
            user_authorization: None,
            personal_owner: None,
            field_keys: None,
            apply: None,
            input_only: None,
            record_lock: None,
            judged_cycles: None,
            group_checks: crate::group_check::GroupChecks::default(),
            host: None,
            settings: None,
        }
    }

    /// The source of the reference data a tenant's formulas read (kn-dev spec p10/05 R2, R26);
    /// wired once, in `main()`. None by default: a pipeline without one refuses `LOOKUP` and `DECIDE`.
    #[must_use]
    pub fn with_host_source(mut self, source: Arc<dyn crate::lookups::HostSource>) -> Self {
        self.host = Some(source);
        self
    }

    /// The wired source of the formulas' reference data, for the flow tool `lookup.evaluate`.
    pub fn host_source(&self) -> Option<Arc<dyn crate::lookups::HostSource>> {
        self.host.clone()
    }

    /// The reference data of `tenant`'s formulas, when a source is wired.
    pub async fn host_data(&self, tenant: kn_db::TenantId) -> Option<crate::lookups::HostData> {
        match &self.host {
            Some(source) => Some(source.data(tenant).await),
            None => None,
