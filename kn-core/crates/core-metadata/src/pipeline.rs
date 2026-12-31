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

use crate::store::on_conn;
use core_catalogs::Relationship;
use core_events::{ConfigChange, ConfigChanged, emit_config_changed, emit_platform_config_changed};
use core_model::{Collection, Kind, Origin, SystemCollectionRegistry, Tenancy};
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
    /// A calculation run's result row (kn-dev spec p10/06 R10, R22): set only by [`Request::calculation`].
    calculation: Option<Calculation>,
    /// The one write that changes the owner of a `sharing` row (kn-dev spec p11/02 R14): set only
    /// by [`Request::transferring`].
    transfer: bool,
    /// The record and field re-resolved by this revalidation write (kn-dev spec p10/11 R39).
    revalidation: Option<&'a crate::defined_write::Revalidation<'a>>,
    /// Pins read from the version used by `_revert`. Ordinary writes cannot supply these.
    history_pins: Option<HistoryPins<'a>>,
    /// The author and dates of a row the converter imports (kn-dev spec p7/03 R11, R12): set only
    /// by [`Request::import`].
    imported: Option<&'a ImportedAudit>,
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

/// The author and dates an imported row keeps from its source (kn-dev spec p7/03 R11). A user is
/// the mapped id, or null when the source's author was not imported.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ImportedAudit {
    /// `createdBy`.
    pub created_by: Option<Uuid>,
    /// `updatedBy`.
    pub updated_by: Option<Uuid>,
    /// `createdAt`.
    pub created_at: jiff::Timestamp,
    /// `updatedAt`.
    pub updated_at: jiff::Timestamp,
}

impl ImportedAudit {
    /// Puts the four values into a row about to be stored.
    fn stamp(&self, body: &mut Record) {
        let user = |id: Option<Uuid>| id.map_or(Value::Null, |id| Value::String(id.to_string()));
        body.insert("createdAt".into(), Value::String(self.created_at.to_string()));
        body.insert("updatedAt".into(), Value::String(self.updated_at.to_string()));
        body.insert("createdBy".into(), user(self.created_by));
        body.insert("updatedBy".into(), user(self.updated_by));
    }
}

#[derive(Clone, Copy, Debug)]
struct HistoryPins<'a> {
    collection: &'a str,
    record: Uuid,
    fields: &'a BTreeMap<String, String>,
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

#[derive(Clone, Copy, Debug)]
struct Calculation {
    run: Uuid,
    emit_record_event: bool,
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
            calculation: None,
            transfer: false,
            revalidation: None,
            history_pins: None,
            imported: None,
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
            calculation: None,
            transfer: false,
            revalidation: None,
            history_pins: None,
            imported: None,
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
            calculation: None,
            transfer: false,
            revalidation: None,
            history_pins: None,
            imported: None,
            transition: None,
        }
    }

    /// A calculation run's result row as the run's owner `actor`, admitted by `admissions` (kn-dev
    /// spec p10/06 R10, R22): every stage runs as for [`Request::caller`] (the owner's own field
    /// access, validation rules and unique constraints); its history source is `CALCULATION`.
    /// Scan-pinned to core-kn's calculation engine.
    pub fn calculation(
        actor: &'a Actor,
        admissions: &'a Admissions,
        correlation_id: Option<&'a str>,
        run: Uuid,
        emit_record_event: bool,
    ) -> Self {
        let mut request = Self::caller(actor, admissions, correlation_id, None);
        request.calculation = Some(Calculation { run, emit_record_event });
        request
    }

    /// The write that changes the owner of a `sharing` row (kn-dev spec p11/02 R14): its caller
    /// has judged who gives what to whom, so the write judge lets it pass and the body may name
    /// the owner. Scan-pinned to kn-core's transfer route.
    pub fn transferring(mut self) -> Self {
        self.transfer = true;
        self
    }

    /// Re-resolve the requested defined-values field and capture its candidate for the job.
    pub fn revalidating(mut self, target: &'a crate::defined_write::Revalidation<'a>) -> Self {
        self.revalidation = Some(target);
        self
    }

    pub(crate) fn history_pin(&self, collection: &str, record: Option<Uuid>, field: &str) -> Option<&str> {
        self.history_pins
            .filter(|pins| pins.collection == collection && Some(pins.record) == record)?
            .fields
            .get(field)
            .map(String::as_str)
    }

    /// The target observed by the defined-values stage.
    pub(crate) fn revalidation(&self) -> Option<&'a crate::defined_write::Revalidation<'a>> {
        self.revalidation
    }

    /// The calculation run whose result row writes (kn-dev spec p10/06 R10).
    pub fn calculation_run(&self) -> Option<Uuid> {
        self.calculation.map(|calculation| calculation.run)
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
            calculation: None,
            transfer: false,
            revalidation: None,
            history_pins: None,
            imported: None,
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
        if self.revalidation.is_some() && self.workflow.is_none() {
            return history::ChangeSource::Revalidation;
        }
        match (self.workflow, self.approval, self.bulk, self.calculation) {
            (Some(_), _, _, _) => history::ChangeSource::Workflow,
            (None, Some(_), _, _) => history::ChangeSource::Approval,
            (None, None, Some(_), _) => history::ChangeSource::Bulk,
            (None, None, None, Some(_)) => history::ChangeSource::Calculation,
            (None, None, None, None) => self.actor.data_change_source(),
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
            calculation: None,
            transfer: false,
            revalidation: None,
            history_pins: None,
            imported: None,
            transition: None,
        }
    }

    /// Import mode (kn-dev spec p7/03 R11, R12, C3): the converter's write of one row into a
    /// suspended tenant. The row keeps `audit`'s author and dates, publishes no `record.*` event
    /// and leaves rollups to the rebuild after the last batch ([`Pipeline::rebuild_rollups`]).
    /// Module bindings and plan limits do not run, as for every write of this writer. Shape, type,
    /// required, unique, reference and placement checks do. The writer is not a parameter: no
    /// other writer can ask for this mode, and core-authz's scan pins its caller.
    pub fn import(audit: &'a ImportedAudit) -> Self {
        Self {
            imported: Some(audit),
            ..Self::platform(PlatformWriter::CONVERTER, None, None)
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
            calculation: None,
            transfer: false,
            revalidation: None,
            history_pins: None,
            imported: None,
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
            calculation: None,
            transfer: false,
            revalidation: None,
            history_pins: None,
            imported: None,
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

/// What a seal check guards: a delete, and whether the write is an erasure (kn-dev spec p10/08).
#[derive(Clone, Copy)]
struct SealMode<'a> {
    delete: bool,
    erasure: bool,
    /// The override permissions an erasure's confirmer held (kn-dev spec p10/08 R43).
    overrides: Option<&'a BTreeSet<String>>,
}

impl SealMode<'_> {
    const WRITE: Self = Self {
        delete: false,
        erasure: false,
        overrides: None,
    };
    const DELETE: Self = Self {
        delete: true,
        erasure: false,
        overrides: None,
    };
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
/// Canonical digest of the complete pristine media row, including all stored audit fields.
pub fn public_media_record_digest(record: &Record) -> [u8; 32] {
    use sha2::Digest as _;
    let mut value = serde_json::Value::Object(record.clone());
    value.sort_all_objects();
    sha2::Sha256::digest(value.to_string().as_bytes()).into()
}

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
        }
    }

    /// The group checks every write runs once before its commit (kn-dev spec p10/02 R22); wired
    /// once, in `main()`. None by default.
    #[must_use]
    pub fn with_group_checks(mut self, checks: crate::group_check::GroupChecks) -> Self {
        self.group_checks = checks;
        self
    }

    /// The settings stage 9 reads for a number series: its `assignWhen` formula limits and the cap
    /// on its scope values (kn-dev spec p10/04 R26, R30); wired once, in `main()`.
    #[must_use]
    pub fn with_settings(mut self, settings: kn_settings::Settings) -> Self {
        self.settings = Some(settings);
        self
    }

    /// The settings wired to this pipeline, when any.
    pub fn settings(&self) -> Option<&kn_settings::Settings> {
        self.settings.as_ref()
    }

    /// The registered group checks.
    pub fn group_checks(&self) -> &crate::group_check::GroupChecks {
        &self.group_checks
    }

    /// Checks every update and delete of a user collection's record against `lock` (kn-dev spec
    /// p3/11 C11); wired once, in `main()`.
    #[must_use]
    pub fn with_record_lock(mut self, lock: Arc<dyn RecordLock>) -> Self {
        self.record_lock = Some(lock);
        self
    }

    /// The record lock (kn-dev spec p3/11 C11), run while the write holds the row lock of record
    /// `id`: `409 RECORD_LOCKED` when it has a pending approval request, for every actor but a
    /// platform writer, unless the request is `ADMIN_ONLY` and the caller's profile is owner-exempt
    /// for this action. Whether the record is locked, for a delete's cancel.
    async fn lock_check(
        &self,
        tx: &mut Tx<'_, '_>,
        request: &Request<'_>,
        collection: &Collection,
        id: Uuid,
        access: Access,
    ) -> Result<bool, WriteError> {
        let Some(lock) = &self.record_lock else {
            return Ok(false);
        };
        if collection.origin != core_model::Origin::User {
            return Ok(false);
        }
        let Some(editability) = lock.probe(tx, collection.name(), id).await? else {
            return Ok(false);
        };
        if matches!(request.actor, Actor::Platform(_)) {
            return Ok(true);
        }
        let exempt = request
            .admissions
            .and_then(|admissions| admissions.entry(collection.name()))
            .is_some_and(|entry| match access {
                Access::Delete => entry.owner().delete_exempt,
                _ => entry.owner().edit_exempt,
            });
        if editability == Editability::AdminOnly && exempt {
            return Ok(true);
        }
        Err(crate::lock::locked())
    }

    /// Kn-dev spec p9/06 R27: a move of record `id` while it has a pending approval request is
    /// `409 RECORD_LOCKED` for every writer. The platform writers' pass and the `ADMIN_ONLY`
    /// exemption of [`Self::lock_check`] cover field updates, never a move, so the request's node
    /// and its record's stay equal.
    async fn move_lock(&self, tx: &mut Tx<'_, '_>, collection: &Collection, id: Uuid) -> Result<(), WriteError> {
        let Some(lock) = &self.record_lock else {
            return Ok(());
        };
        if collection.origin != core_model::Origin::User {
            return Ok(());
        }
        match lock.probe(tx, collection.name(), id).await? {
            Some(_) => Err(crate::lock::locked()),
            None => Ok(()),
        }
    }

    /// Seals protected fields with `keys` (spec p2/21 Annex A); wired once, in `main()`.
    #[must_use]
    pub fn with_field_keys(mut self, keys: Arc<FieldKeys>) -> Self {
        self.field_keys = Some(keys);
        self
    }

    /// The ring, which the read projection opens with.
    pub fn field_keys(&self) -> Option<&Arc<FieldKeys>> {
        self.field_keys.as_ref()
    }

    /// A request-local clone carrying immutable verified user evidence. The shared pipeline
    /// remains unchanged; nested hooks inherit this same clone through HookContext.pipeline.
    /// This never changes Actor::User into a trusted pipeline actor or skips ordinary guards.
    #[must_use]
    pub fn with_user_authorization(&self, evidence: Option<Arc<dyn UserAuthorization>>) -> Self {
        Self {
            user_authorization: evidence,
            ..self.clone()
        }
    }

    /// An apply's clone (spec p2/31 R34): every write it runs, nested ones included, is that
    /// apply's. Set only by the coordinator, never from a request.
    #[must_use]
    pub fn with_apply(&self, apply: Arc<ApplyContext>) -> Self {
        Self {
            apply: Some(apply),
            ..self.clone()
        }
    }

    /// The apply this clone runs, if any.
    pub fn apply(&self) -> Option<&ApplyContext> {
        self.apply.as_deref()
    }

    /// A request-local clone carrying the input-only values the route took out of the body
    /// (spec p3/05 C3). Set only by the record route, for the one write it runs.
    #[must_use]
    pub fn with_input_only(&self, input: Arc<InputOnly>) -> Self {
        Self {
            input_only: Some(input),
            ..self.clone()
        }
    }

    /// A batch's clone: the reset engine judged guard G5 (no cycle of required references)
    /// once, against the graph its whole batch leaves, for the items `nodes` (spec p2/41 R21:
    /// one admin-ui reset writes every deleted setup row in one transaction). A write of one of
    /// them skips the guard's own G5, which reads every config item of the tenant; every other
    /// stage and guard runs. Set only by [`crate::reset`], never from a request.
    #[must_use]
    pub(crate) fn with_judged_cycles(&self, nodes: Arc<BTreeSet<NodeId>>) -> Self {
        Self {
            judged_cycles: Some(nodes),
            ..self.clone()
        }
    }

    /// Whether this clone's batch judged G5 for `node` ([`Pipeline::with_judged_cycles`]).
    pub(crate) fn judged_cycles(&self, node: &NodeId) -> bool {
        self.judged_cycles.as_ref().is_some_and(|nodes| nodes.contains(node))
    }

    /// The input-only values of this write of `collection`, if the route sent any. A nested
    /// write of another collection sees none.
    pub fn input_only(&self, collection: &str) -> Option<&InputOnly> {
        self.input_only
            .as_deref()
            .filter(|input| input.collection() == collection)
    }

    /// The writer's locks, unless an apply holds them: the coordinator took the whole footprint
    /// in the universal order before its first write (spec p2/31 → Hazards).
    async fn fence(&self, tx: &mut Tx<'_, '_>, collection: &Collection) -> Result<(), WriteError> {
        if self.apply.is_some() {
            return Ok(());
        }
        tx.security_fence(collection).await
    }

    fn check_security_footprint(&self, collection: &Collection, id: Option<Uuid>) -> Result<(), WriteError> {
        if (core_events::authz::compiler_input(collection.name())
            || matches!(collection.name(), "users" | "tenants" | "profile-field-permissions"))
            && self
                .user_authorization
                .as_ref()
                .is_some_and(|e| !e.permits_security_write(collection.name(), id))
        {
            return Err(WriteError::Internal(
                "security write expanded its prepared footprint".into(),
            ));
        }
        Ok(())
    }
    /// Validate the whole prospective security state before the owner commits this request.
    pub async fn check_security_commit(&self, tx: &mut kn_db::TenantTx<'_>) -> Result<(), WriteError> {
        if let Some(evidence) = &self.user_authorization {
            evidence.check_security_commit(tx).await?;
        }
        Ok(())
    }

    /// The same pipeline writing `owner`'s personal rows (spec p2/22 P2). The route that makes it
    /// has checked the caller is `owner`: the row is theirs, so no collection permission applies,
    /// and the server sets the owner. Without it a pipeline reaches shared rows only.
    #[must_use]
    pub fn for_owner(&self, owner: Uuid) -> Self {
        Self {
            personal_owner: Some(owner),
            ..self.clone()
        }
    }

    /// The owner of [`Pipeline::for_owner`].
    pub fn personal_owner(&self) -> Option<Uuid> {
        self.personal_owner
    }

    /// The same pipeline with stage 8b reading its quotas and limits from `rules` (spec p2/06).
    #[must_use]
    pub fn with_quota(mut self, rules: Arc<dyn QuotaRules>) -> Self {
        self.quota = Some(rules);
        self
    }

    /// The seal admission (kn-dev spec p2/47 R5, R13): the stored record `before`, loaded under its
    /// row lock, against the active seal rules of `collection`, for an update with `body` or a
    /// delete. Every writer is bound but a platform writer other than the approvals writer (R7):
    /// platform infrastructure loads and repairs records whatever a tenant's rules say. The
    /// receipts of a used override's audit event.
    #[allow(clippy::too_many_arguments)]
    async fn seal(
        &self,
        tx: &mut Tx<'_, '_>,
        request: &Request<'_>,
        collection: &Collection,
        before: &Record,
        body: Option<&Record>,
        mode: SealMode<'_>,
    ) -> Result<Vec<PendingReceipt>, WriteError> {
        let SealMode {
            delete,
            erasure,
            overrides,
        } = mode;
        let platform =
            !erasure && matches!(request.actor, Actor::Platform(writer) if *writer != PlatformWriter::APPROVALS);
        if collection.seals.is_empty() || platform {
            return Ok(Vec::new());
        }
        let mut receipts = Vec::new();
        for (_, hook) in self.hooks.every_seal() {
            let context = self.context(collection, request);
            receipts.extend(
                hook.check(
                    context,
                    tx,
                    crate::hooks::SealedWrite {
                        before,
                        body,
                        delete,
                        erasure,
                        overrides,
                    },
                )
                .await?,
            );
        }
        Ok(receipts)
    }

    /// The legal hold admission (kn-dev spec p10/08 R31, R32): a held record is not deleted, and is
    /// not updated while its hold freezes updates, but by a caller holding `MANAGE_LEGAL_HOLDS`.
    /// A platform writer is exempt (R31), as it is from a seal; so is an erasure, which checks the
    /// hold itself and reports `held`. One probe of the `legal_hold` rows, no cache.
    async fn hold(
        &self,
        tx: &mut Tx<'_, '_>,
        request: &Request<'_>,
        collection: &Collection,
        before: &Record,
        delete: bool,
    ) -> Result<(), WriteError> {
        if collection.origin != Origin::User || matches!(request.actor, Actor::Platform(_)) {
            return Ok(());
        }
        let Some(settings) = self.settings.as_ref() else {
            return Ok(());
        };
        let Some(hold) = crate::erasure::matching(tx, collection, before, settings).await? else {
            return Ok(());
        };
        if delete || (hold.freeze && !request.holds(collection.name(), crate::erasure::MANAGE_LEGAL_HOLDS)) {
            return Err(WriteError::record_on_hold(&hold.name));
        }
        Ok(())
    }

    /// The guard of the transition `request` fires (kn-dev spec p10/01 R5, R16): judged on the
    /// merged record, once, with the stored one as the prior value.
    async fn guard(
        &self,
        tx: &Tx<'_, '_>,
        request: &Request<'_>,
        collection: &Collection,
        before: &Record,
        body: &Record,
    ) -> Result<(), WriteError> {
        let Some(fired) = request.transition() else {
            return Ok(());
        };
        let mut after = before.clone();
        after.extend(body.iter().map(|(k, v)| (k.clone(), v.clone())));
        for (_, hook) in self.hooks.every_lifecycle() {
            let context = self.context(collection, request);
            let write = crate::hooks::GuardedWrite {
                lifecycle: fired.lifecycle,
                transition: fired.transition,
                before,
                after: &after,
            };
            hook.check(context, tx.tenant(), write).await?;
        }
        Ok(())
    }

    /// The guards of `collection`'s lifecycles on the stored `record` (kn-dev spec p10/01 R19).
    pub async fn guards(
        &self,
        collection: &Collection,
        tenant: Option<kn_db::TenantId>,
        record: &Record,
    ) -> Result<BTreeMap<(String, String), bool>, WriteError> {
        let mut all = BTreeMap::new();
        for (_, hook) in self.hooks.every_lifecycle() {
            all.extend(hook.guards(collection, tenant, record).await?);
        }
        Ok(all)
    }

    /// Stage 8a (spec p2/26): the rules of `collection` over the final merged record. A warning
    /// names a field only if the caller may see it.
    async fn rules(
        &self,
        tx: &mut Tx<'_, '_>,
        request: &Request<'_>,
        collection: &Collection,
        before: Option<&Record>,
        body: &Record,
    ) -> Result<Vec<RuleWarning>, WriteError> {
        // Kn-dev spec p3/11 C9: the approvals writer's field updates are edits; the rules judge them.
        let platform = matches!(request.actor, Actor::Platform(writer) if *writer != PlatformWriter::APPROVALS);
        if collection.rules.is_empty() || request.skips_rules || platform {
            return Ok(Vec::new());
        }
        let mut after = before.cloned().unwrap_or_default();
        after.extend(body.iter().map(|(k, v)| (k.clone(), v.clone())));
        let mut warnings = Vec::new();
        for (_, hook) in self.hooks.every_rules() {
            let context = self.context(collection, request);
            warnings.extend(hook.check(context, tx, before.is_none(), before, &after).await?);
        }
        for warning in &mut warnings {
            if warning
                .field
                .as_ref()
                .is_some_and(|f| request.hides(collection.name(), f))
            {
                warning.field = None;
            }
        }
        Ok(warnings)
    }

    /// Stage 8a′ (kn-dev spec p8/13): the conditional fields of `collection` on the record about
    /// to be stored. The writers stage 8a skips skip it too (R14). An encrypted field's blankness
    /// is its supplied value's, else its stored column's null-ness: no value is opened (R12).
    #[allow(clippy::too_many_arguments)]
    async fn applicability(
        &self,
        tx: &mut Tx<'_, '_>,
        request: &Request<'_>,
        collection: &Collection,
        id: Option<Uuid>,
        before: Option<&Record>,
        body: &Record,
        protected: &Protected,
        defaulted: &BTreeSet<String>,
    ) -> Result<BTreeSet<String>, WriteError> {
        let platform = matches!(request.actor, Actor::Platform(writer) if *writer != PlatformWriter::APPROVALS);
        if request.skips_rules || platform || !collection.fields.iter().any(|f| f.applicable_when.is_some()) {
            return Ok(BTreeSet::new());
        }
        let sealed: Vec<&core_model::Field> = collection
            .fields
            .iter()
            .filter(|f| f.applicable_when.is_some() && f.spec.encrypted)
            .collect();
        let supplied: BTreeSet<String> = protected.names().cloned().collect();
        let valued: BTreeSet<&String> = protected.valued().collect();
        let mut filled = match id {
            Some(id) if !sealed.is_empty() && before.is_some() => {
                let unsent: Vec<&core_model::Field> = sealed
                    .iter()
                    .copied()
                    .filter(|f| !supplied.contains(f.name()))
                    .collect();
                store::filled(tx, collection, id, &unsent).await?
            }
            _ => BTreeMap::new(),
        };
        for field in &sealed {
            if supplied.contains(field.name()) {
                filled.insert(field.name().to_owned(), valued.contains(&field.name().to_owned()));
            }
        }
        let mut dropped = BTreeSet::new();
        for (_, hook) in self.hooks.every_applicability() {
            let context = self.context(collection, request);
            let write = crate::hooks::Applicability {
                before,
                body,
                protected: &supplied,
                filled: &filled,
                defaulted,
            };
            dropped.extend(hook.check(context, tx.tenant(), write).await?);
        }
        Ok(dropped)
    }

    /// The module-binding runtime and its stage call (kn-dev spec p4/11), when this write runs
    /// bindings: a user collection that has some, a writer [`crate::extensions::runs_bindings`]
    /// admits, and no cascade's lookup clear or configuration apply.
    fn stage<'a>(
        &'a self,
        request: &'a Request<'a>,
        collection: &'a Collection,
        session: &'a WriteSession,
    ) -> Option<(&'a dyn crate::extensions::Extensions, StageCall<'a>)> {
        if collection.extensions.is_empty() || request.skips_rules || self.apply.is_some() {
            return None;
        }
        let runtime = self.hooks.extensions()?;
        let source = request.data_change_source();
        if !crate::extensions::runs_bindings(request.actor, source) {
            return None;
        }
        Some((
            runtime.as_ref(),
            StageCall {
                request,
                collection,
                session,
                source,
                pipeline: self,
            },
        ))
    }

    /// Stage 10c (spec p2/27): the rollups watching `collection`, which no path can forget.
    async fn rollups(
        &self,
        tx: &mut Tx<'_, '_>,
        request: &Request<'_>,
        collection: &Collection,
        before: Option<&Record>,
        after: Option<&Record>,
    ) -> Result<Vec<PendingReceipt>, WriteError> {
        if request.in_cascade || request.imported.is_some() || collection.rollups.is_empty() {
            return Ok(Vec::new());
        }
        let mut parents = crate::rollups::parents_of(collection, before, after);
        // Kn-dev spec p10/04 R12: a posting group's entries leave their parents to its last one,
        // which recomputes each once.
        if let (Some(session), Some(stamp)) = (request.session, request.session.and_then(WriteSession::ledger_stamp)) {
            if !stamp.last {
                session.defer_rollups(parents);
                return Ok(Vec::new());
            }
            parents.extend(session.take_deferred_rollups());
        }
        self.maintain_rollups(tx, request, collection, parents).await
    }

    /// Stage 8b (spec p2/06 → Enforcement: the quota stage): every actor but a platform writer,
    /// except one whose purpose [`PlatformWriter::runs_quota`].
    async fn quota(
        &self,
        tx: &mut Tx<'_, '_>,
        request: &Request<'_>,
        collection: &Collection,
        before: Option<&Record>,
        body: &Record,
    ) -> Result<(), WriteError> {
        if matches!(request.actor, Actor::Platform(writer) if !writer.runs_quota()) {
            return Ok(());
        }
        let mut after = before.cloned().unwrap_or_default();
        after.extend(body.iter().map(|(k, v)| (k.clone(), v.clone())));
        if let Some(rules) = &self.quota {
            quota::check(rules.as_ref(), tx, collection, before, &after).await?;
        }
        // Kn-dev spec p4/13 C6: member quotas count too, after spec p2/06's quotas, so a write
        // takes its locks in one order (quotas by key, then member quotas by name).
        quota::member::check(tx, request.actor, collection, before, &after).await?;
        // Kn-dev spec p9/11 R4: stage 8c, node quotas, after the member quotas' locks.
        quota::node::check(tx, request.actor, collection, before, &after).await
    }

    /// The system collections.
    pub fn registry(&self) -> &SystemCollectionRegistry {
        &self.registry
    }

    /// The wire id (kn-dev spec p10/09 R14) of the stored id `id` of the system collection or
    /// register resource `collection`.
    pub fn wire_id(&self, collection: &str, id: impl std::fmt::Display) -> String {
        self.registry.prefixes().wire(collection, &id.to_string())
    }

    /// A hand-built resource object with its ids as wire ids (see [`core_model::Prefixes::wire_resource`]).
    pub fn wire_resource(&self, resource: &mut serde_json::Value, attributes: &[(&str, &str)]) {
        self.registry.prefixes().wire_resource(resource, attributes);
    }

    /// The stored UUID of a request's wire id of the system collection or register resource
    /// `collection` (R21): `None` for a malformed, wrong-prefix or bare id, which the caller answers
    /// as an unknown record.
    pub fn stored_id(&self, collection: &str, text: &str) -> Option<Uuid> {
        self.registry.prefixes().stored(collection, text).ok()
    }

    /// The system collections, shared.
    pub fn registry_arc(&self) -> Arc<SystemCollectionRegistry> {
        self.registry.clone()
    }

    /// The bound hooks.
    pub fn hooks(&self) -> &Hooks {
        &self.hooks
    }

    /// The emitter (its outbox commits the write).
    pub fn emitter(&self) -> &Emitter {
        &self.emitter
    }

    /// The request's verified evidence, on a request-local clone.
    pub fn user_evidence(&self) -> Option<&dyn UserAuthorization> {
        self.user_authorization.as_deref()
    }

    /// The pre-lock hooks of `collection` for the row `id` (spec p2/32 §9.5), before the row's
    /// own lock.
    async fn pre_lock(
        &self,
        tx: &mut Tx<'_, '_>,
        request: &Request<'_>,
        collection: &Collection,
        id: Uuid,
    ) -> Result<Vec<crate::hooks::PreLocked>, WriteError> {
        let mut checks = Vec::new();
        for (_, hook) in &self.hooks.of(collection.name()).pre_lock {
            if let Some(check) = hook.lock(self.context(collection, request), tx, id).await? {
                checks.push(check);
            }
        }
        Ok(checks)
    }

    fn context<'a>(&'a self, collection: &'a Collection, request: &Request<'a>) -> HookContext<'a> {
        HookContext {
            collection,
            actor: request.actor,
            user_authorization: self.user_authorization.as_deref(),
            correlation_id: request.correlation_id,
            client: request.client,
            registry: &self.registry,
            emitter: &self.emitter,
            pipeline: self,
            admissions: request.admissions,
            in_cascade: request.in_cascade,
            calculation: request.calculation.is_some(),
            transfer: request.transfer,
            lookups: request.lookups,
        }
    }

    /// Stage 1a: the access hooks bound to every collection, then the collection's own, in
    /// order; the first refusal answers.
    async fn access(
        &self,
        tx: &mut Tx<'_, '_>,
        request: &Request<'_>,
        collection: &Collection,
        access: Access,
        stored: Option<&Record>,
        body: Option<&Record>,
    ) -> Result<(), WriteError> {
        if self.personal_owner.is_some() {
            if collection.spec.personal_field.is_none() {
                return Err(WriteError::Internal(format!(
                    "{} has no personal rows",
                    collection.name()
                )));
            }
            return Ok(());
        }
        let every = self.hooks.every_access().iter();
        for (_, hook) in every.chain(self.hooks.of(collection.name()).access.iter()) {
            let context = self.context(collection, request);
            hook.check(context, tx, access, stored, body).await?;
        }
        Ok(())
    }

    /// A caller's write admission (spec p2/24 → Where admission runs): an `Actor::User` needs an
    /// entry for `collection`, whose closure flags may close the write. The record routes answer
    /// these first with their pointers; this is the assertion a path that skipped them meets.
    fn admit(&self, request: &Request<'_>, collection: &Collection, write: Option<Write>) -> Result<(), WriteError> {
        // Kn-dev spec p10/14 R46: a `read-only` impersonation writes nothing, whatever the route.
        if request.actor.is_read_only_impersonation() {
            return Err(WriteError::Refused {
                code: "IMPERSONATION_READ_ONLY",
                detail: "This support session can only read".into(),
            });
        }
        module_host_scope(request.actor, collection)?;
        native_module_scope(request.actor, collection)?;
        connected_apps_scope(request.actor, collection)?;
        oidc_discovery_scope(request.actor, collection)?;
        federation_scope(request.actor, collection, write)?;
        portal_signup_scope(request.actor, collection)?;
        sandbox_scope(request.actor, collection)?;
        api_tools_scope(request.actor, collection)?;
        bulk_jobs_scope(request.actor, collection)?;
        llm_calls_scope(request.actor, collection)?;
        org_invitations_scope(request.actor, collection)?;
        org_node_provision_scope(request.actor, collection, matches!(write, Some(Write::Create)))?;
        org_node_purge_scope(request.actor, collection, matches!(write, Some(Write::Update)))?;
        if *request.actor == Actor::Platform(PlatformWriter::PUBLIC_MEDIA_COMPENSATION)
            && (write.is_some() || collection.origin != core_model::Origin::User || request.in_cascade)
        {
            return Err(WriteError::Forbidden(
                "Public media compensation can only delete its pristine user row".into(),
            ));
        }
        if !request.actor.is_api_caller() {
            return Ok(());
        }
        let action = match write {
            Some(Write::Create) => "create",
            Some(Write::Update) => "edit",
            None => "delete",
        };
        let refused = || WriteError::Forbidden(admission::forbidden_detail(action, collection.name()));
        let entry = request
            .admissions
            .and_then(|admissions| admissions.entry(collection.name()))
            .ok_or_else(refused)?;
        let closed = write.map_or_else(|| entry.closes_delete(), |write| entry.closes(write));
        if closed { Err(refused()) } else { Ok(()) }
    }

    /// Stage 5b (spec p2/25 → Create): a `LOOKUP` owner. A scoped creator owns what they create:
    /// an omitted value is stamped, before validation so a required owner is satisfied, and a
    /// different one refused. A caller with narrowed `edit` cannot change or clear it. A `createdBy`
    /// owner has nothing to do here: stage 9 stamps it and `screen` drops a supplied value. Trusted
    /// actors skip the stage.
    fn owner_stage(
        request: &Request<'_>,
        collection: &Collection,
        stored: Option<&Record>,
        body: &mut Record,
    ) -> Result<(), WriteError> {
        let lookup = |name: &str| collection.field(name).is_some_and(|field| !field.audit);
        let Some(owner) = collection.spec.owner.as_ref().filter(|owner| lookup(&owner.field)) else {
            return Ok(());
        };
        let same = |value: &Value, user: Uuid| {
            value
                .as_str()
                .and_then(|text| Uuid::try_parse(text).ok())
                .is_some_and(|id| id == user)
        };
        let mismatch = || {
            WriteError::Validation(vec![FieldError::new(
                &owner.field,
                OWNER_MISMATCH,
                "The owner of a new record must be its creator",
            )])
        };
        let (user, entry) = match request.actor {
            Actor::User { user_id, .. } => {
                let entry = request.admissions.and_then(|a| a.entry(collection.name()));
                (*user_id, entry)
            }
            // The name pass answers first, since a `LOOKUP` to `users` is hidden from a guest.
            Actor::Guest { .. } if body.get(&owner.field).is_some_and(|value| !value.is_null()) => {
                return Err(mismatch());
            }
            Actor::Guest { .. } | Actor::PlatformAdmin { .. } | Actor::Platform(_) => return Ok(()),
        };
        let entry = entry.ok_or_else(|| {
            let action = if stored.is_some() { "edit" } else { "create" };
            WriteError::Forbidden(admission::forbidden_detail(action, collection.name()))
        })?;
        match stored {
            None if entry.owner().create == CreateScope::Owned => match body.get(&owner.field) {
                None | Some(Value::Null) => {
                    body.insert(owner.field.clone(), Value::String(user.to_string()));
                }
                Some(value) if same(value, user) => {}
                Some(_) => return Err(mismatch()),
            },
            Some(stored) if entry.owner().edit_narrowed && !entry.clears(&owner.field) => {
                if let Some(sent) = body.get(&owner.field)
                    && !stored
                        .get(&owner.field)
                        .and_then(Value::as_str)
                        .and_then(|text| Uuid::try_parse(text).ok())
                        .is_some_and(|id| same(sent, id))
                {
                    return Err(WriteError::Validation(vec![FieldError::new(
                        &owner.field,
                        OWNER_IMMUTABLE,
                        "A caller scoped to their own records cannot change the owner",
                    )]));
                }
            }
            _ => {}
        }
        Ok(())
    }

    /// The backstop of the stored-value closure (spec p2/24 §1): a field error at a field the
    /// caller may not write, which would answer from that field, is the uniform `403`.
    fn redacted(&self, request: &Request<'_>, collection: &Collection, write: Write, error: WriteError) -> WriteError {
        let error = Self::without_hidden_dependants(request, error);
        let (WriteError::Validation(errors) | WriteError::Rule(errors)) = &error else {
            return error;
        };
        let entry = request
            .actor
            .is_api_caller()
            .then(|| request.admissions.and_then(|a| a.entry(collection.name())))
            .flatten();
        let Some(entry) = entry else {
            return error;
        };
        let restricted = errors
            .iter()
            .any(|e| e.field.as_deref().is_some_and(|field| entry.hides_errors_at(field)));
        if !restricted {
            return error;
        }
        let action = if write == Write::Create { "create" } else { "edit" };
        WriteError::Forbidden(admission::forbidden_detail(action, collection.name()))
    }

    /// §2: a reference refusal gives names and paths only, and a dependant reached through a field
    /// hidden from the caller is left out, with the detail and the count that would show it.
    fn without_hidden_dependants(request: &Request<'_>, error: WriteError) -> WriteError {
        let WriteError::Conflict { code, detail, mut meta } = error else {
            return error;
        };
        let hidden = |dependant: &Value| {
            let kind = dependant.get("type").and_then(Value::as_str).unwrap_or_default();
            let path = dependant.get("path").and_then(Value::as_str).unwrap_or_default();
            let name = path.trim_start_matches('/').split('/').next().unwrap_or_default();
            request.hides(kind, name)
        };
        let crossed = code == crate::guards::references::IN_USE
            && meta
                .get("dependants")
                .and_then(Value::as_array)
                .is_some_and(|dependants| dependants.iter().any(hidden));
        if !crossed {
            return WriteError::Conflict { code, detail, meta };
        }
        if let Some(Value::Array(dependants)) = meta.get_mut("dependants") {
            dependants.retain(|dependant| !hidden(dependant));
        }
        meta.remove("dependantCount");
        WriteError::Conflict {
            code,
            detail: "The record is in use; change or delete what uses it first".to_owned(),
            meta,
        }
    }

    /// Stages 1 to 5 shared by create and update: what remains of `body` to write.
    fn screen(
        &self,
        tx: &Tx<'_, '_>,
        request: &Request<'_>,
        collection: &Collection,
        mut body: Record,
        protected: &Protected,
        stored: Option<&Record>,
    ) -> Result<Record, WriteError> {
        let api = request.actor.is_api_caller();
        // The assertion of the name pass: it says "not restricted", not "in the writable set", so
        // computed, unknown, maintained and server-only keys still reach their own rules below.
        if api {
            let write = if stored.is_some() { "edit" } else { "create" };
            let entry = request.admissions.and_then(|a| a.entry(collection.name()));
            let restricted = entry.as_ref().is_none_or(|entry| {
                body.keys()
                    .chain(protected.names())
                    // Kn-dev spec p10/01 R16: the transition is the authorization of the bound field.
                    .filter(|name| !crate::lifecycles::fires(request, collection, name))
                    .any(|name| entry.restricts(name))
            });
            if restricted {
                return Err(WriteError::Forbidden(admission::forbidden_detail(
                    write,
                    collection.name(),
                )));
            }
        }
        let mut computed: Vec<FieldError> = body
            .keys()
            .filter(|name| collection.field(name).is_some_and(|field| field.entry.computed))
            .map(|name| FieldError::new(name, "computed", "Computed formula attributes cannot be supplied"))
            .collect();
        // Kn-dev spec p8/16 R10: a non-editable derived field is the server's.
        for (_, hook) in self.hooks.every_derive() {
            computed.extend(hook.refused(request, collection, &body));
        }
        if !computed.is_empty() {
            return Err(WriteError::Validation(computed));
        }
        // 1.
        if api && collection.spec.read_only {
            return Err(WriteError::ReadOnly(collection.name().to_owned()));
        }
        // 2.
        if api {
            for field in collection.server_only() {
                body.remove(&field);
            }
        }
        // 3. (C22)
        let tenant = tx.tenant();
        if collection.tenancy() == Tenancy::Tenant
            && let Some(sent) = body.remove("tenantId")
        {
            let bound = tenant.map(|t| Value::String(t.as_uuid().to_string()));
            if !sent.is_null() && Some(&sent) != bound.as_ref() {
                return Err(WriteError::field(FieldError::new(
                    "tenantId",
                    "systemMaintained",
                    render(
                        "systemMaintained",
                        &[("field", "tenantId"), ("collection", collection.name())],
                    ),
                )));
            }
        }
        // An unknown attribute is refused for an API caller (spec p2/08 C16, which reverses
        // p1/03 R17); identity and audit values are the platform's, ignored (R3, stage 5).
        if api {
            let mut unknown: Vec<FieldError> = body
                .keys()
                .filter(|name| name.as_str() != "id" && collection.field(name).is_none())
                .map(|name| {
                    FieldError::new(
                        name,
                        UNKNOWN_ATTRIBUTE,
                        render(UNKNOWN_ATTRIBUTE, &[("field", name), ("collection", collection.name())]),
                    )
                })
                .collect();
            if !unknown.is_empty() {
                unknown.sort_by(|a, b| a.field.cmp(&b.field));
                return Err(WriteError::Validation(unknown));
            }
        }
        body.retain(|name, _| collection.field(name).is_some_and(|f| !f.audit));
        let normalized = |name: &str, value: &Value| -> Value {
            collection.field(name).map_or_else(
                || value.clone(),
                |f| {
                    let coerced = f.coerce(value.clone());
                    f.storage().normalize(&f.config(), &coerced)
                },
            )
        };
        // 4. (R6; spec p2/24 Q3): any supplied value is refused, null and equal included, so no
        // stored comparison runs. Only a platform writer declaring the field may supply one.
        let mut refused = Vec::new();
        for field in collection.fields.iter().filter(|f| f.spec.system_maintained) {
            let name = field.name();
            if body.contains_key(name) && !request.may_maintain(collection, field) {
                refused.push(FieldError::new(
                    name,
                    "systemMaintained",
                    render(
                        "systemMaintained",
                        &[("field", name), ("collection", collection.name())],
                    ),
                ));
            }
        }
        if !refused.is_empty() {
            return Err(WriteError::Validation(refused));
        }
        // 4a (kn-dev spec p10/04 R4, R10): a posting's values for the ledger's system fields, put
        // on after the caller's own were refused above; no other path writes them.
        if collection.ledger.is_some()
            && stored.is_none()
            && let Some(stamp) = request.session.and_then(WriteSession::ledger_stamp)
        {
            body.extend(stamp.values());
        }
        // 4b (kn-dev spec p10/01 R11, R12): a lifecycle's bound field changes only by a transition.
        if request.meets_lifecycles() && !collection.lifecycles.is_empty() {
            crate::lifecycles::managed(request, collection, &mut body, stored, &normalized)?;
        }
        // 5. (R7, C8): one rule for collection- and field-level immutability.
        if let Some(stored) = stored {
            let mut refused = Vec::new();
            let immutable: Vec<String> = body
                .keys()
                .filter(|name| collection.is_immutable(name))
                .cloned()
                .collect();
            for name in immutable {
                let value = &body[&name];
                if is_blank(value) || normalized(&name, value) == *stored.get(&name).unwrap_or(&Value::Null) {
                    body.remove(&name);
                } else {
                    refused.push(FieldError::new(&name, "immutable", render("immutable", &[])));
                }
            }
            // Kn-dev spec p10/04 R25: a scope field is immutable on a record that holds a number
            // of its series: moving it would put the document in two series.
            for series in &collection.fields {
                let Some(scope) = series.spec.auto_number.as_ref().and_then(|a| a.scope.as_ref()) else {
                    continue;
                };
                let (Some(name), true) = (&scope.field, stored.get(series.name()).is_some_and(|v| !v.is_null())) else {
                    continue;
                };
                if let Some(value) = body.get(name)
                    && normalized(name, value) != *stored.get(name).unwrap_or(&Value::Null)
                    && !refused.iter().any(|e| e.field.as_deref() == Some(name.as_str()))
                {
                    refused.push(FieldError::new(name, "immutable", render("immutable", &[])));
                }
            }
            if !refused.is_empty() {
                refused.sort_by(|a, b| a.field.cmp(&b.field));
                return Err(WriteError::Validation(refused));
            }
        }
        Ok(body)
    }

    /// Stage 6's coercion, then the normalize hooks.
    fn coerce_and_normalize(
        &self,
        request: &Request<'_>,
        collection: &Collection,
        before: Option<&Record>,
        body: &mut Record,
    ) -> Result<(), WriteError> {
        for (name, value) in body.iter_mut() {
            if let Some(field) = collection.field(name) {
                *value = field.coerce(value.take());
            }
        }
        for (_, hook) in &self.hooks.of(collection.name()).normalizers {
            hook.normalize(self.context(collection, request), before, body)?;
        }
        Ok(())
    }

    /// Kn-dev spec ops/ui-portability R27: a value of a field whose entry names a codec answers
    /// `400 maxLength` when it serializes to more bytes than the codec's size setting holds for the
    /// transaction's tenant (read where stage 8b reads its limits; the seeded default without it).
    async fn codec_sizes(
        &self,
        tx: &mut Tx<'_, '_>,
        collection: &Collection,
        body: &Record,
    ) -> Result<Vec<FieldError>, WriteError> {
        let mut errors = Vec::new();
        for field in collection.fields.iter().filter(|f| !f.spec.encrypted) {
            let Some(codec) = field.entry.codec else { continue };
            let Some(value) = body.get(field.name()).filter(|v| !v.is_null()) else {
                continue;
            };
            let limit = match (&self.quota, tx.tenant()) {
                (Some(rules), Some(_)) => rules
                    .limit_in(tx, codec.max_bytes_setting())
                    .await?
                    .unwrap_or_else(|| codec.default_max_bytes()),
                _ => codec.default_max_bytes(),
            };
            let size = serde_json::to_string(value).map_or(usize::MAX, |text| text.len());
            if i64::try_from(size).unwrap_or(i64::MAX) > limit {
                errors.push(FieldError::new(
                    field.name(),
                    "maxLength",
                    format!("The value serializes to at most {limit} bytes; {size} were given"),
                ));
            }
        }
        Ok(errors)
    }

    /// Stages 7 and 8.
    async fn check(
        &self,
        tx: &mut Tx<'_, '_>,
        request: &Request<'_>,
        collection: &Collection,
        body: &Record,
        mode: Mode,
        stored: Option<&Record>,
    ) -> Result<(), WriteError> {
        let except = stored.map(parse_id).transpose()?;
        let node = body
            .get(core_model::tree::ORG_NODE_FIELD)
            .or_else(|| stored.and_then(|s| s.get(core_model::tree::ORG_NODE_FIELD)))
            .and_then(Value::as_str)
            .and_then(|s| Uuid::parse_str(s).ok());
        let mut errors = {
            let mut lookups = DbLookups {
                tx,
                registry: &self.registry,
                node,
            };
            validate::validate(collection, body, mode, except, &mut lookups).await?
        };
        // Kn-dev spec p9/03 R31: a move re-checks each unique value the record keeps at its new
        // node.
        if let Some(stored) = stored
            && crate::placement::moved(Some(stored), body)
        {
            for field in collection.fields.iter().filter(|f| f.spec.unique && !f.spec.encrypted) {
                if body.contains_key(field.name()) {
                    continue;
                }
                let Some(value) = stored.get(field.name()).filter(|v| !v.is_null()) else {
                    continue;
                };
                if store::unique_taken(tx, collection, field, value, except, node).await? {
                    errors.push(FieldError::new(field.name(), "unique", render("unique", &[])));
                }
            }
        }
        if !errors.is_empty() {
            return Err(WriteError::Validation(errors));
        }
        let errors = self.codec_sizes(tx, collection, body).await?;
        if !errors.is_empty() {
            return Err(WriteError::Validation(errors));
        }
        let errors = crate::picklists::validate_record(collection, body, stored);
        if !errors.is_empty() {
            return Err(WriteError::Validation(errors));
        }
        // Kn-dev spec p2/48 R6: an inverted range never reaches the database.
        let errors = crate::range_keys::validate_record(collection, body, stored);
        if !errors.is_empty() {
            return Err(WriteError::Validation(errors));
        }
        // Kn-dev spec p10/04 R7: an entry's amount is never zero.
        let errors = crate::ledger_group::validate_record(collection, body);
        if !errors.is_empty() {
            return Err(WriteError::Validation(errors));
        }
        // Kn-dev spec p2/42 R15: a hierarchical self lookup never closes a cycle.
        crate::hierarchy::check(tx, collection, body, stored).await?;
        let validators = &self.hooks.of(collection.name()).validators;
        if validators.is_empty() {
            return Ok(());
        }
        let mut after = stored.cloned().unwrap_or_default();
        after.extend(body.iter().map(|(k, v)| (k.clone(), v.clone())));
        let mut errors: Vec<FieldError> = Vec::new();
        for (_, hook) in validators {
            let context = self.context(collection, request);
            for error in hook.validate(context, tx, stored, &after).await? {
                // Spec p2/08 G1: a reference error at a pointer another validator reported is
                // left out, so that validator's code stays.
                let reported = error.code() == crate::guards::references::REFERENCE
                    && errors.iter().any(|e| e.pointer() == error.pointer());
                if !reported {
                    errors.push(error);
                }
            }
        }
        if errors.is_empty() {
            Ok(())
        } else {
            Err(WriteError::Validation(errors))
        }
    }

    /// Creates a record of `collection` from `body`.
    pub async fn create(
        &self,
        tx: &mut Tx<'_, '_>,
        request: &Request<'_>,
        collection: &Collection,
        body: Record,
    ) -> Result<Written, WriteError> {
        self.create_with(tx, request, collection, body, Protected::default(), &[])
            .await
    }

    /// [`Pipeline::create`] with `effects` of this one write, run after the collection's effect
    /// hooks and before the version and the events (stage 10b). Provisioning installs the core
    /// package there: the new tenant's definition rows must exist before its own row's first
    /// version is written (spec p1/06 → Create).
    pub async fn create_with(
        &self,
        tx: &mut Tx<'_, '_>,
        request: &Request<'_>,
        collection: &Collection,
        body: Record,
        protected: Protected,
        effects: &[&dyn EffectHook],
    ) -> Result<Written, WriteError> {
        self.create_inner(tx, request, collection, body, protected, effects, None)
            .await
    }

    /// [`Pipeline::create_with`] under a given id: a bundle's seed record, whose id is derived
    /// from its seed key so references resolve without a lookup and a repeat cannot duplicate it
    /// (kn-dev spec p2/36 R17). Every stage runs as for any create.
    pub async fn create_identified(
        &self,
        tx: &mut Tx<'_, '_>,
        request: &Request<'_>,
        collection: &Collection,
        body: Record,
        protected: Protected,
        id: Uuid,
    ) -> Result<Written, WriteError> {
        self.create_inner(tx, request, collection, body, protected, &[], Some(id))
            .await
    }

    #[allow(clippy::too_many_arguments)]
    async fn create_inner(
        &self,
        tx: &mut Tx<'_, '_>,
        request: &Request<'_>,
        collection: &Collection,
        body: Record,
        mut protected: Protected,
        effects: &[&dyn EffectHook],
        fixed: Option<Uuid>,
    ) -> Result<Written, WriteError> {
        refuse_protected(collection, &body)?;
        // The key is made available first (spec p10/18 R8, R10, R16): a cache hit is the common
        // case, and no row is read or locked yet when a cold one asks the provider.
        protected
            .ensure_key(self.field_keys.as_deref(), tx.tenant().map(|t| t.as_uuid()))
            .await?;
        self.check_security_footprint(collection, None)?;
        self.fence(tx, collection).await?;
        let own_session;
        let session = match request.session {
            Some(session) => session,
            None => {
                own_session = WriteSession::new();
                &own_session
            }
        };
        // 1, 1a.
        if request.actor.is_api_caller() && collection.spec.read_only {
            return Err(WriteError::ReadOnly(collection.name().to_owned()));
        }
        self.admit(request, collection, Some(Write::Create))?;
        self.access(tx, request, collection, Access::Create, None, Some(&body))
            .await?;
        personal::refuse_named_owner(collection, &body, request.transfer)?;
        let mut body = self.screen(tx, request, collection, body, &protected, None)?;
        // 4b (kn-dev spec p10/01 R12): a create without the state takes the lifecycle's initial one.
        if request.meets_lifecycles() {
            crate::lifecycles::initial(collection, &mut body);
        }
        // 5b.
        Self::owner_stage(request, collection, None, &mut body)?;
        // 6.
        self.coerce_and_normalize(request, collection, None, &mut body)
            .map_err(|e| self.redacted(request, collection, Write::Create, e))?;
        // 6a (kn-dev spec p9/03 R24, R25, R29): the record's org node.
        crate::placement::place(tx, &self.registry, collection, None, &mut body).await?;
        // Kn-dev spec p11/02 R2: what a person makes is theirs; an apply and the platform make
        // the tenant's own.
        if let (Some(sharing), Actor::User { user_id, .. }, None) =
            (&collection.spec.sharing, request.actor, &self.apply)
        {
            body.insert(sharing.owner.clone(), Value::String(user_id.to_string()));
        }
        for (_, hook) in &self.hooks.of(collection.name()).defaults {
            let context = self.context(collection, request);
            hook.fill(context, tx, &mut body).await?;
        }
        let mut defaulted = BTreeSet::new();
        for field in collection.fields.iter().filter(|f| !f.audit) {
            if !body.contains_key(field.name())
                && let Some(default) = &field.spec.default
            {
                body.insert(field.name().to_owned(), default.clone());
                defaulted.insert(field.name().to_owned());
            }
        }
        if let (Some(owner), Some(field)) = (self.personal_owner, collection.spec.personal_field.as_deref()) {
            body.insert(field.to_owned(), Value::String(owner.to_string()));
        }
        // 6b.
        let saved = match self.stage(request, collection, session) {
            Some((runtime, call)) => runtime.before_save(call, tx, None, &mut body).await?,
            None => Saved::default(),
        };
        // 6c.
        for (_, hook) in self.hooks.every_derive() {
            let context = self.context(collection, request);
            hook.derive(context, tx, request, None, &mut body).await?;
        }
        self.check(tx, request, collection, &body, Mode::Create, None)
            .await
            .map_err(|e| saved.judge(e, &|field| request.hides(collection.name(), field)))
            .map_err(|e| self.redacted(request, collection, Write::Create, e))?;
        // 7b (kn-dev spec p10/11): defined values resolve, pin and validate.
        crate::defined_write::stage(
            &self.registry,
            self.settings.as_ref(),
            tx,
            request,
            collection,
            None,
            &mut body,
            session.now(),
            crate::defined_write::EncryptedWrite {
                values: &mut protected,
                keys: self.field_keys.as_deref(),
                record: None,
            },
        )
        .await
        .map_err(|e| self.redacted(request, collection, Write::Create, e))?;
        // 7a (kn-dev spec p9/03 R28): references every reader of the record reads.
        crate::placement::references(tx, &self.registry, collection, None, &body).await?;
        // 8, the module validators.
        if let Some((runtime, call)) = self.stage(request, collection, session) {
            runtime.validate(call, tx, None, &body).await?;
        }
        protected
            .check(collection, Mode::Create)
            .map_err(|e| self.redacted(request, collection, Write::Create, e))?;
        // 8a.
        let warnings = self
            .rules(tx, request, collection, None, &body)
            .await
            .map_err(|e| self.redacted(request, collection, Write::Create, e))?;
        // 8a′.
        // Kn-dev spec p8/13 R7: a default of a field that does not apply is left out.
        let dropped = self
            .applicability(tx, request, collection, None, None, &body, &protected, &defaulted)
            .await
            .map_err(|e| self.redacted(request, collection, Write::Create, e))?;
        for name in &dropped {
            body.remove(name);
        }
        // 8b.
        self.quota(tx, request, collection, None, &body).await?;
        // 9.
        let tenant = tx.tenant();
        let actor_id = tenant
            .and_then(|t| request.stamp(t))
            .map_or(Value::Null, |u| Value::String(u.to_string()));
        // A self-scoped record is its tenant: its id is the transaction's tenant (spec p1/06,
        // provisioning writes the new tenant's row in a PlatformTx for that tenant).
        let id = match collection.tenancy() {
            Tenancy::SelfScoped => tenant
                .map(|t| t.as_uuid())
                .ok_or_else(|| WriteError::Internal(format!("{} needs a tenant transaction", collection.name())))?,
            Tenancy::Tenant => fixed.unwrap_or_else(Uuid::now_v7),
        };
        body.insert("id".into(), Value::String(id.to_string()));
        if collection.field("createdAt").is_some() {
            let now = Value::String(session.now().to_string());
            body.insert("createdAt".into(), now.clone());
            body.insert("updatedAt".into(), now);
            body.insert("createdBy".into(), actor_id.clone());
            body.insert("updatedBy".into(), actor_id);
            if let Some(imported) = request.imported {
                imported.stamp(&mut body);
            }
        }
        crate::auto_number::assign(tx, request, self.settings.as_ref(), collection, None, &mut body).await?;
        // 9a: after the id, so a hook can name the row.
        let mut stored_first = Vec::new();
        for (_, hook) in &self.hooks.of(collection.name()).pre_store {
            let context = self.context(collection, request);
            stored_first.extend(hook.before_store(context, tx, None, &mut body).await?);
        }
        // Kn-dev spec p9/02 C2: the values a hook stores once the row exists.
        let mut withheld = Vec::new();
        for (_, hook) in &self.hooks.of(collection.name()).pre_store {
            let values: Record = hook
                .withholds()
                .iter()
                .filter_map(|field| body.remove(*field).map(|value| ((*field).to_owned(), value)))
                .collect();
            if !values.is_empty() {
                withheld.push((hook.clone(), values));
            }
        }
        // 10.
        let sealed = protected
            .seal_ready(self.field_keys.as_deref(), tenant.map(|t| t.as_uuid()), collection, id)
            .await?;
        // Kn-dev spec ops/tenant-provisioning A2: a packaged key is taken, by the table's own index.
        crate::shared_rows::take_copy_of_key(tx, collection, &body).await?;
        let mut stored = store::insert_sealed(tx, collection, &body, &sealed).await?;
        // 10a.
        if !withheld.is_empty() {
            for (hook, values) in &withheld {
                let context = self.context(collection, request);
                stored_first.extend(hook.after_insert(context, tx, &stored, values).await?);
            }
            stored = store::find(tx, collection, id, false)
                .await?
                .ok_or(WriteError::NotFound)?;
        }
        // 10b.
        let own = effects;
        let mut effects = stored_first;
        for (_, hook) in &self.hooks.of(collection.name()).effects {
            let context = self.context(collection, request);
            effects.extend(hook.after_write(context, tx, None, &stored).await?);
        }
        for (_, hook) in self.hooks.every_effects() {
            let context = self.context(collection, request);
            effects.extend(hook.after_write(context, tx, None, &stored).await?);
        }
        for hook in own {
            let context = self.context(collection, request);
            effects.extend(hook.after_write(context, tx, None, &stored).await?);
        }
        // 10b′ (kn-dev spec p10/01 R12): the stage trail's first row.
        if request.meets_lifecycles() {
            crate::lifecycles::created(self, tx, request, collection, &stored).await?;
        }
        // 10c.
        effects.extend(self.rollups(tx, request, collection, None, Some(&stored)).await?);
        let creation = tx.tenant().map(|tenant| CreationIdentity {
            tenant,
            transaction: match tx {
                Tx::Tenant(t) => t.id(),
                Tx::PlatformFor(t, _) | Tx::Platform(t) => t.id(),
            },
            collection: collection.name().to_owned(),
            id,
        });
        let changed = history::created_fields(collection, &stored);
        let written_protected: Vec<String> = protected.valued().cloned().collect();
        self.finish(
            tx,
            request,
            collection,
            id,
            Change::Created {
                record: &stored,
                written_protected: &written_protected,
            },
            changed,
            &saved.changes,
        )
        .await
        .map(|(version, mut pending)| {
            pending.extend(effects);
            Written {
                creation,
                record: stored,
                version,
                pending,
                changed: true,
                warnings,
            }
        })
    }

    /// Updates record `id` of `collection` with `body` (the fields to change).
    pub async fn update(
        &self,
        tx: &mut Tx<'_, '_>,
        request: &Request<'_>,
        collection: &Collection,
        id: Uuid,
        body: Record,
    ) -> Result<Written, WriteError> {
        self.update_if(tx, request, collection, id, body, Protected::default(), &always)
            .await
    }

    /// The admission of an update of `id`, with no write (spec p2/24 → Where admission runs):
    /// what [`Pipeline::update_if`] runs before its stages, the locked record, `precondition`,
    /// the caller's admission and stage 1a, with no body. A route that writes a record's state as
    /// an update would (a credential test, spec p3/05 C15) admits through it. The locked record.
    pub async fn admit_update(
        &self,
        tx: &mut Tx<'_, '_>,
        request: &Request<'_>,
        collection: &Collection,
        id: Uuid,
        precondition: Precondition<'_>,
    ) -> Result<Record, WriteError> {
        self.update_admission(tx, request, collection, id, precondition, None)
            .await
            .map(|(before, _)| before)
    }

    /// The steps of an update before its stages: see [`Pipeline::admit_update`].
    async fn update_admission(
        &self,
        tx: &mut Tx<'_, '_>,
        request: &Request<'_>,
        collection: &Collection,
        id: Uuid,
        precondition: Precondition<'_>,
        body: Option<&Record>,
    ) -> Result<(Record, Vec<PendingReceipt>), WriteError> {
        if request.actor.is_api_caller() && collection.spec.read_only {
            return Err(WriteError::ReadOnly(collection.name().to_owned()));
        }
        // Kn-dev spec p10/04 R3: an entry is never edited or deleted, by anyone; first, before
        // the lock, the field stages and any seal or approval.
        if collection.ledger.is_some() {
            return Err(WriteError::ledger_append_only(collection.name()));
        }
        self.check_security_footprint(collection, Some(id))?;
        self.fence(tx, collection).await?;
        // Kn-dev spec p9/03 R27: before the lock, which finds no ancestor's record.
        crate::placement::writable(tx, collection, id).await?;
        // Kn-dev spec ops/tenant-provisioning A5: before the lock, which finds only the tenant's rows.
        crate::shared_rows::take_copy(tx, collection, id).await?;
        let pre_locked = self.pre_lock(tx, request, collection, id).await?;
        let before = locked(tx, collection, id).await?.ok_or(WriteError::NotFound)?;
        check_pre_locked(&before, &pre_locked)?;
        personal::check_reach(collection, &before, self.personal_owner, request.actor)?;
        let checked = precondition(&before);
        // Kn-dev spec p10/08 R31, R32, R37: a held record, an erased one.
        if !matches!(checked, Err(WriteError::NotFound)) {
            self.hold(tx, request, collection, &before, false).await?;
            if let Some(body) = body
                && !matches!(request.actor, Actor::Platform(_))
            {
                let refused = crate::erasure::refused_on_erased(collection, &before, body);
                if !refused.is_empty() {
                    return Err(WriteError::record_erased(refused));
                }
            }
        }
        // Kn-dev spec p2/47 R13: after the owner scope's `404`, the personal reach and the
        // placement, before the stale write and the approval lock. An admission with no body can
        // not be audited as an override, so it overrides nothing.
        let mut overrides = Vec::new();
        if !matches!(checked, Err(WriteError::NotFound)) {
            overrides = self
                .seal(tx, request, collection, &before, body, SealMode::WRITE)
                .await?;
            if body.is_none() && !overrides.is_empty() {
                return Err(crate::seal::refuse_unbodied(collection, &before));
            }
        }
        // Kn-dev spec p3/11 C11: after the owner scope's `404`, before the stale write.
        if !matches!(checked, Err(WriteError::NotFound)) {
            self.lock_check(tx, request, collection, id, Access::Update).await?;
        }
        checked?;
        self.admit(request, collection, Some(Write::Update))?;
        // 1a.
        self.access(tx, request, collection, Access::Update, Some(&before), body)
            .await?;
        Ok((before, overrides))
    }

    /// [`Pipeline::update`] with `precondition` checked on the locked record before stage 1a
    /// (spec p1/08 R30: `404`, then `409 STALE_WRITE`, then the stages).
    #[allow(clippy::too_many_arguments)]
    pub async fn update_if(
        &self,
        tx: &mut Tx<'_, '_>,
        request: &Request<'_>,
        collection: &Collection,
        id: Uuid,
        body: Record,
        mut protected: Protected,
        precondition: Precondition<'_>,
    ) -> Result<Written, WriteError> {
        refuse_protected(collection, &body)?;
        // The key is made available first (spec p10/18 R8, R10, R16): a cache hit is the common
        // case, and no row is read or locked yet when a cold one asks the provider.
        protected
            .ensure_key(self.field_keys.as_deref(), tx.tenant().map(|t| t.as_uuid()))
            .await?;
        let own_session;
        let session = match request.session {
            Some(session) => session,
            None => {
                own_session = WriteSession::new();
                &own_session
            }
        };
        let (before, overrides) = self
            .update_admission(tx, request, collection, id, precondition, Some(&body))
            .await?;
        personal::refuse_named_owner(collection, &body, request.transfer)?;
        let mut body = self.screen(tx, request, collection, body, &protected, Some(&before))?;
        // 5b.
        Self::owner_stage(request, collection, Some(&before), &mut body)?;
        // 6.
        self.coerce_and_normalize(request, collection, Some(&before), &mut body)
            .map_err(|e| self.redacted(request, collection, Write::Update, e))?;
        // 6a (kn-dev spec p9/03 R26, R29): a move.
        crate::placement::place(tx, &self.registry, collection, Some(&before), &mut body).await?;
        // Kn-dev spec p9/06 R27: a record with a pending request does not move, whoever writes.
        if crate::placement::moved(Some(&before), &body) {
            self.move_lock(tx, collection, id).await?;
        }
        // 6b.
        let saved = match self.stage(request, collection, session) {
            Some((runtime, call)) => runtime.before_save(call, tx, Some(&before), &mut body).await?,
            None => Saved::default(),
        };
        // 6c.
        for (_, hook) in self.hooks.every_derive() {
            let context = self.context(collection, request);
            hook.derive(context, tx, request, Some(&before), &mut body).await?;
        }
        self.check(tx, request, collection, &body, Mode::Update, Some(&before))
            .await
            .map_err(|e| saved.judge(e, &|field| request.hides(collection.name(), field)))
            .map_err(|e| self.redacted(request, collection, Write::Update, e))?;
        // 7b (kn-dev spec p10/11): defined values resolve, pin and validate.
        crate::defined_write::stage(
            &self.registry,
            self.settings.as_ref(),
            tx,
            request,
            collection,
            Some(&before),
            &mut body,
            session.now(),
            crate::defined_write::EncryptedWrite {
                values: &mut protected,
                keys: self.field_keys.as_deref(),
                record: Some(id),
            },
        )
        .await
        .map_err(|e| self.redacted(request, collection, Write::Update, e))?;
        // 7a (kn-dev spec p9/03 R28).
        crate::placement::references(tx, &self.registry, collection, Some(&before), &body).await?;
        // 8, the module validators.
        if let Some((runtime, call)) = self.stage(request, collection, session) {
            runtime.validate(call, tx, Some(&before), &body).await?;
        }
        protected
            .check(collection, Mode::Update)
            .map_err(|e| self.redacted(request, collection, Write::Update, e))?;
        // 8a.
        let warnings = self
            .rules(tx, request, collection, Some(&before), &body)
            .await
            .map_err(|e| self.redacted(request, collection, Write::Update, e))?;
        // 8a, the transition's guard (kn-dev spec p10/01 R16).
        self.guard(tx, request, collection, &before, &body).await?;
        // 8a′.
        self.applicability(
            tx,
            request,
            collection,
            Some(id),
            Some(&before),
            &body,
            &protected,
            &BTreeSet::new(),
        )
        .await
        .map_err(|e| self.redacted(request, collection, Write::Update, e))?;
        // 8b.
        self.quota(tx, request, collection, Some(&before), &body).await?;
        // 9a.
        let mut stored_first = overrides;
        for (_, hook) in &self.hooks.of(collection.name()).pre_store {
            let context = self.context(collection, request);
            stored_first.extend(hook.before_store(context, tx, Some(&before), &mut body).await?);
        }
        // 9.
        if collection.field("updatedAt").is_some() {
            let tenant = tx.tenant();
            let actor_id = tenant
                .and_then(|t| request.stamp(t))
                .map_or(Value::Null, |u| Value::String(u.to_string()));
            body.insert(
                "updatedAt".into(),
                next_updated_at(before.get("updatedAt"), session.now()),
            );
            body.insert("updatedBy".into(), actor_id);
            // The second pass of an import fills a row's own references; its dates stay (p7/03 R11).
            if let Some(imported) = request.imported {
                imported.stamp(&mut body);
            }
        }
        // 9, R26: a series that waits for its condition takes its number here.
        crate::auto_number::assign(
            tx,
            request,
            self.settings.as_ref(),
            collection,
            Some(&before),
            &mut body,
        )
        .await?;
        // 10.
        let sealed = protected
            .seal_ready(
                self.field_keys.as_deref(),
                tx.tenant().map(|t| t.as_uuid()),
                collection,
                id,
            )
            .await?;
        let stored = store::update_sealed(tx, collection, id, &body, &sealed)
            .await?
            .ok_or(WriteError::NotFound)?;
        // 10b.
        let mut effects = stored_first;
        for (_, hook) in &self.hooks.of(collection.name()).effects {
            let context = self.context(collection, request);
            effects.extend(hook.after_write(context, tx, Some(&before), &stored).await?);
        }
        for (_, hook) in self.hooks.every_effects() {
            let context = self.context(collection, request);
            effects.extend(hook.after_write(context, tx, Some(&before), &stored).await?);
        }
        // 10c.
        effects.extend(
            self.rollups(tx, request, collection, Some(&before), Some(&stored))
                .await?,
        );
        // 10d (kn-dev spec p9/03 R29): a master's move takes its children.
        if crate::placement::moved(Some(&before), &body)
            && let Some(node) = stored.get(core_model::tree::ORG_NODE_FIELD)
        {
            effects.extend(self.move_children(tx, request, collection, id, node).await?);
        }
        let changed = history::changed_fields(collection, &before, &stored);
        // Spec p2/21 R7: a supplied protected value counts as a write, and is never compared.
        if changed.is_empty() && protected.is_empty() {
            // Nothing tracked changed: no version and no event (spec p1/05 R8).
            return Ok(Written {
                creation: None,
                record: stored,
                version: None,
                pending: effects,
                changed: false,
                warnings,
            });
        }
        let written: Vec<String> = body.keys().cloned().collect();
        let written_protected: Vec<String> = protected.names().cloned().collect();
        let (version, mut pending) = self
            .finish(
                tx,
                request,
                collection,
                id,
                Change::Updated {
                    before: &before,
                    after: &stored,
                    written: &written,
                    written_protected: &written_protected,
                },
                changed,
                &saved.changes,
            )
            .await?;
        pending.extend(effects);
        Ok(Written {
            creation: None,
            record: stored,
            version,
            pending,
            changed: true,
            warnings,
        })
    }

    /// Delete the one pristine Core-created public media orphan through normal deletion,
    /// including all guards, history, audit and events. The caller holds the exact receipt and
    /// record lock and independently proved Files terminal never-published state. A cascade
    /// or another write is refused by the private writer's scope.
    pub async fn delete_public_media_pristine(
        &self,
        tx: &mut Tx<'_, '_>,
        collection: &Collection,
        id: Uuid,
        expected_digest: &[u8],
    ) -> Result<Written, WriteError> {
        if collection.origin != core_model::Origin::User || collection.id.is_none() {
            return Err(WriteError::NotFound);
        }
        let request = Request::platform(PlatformWriter::PUBLIC_MEDIA_COMPENSATION, None, None);
        let pristine = |record: &Record| {
            if public_media_record_digest(record).as_slice() == expected_digest {
                Ok(())
            } else {
                Err(WriteError::NotFound)
            }
        };
        self.delete_if(tx, &request, collection, id, false, &pristine).await
    }

    /// Deletes record `id` of `collection`. `confirmed` is the request's `?confirmDestructive=true`.
    pub async fn delete(
        &self,
        tx: &mut Tx<'_, '_>,
        request: &Request<'_>,
        collection: &Collection,
        id: Uuid,
        confirmed: bool,
    ) -> Result<Written, WriteError> {
        self.delete_if(tx, request, collection, id, confirmed, &always).await
    }

    /// [`Pipeline::delete`] with `precondition` checked on the locked record before stage 1a
    /// (spec p1/08 R30).
    pub async fn delete_if(
        &self,
        tx: &mut Tx<'_, '_>,
        request: &Request<'_>,
        collection: &Collection,
        id: Uuid,
        confirmed: bool,
        precondition: Precondition<'_>,
    ) -> Result<Written, WriteError> {
        if request.actor.is_api_caller() && collection.spec.read_only {
            return Err(WriteError::ReadOnly(collection.name().to_owned()));
        }
        // Kn-dev spec p10/04 R3: an entry is never edited or deleted, by anyone; first, before
        // the lock, the field stages and any seal or approval.
        if collection.ledger.is_some() {
            return Err(WriteError::ledger_append_only(collection.name()));
        }
        self.check_security_footprint(collection, Some(id))?;
        self.fence(tx, collection).await?;
        // Kn-dev spec p9/03 R27: before the lock, which finds no ancestor's record.
        crate::placement::writable(tx, collection, id).await?;
        // Kn-dev spec ops/tenant-provisioning A5: before the lock, which finds only the tenant's rows.
        crate::shared_rows::take_copy(tx, collection, id).await?;
        let pre_locked = self.pre_lock(tx, request, collection, id).await?;
        let before = locked(tx, collection, id).await?.ok_or(WriteError::NotFound)?;
        check_pre_locked(&before, &pre_locked)?;
        // Kn-dev spec p10/04 R27: a record that holds a gapless number is never deleted.
        for field in &collection.fields {
            if field.spec.auto_number.as_ref().is_some_and(|a| a.gapless)
                && before.get(field.name()).is_some_and(|v| !v.is_null())
            {
                return Err(WriteError::number_retained(field.name()));
            }
        }
        personal::check_reach(collection, &before, self.personal_owner, request.actor)?;
        // Kn-dev spec p9/12 R25: a record at a frozen node is not deleted (but by the purge).
        crate::placement::stored_frozen(tx, collection, &before, true).await?;
        let checked = precondition(&before);
        // Kn-dev spec p10/08 R31: a held record is not deleted.
        if !matches!(checked, Err(WriteError::NotFound)) {
            self.hold(tx, request, collection, &before, true).await?;
        }
        // Kn-dev spec p2/47 R13: before the stale write and the approval lock.
        let overrides = match checked {
            Err(WriteError::NotFound) => Vec::new(),
            _ => {
                self.seal(tx, request, collection, &before, None, SealMode::DELETE)
                    .await?
            }
        };
        let locked = match checked {
            Err(WriteError::NotFound) => false,
            _ => self.lock_check(tx, request, collection, id, Access::Delete).await?,
        };
        checked?;
        self.admit(request, collection, None)?;
        // 1a.
        self.access(tx, request, collection, Access::Delete, Some(&before), None)
            .await?;
        let hooks = self.hooks.of(collection.name());
        for (_, guard) in self.hooks.every_delete_guards().iter().chain(&hooks.delete_guards) {
            let context = self.context(collection, request);
            guard
                .check(context, tx, &before, confirmed)
                .await
                .map_err(|e| Self::without_hidden_dependants(request, e))?;
        }
        // Kn-dev spec p4/11: the module before-delete hooks, after the guards pass and before
        // their `prepare`.
        let own_session;
        let session = match request.session {
            Some(session) => session,
            None => {
                own_session = WriteSession::new();
                &own_session
            }
        };
        if let Some((runtime, call)) = self.stage(request, collection, session) {
            runtime.before_delete(call, tx, &before).await?;
        }
        let mut prepared = overrides;
        for (_, guard) in self.hooks.every_delete_guards().iter().chain(&hooks.delete_guards) {
            let context = self.context(collection, request);
            prepared.extend(guard.prepare(context, tx, &before).await?);
        }
        let deleted = store::delete(tx, collection, id).await?.ok_or(WriteError::NotFound)?;
        // Kn-dev spec p10/17 R16: a hard delete leaves a tombstone in the same transaction, so an
        // extraction tool sees the record go; a rollback rolls it back with the delete.
        crate::tombstone::write(tx, collection, id, &deleted, request).await?;
        if let Some(apply) = &self.apply {
            apply.removed(collection.name(), id);
        }
        for (_, effect) in &hooks.delete_effects {
            let context = self.context(collection, request);
            effect.after_delete(context, tx, &deleted).await?;
        }
        // Kn-dev spec p3/11 C11: a deleted record's pending request is cancelled with it.
        if let (true, Some(lock)) = (locked, &self.record_lock) {
            let context = self.context(collection, request);
            prepared.extend(lock.deleted(context, tx, id).await?);
        }
        // 10c.
        prepared.extend(self.rollups(tx, request, collection, Some(&deleted), None).await?);
        let (version, pending) = self
            .finish(
                tx,
                request,
                collection,
                id,
                Change::Deleted { before: &deleted },
                Vec::new(),
                &[],
            )
            .await?;
        prepared.extend(pending);
        Ok(Written {
            creation: None,
            record: deleted,
            version,
            pending: prepared,
            changed: true,
            warnings: Vec::new(),
        })
    }

    /// The erase operation (kn-dev spec p10/08 R11): the only code that anonymizes or erases a
    /// user-collection record, in the caller's transaction, bound to the record's node. In order:
    /// the hold check (R30), the approval lock, the seal check (R43), the write or the delete, the
    /// history scrub and the search removal (R14), the tombstone (R16). Idempotent: an anonymized
    /// or missing record is `skipped-already`. The events and the request's items are the caller's.
    #[allow(clippy::too_many_arguments)]
    pub async fn erase(
        &self,
        tx: &mut Tx<'_, '_>,
        request: &Request<'_>,
        collection: &Collection,
        id: Uuid,
        mode: crate::erasure::Mode,
        cause: crate::erasure::Cause<'_>,
        pending: &mut Vec<PendingReceipt>,
    ) -> Result<crate::erasure::Outcome, WriteError> {
        use crate::erasure::{self, Mode, Outcome};
        if collection.origin != Origin::User {
            return Err(WriteError::Internal(
                "only a user collection's records are erased".to_owned(),
            ));
        }
        self.fence(tx, collection).await?;
        let Some(before) = store::find(tx, collection, id, true).await? else {
            return Ok(Outcome::SkippedAlready);
        };
        let done = before
            .get(core_model::tree::ERASED_AT_FIELD)
            .is_some_and(|v| !v.is_null());
        if done && mode == Mode::Anonymize {
            return Ok(Outcome::SkippedAlready);
        }
        if let Some(settings) = self.settings.as_ref()
            && let Some(hold) = erasure::matching(tx, collection, &before, settings).await?
        {
            return Ok(Outcome::Held(hold.name));
        }
        if let Some(lock) = &self.record_lock
            && lock.probe(tx, collection.name(), id).await?.is_some()
        {
            return Ok(Outcome::Locked);
        }
        let instead = mode == Mode::Delete && !collection.erasure_delete_allowed;
        let delete = mode == Mode::Delete && !instead;
        let now = jiff::Timestamp::now().to_string();
        let body = erasure::anonymize_body(collection, id, &now);
        match self
            .seal(
                tx,
                request,
                collection,
                &before,
                (!delete).then_some(&body),
                SealMode {
                    delete,
                    erasure: true,
                    overrides: cause.overrides,
                },
            )
            .await
        {
            Ok(_) => {}
            Err(WriteError::Conflict { code, .. }) if code == crate::seal::RECORD_SEALED => return Ok(Outcome::Sealed),
            Err(e) => return Err(e),
        }
        let node = before
            .get(core_model::tree::ORG_NODE_FIELD)
            .and_then(Value::as_str)
            .and_then(|s| s.parse::<Uuid>().ok());
        let erased = erasure::erased_fields(collection);
        let names: Vec<String> = erased.iter().map(|f| f.name.clone()).collect();
        let (keys, field_ids) = erasure::history_keys(collection, &erased);
        if delete {
            let savepoint = sqlx::query("SAVEPOINT kn_erase");
            on_conn!(tx, |conn| savepoint.execute(conn).await)?;
            match store::delete(tx, collection, id).await {
                Ok(_) => {}
                Err(WriteError::Database(e))
                    if e.as_database_error().and_then(|d| d.code()).as_deref() == Some("23503") =>
                {
                    let back = sqlx::query("ROLLBACK TO SAVEPOINT kn_erase");
                    on_conn!(tx, |conn| back.execute(conn).await)?;
                    return Ok(Outcome::BlockedInUse);
                }
                Err(e) => return Err(e),
            }
            let release = sqlx::query("RELEASE SAVEPOINT kn_erase");
            on_conn!(tx, |conn| release.execute(conn).await)?;
            crate::tombstone::write(tx, collection, id, &before, request).await?;
            // The parents' rollups no longer count the record (spec p10/08 R12).
            pending.extend(self.rollups(tx, request, collection, Some(&before), None).await?);
            erasure::remove_history_and_search(tx, collection, &[id], None).await?;
            erasure::tombstone(tx, collection, id, node, "delete", &names, cause).await?;
            return Ok(Outcome::Erased);
        }
        // Anonymize (R12). A ledger entry takes this one write (R44).
        if collection.ledger.is_some()
            && let Tx::Tenant(inner) = &mut *tx
        {
            inner.erasure_write().await?;
        }
        erasure::remove_history_and_search(tx, collection, &[id], Some((&keys, &field_ids))).await?;
        let after = store::update(tx, collection, id, &body)
            .await?
            .ok_or(WriteError::NotFound)?;
        // Spec p10/08 R12: a formula reads the cleared row, and the parents' rollups recompute.
        pending.extend(
            self.rollups(tx, request, collection, Some(&before), Some(&after))
                .await?,
        );
        if history::data::tracked(collection) {
            let tenant = tx
                .tenant()
                .ok_or_else(|| WriteError::Internal("an erasure needs a tenant".into()))?;
            history::write_data_version(
                tx,
                collection,
                history::data::NewDataVersion {
                    record_id: id,
                    change_type: ChangeType::Erased,
                    snapshot: history::data::snapshot(collection, &after),
                    changed_fields: keys.clone(),
                    changed_by: request.stamp(tenant),
                    changed_via: None,
                    source: history::ChangeSource::Erasure,
                    flow_run: None,
                    approval_request: None,
                    bulk_job: None,
                    module_changes: Vec::new(),
                },
            )
            .await?;
        }
        let label = if instead { "anonymized-instead" } else { "anonymize" };
        erasure::tombstone(tx, collection, id, node, label, &names, cause).await?;
        Ok(if instead {
            Outcome::AnonymizedInstead
        } else {
            Outcome::Erased
        })
    }

    /// `POST /api/{collection}/{id}/_revert`: writes version `version`'s snapshot as an
    /// ordinary update, as the caller. Reverting to the current state writes nothing; a
    /// deleted record is `404` (no undelete, Q12).
    pub async fn revert(
        &self,
        tx: &mut Tx<'_, '_>,
        request: &Request<'_>,
        collection: &Collection,
        id: Uuid,
        version: i64,
        access: &dyn RecordAccess,
    ) -> Result<Written, WriteError> {
        let target = history::get(tx, collection, id, version, access).await?;
        self.revert_snapshot(tx, request, collection, id, &target.snapshot, &always)
            .await
    }

    /// Restore a projected version read by the history service, rechecking row scope under lock.
    pub async fn revert_snapshot(
        &self,
        tx: &mut Tx<'_, '_>,
        request: &Request<'_>,
        collection: &Collection,
        id: Uuid,
        snapshot: &serde_json::Map<String, Value>,
        precondition: Precondition<'_>,
    ) -> Result<Written, WriteError> {
        let pre_locked = self.pre_lock(tx, request, collection, id).await?;
        let current = store::find(tx, collection, id, true)
            .await?
            .ok_or(WriteError::NotFound)?;
        check_pre_locked(&current, &pre_locked)?;
        precondition(&current)?;
        let body = history::revert_body(collection, snapshot);
        let differs = body.iter().any(|(k, v)| current.get(k) != Some(v));
        if !differs {
            return Ok(Written {
                creation: None,
                record: current,
                version: None,
                pending: Vec::new(),
                changed: false,
                warnings: Vec::new(),
            });
        }
        let pins = crate::defined_write::fields(collection)
            .filter_map(|field| {
                let name = field.name();
                let (set, _) = crate::defined::split(body.get(name)?)?;
                Some((name.to_owned(), set?.to_owned()))
            })
            .collect();
        let restore = Request {
            history_pins: Some(HistoryPins {
                collection: collection.name(),
                record: id,
                fields: &pins,
            }),
            ..*request
        };
        self.update(tx, &restore, collection, id, body).await
    }

    /// Stages 11 and 12.
    #[allow(clippy::too_many_arguments)]
    async fn finish(
        &self,
        tx: &mut Tx<'_, '_>,
        request: &Request<'_>,
        collection: &Collection,
        id: Uuid,
        change: Change<'_>,
        changed_fields: Vec<String>,
        module_changes: &[history::ModuleChange],
    ) -> Result<(Option<i64>, Vec<PendingReceipt>), WriteError> {
        let tenant = tx
            .tenant()
            .ok_or_else(|| WriteError::Internal("a system collection write needs a tenant".into()))?;
        let actor_id = request.stamp(tenant);
        let (change_type, record, config_change) = match change {
            Change::Created { record, .. } => (ChangeType::Created, record, ConfigChange::Created),
            Change::Updated { after, .. } => (ChangeType::Updated, after, ConfigChange::Updated),
            Change::Deleted { before } => (ChangeType::Deleted, before, ConfigChange::Deleted),
        };
        // Spec p2/22 P4: nothing caches a personal row, and it is no one else's business. Kn-dev
        // spec p11/02 R3: a row that gains or loses its owner leaves or joins the configuration, so
        // both images are asked.
        let owned = personal::is_personal(collection, record);
        let (change, change_type, record, config_change) = match change {
            Change::Updated { before, after, .. } if personal::is_personal(collection, before) != owned => {
                if owned {
                    let gone = Change::Deleted { before };
                    (gone, ChangeType::Deleted, before, ConfigChange::Deleted)
                } else {
                    let made = Change::Created {
                        record: after,
                        written_protected: &[],
                    };
                    (made, ChangeType::Created, after, ConfigChange::Created)
                }
            }
            _ if owned => return Ok((None, Vec::new())),
            change => (change, change_type, record, config_change),
        };
        // 11.
        let version = if history::tracked(collection) {
            Some(
                history::write_version(
                    tx,
                    collection,
                    NewVersion {
                        record_id: id,
                        change_type,
                        record,
                        changed_fields: changed_fields.clone(),
                        changed_by: actor_id,
                        source: match &self.apply {
                            Some(_) => history::ChangeSource::Apply,
                            None => request.change_source(),
                        },
                        apply_id: self.apply.as_ref().map(|a| a.id()),
                        flow_run: request.flow_run(),
                    },
                )
                .await?,
            )
        } else if history::data::tracked(collection) {
            // Spec p2/30 → Write: the version's own list, not the event's.
            let changed = match change {
                Change::Created {
                    record,
                    written_protected,
                } => history::data::created_keys(collection, record, written_protected),
                Change::Updated {
                    before,
                    after,
                    written_protected,
                    ..
                } => history::data::updated_keys(collection, before, after, written_protected),
                Change::Deleted { .. } => Vec::new(),
            };
            if changed.is_empty() && matches!(change, Change::Updated { .. }) {
                None
            } else {
                let version = history::data::NewDataVersion {
                    record_id: id,
                    change_type,
                    snapshot: history::data::snapshot(collection, record),
                    changed_fields: changed,
                    changed_by: actor_id,
                    changed_via: request.stamp_via(tenant),
                    source: request.data_change_source(),
                    flow_run: request.flow_run(),
                    approval_request: request.approval_request(),
                    bulk_job: request.bulk_job(),
                    module_changes: history::data::module_keys(collection, module_changes),
                };
                Some(history::write_data_version(tx, collection, version).await?)
            }
        } else {
            None
        };
        // 12.
        let context = EventContext {
            correlation_id: request.correlation_id.map(str::to_owned),
            user_id: actor_id,
            org_node: None,
        };
        let mut pending = Vec::new();
        if collection.kind() == Kind::Config {
            let parents = parents(collection, record);
            let event = ConfigChanged {
                collection: collection.name().to_owned(),
                record_id: id,
                change: config_change,
                version,
                changed_fields: match change {
                    Change::Updated { .. } => changed_fields,
                    _ => Vec::new(),
                },
                parents,
            };
            pending.push(match tx {
                Tx::Tenant(tx) => emit_config_changed(&self.emitter, tx, &context, event).await?,
                Tx::PlatformFor(tx, tenant) => {
                    emit_platform_config_changed(&self.emitter, tx, EventScope::Tenant(*tenant), &context, event)
                        .await?
                }
                Tx::Platform(_) => return Err(WriteError::Internal("a tenant event needs a tenant".into())),
            });
        }
        if collection.kind() == Kind::Config {
            let revision = match tx {
                Tx::Tenant(tx) => core_events::authz::changed(&self.emitter, tx, &context, collection.name()).await,
                Tx::PlatformFor(tx, tenant) => {
                    core_events::authz::changed_platform(&self.emitter, tx, *tenant, &context, collection.name()).await
                }
                Tx::Platform(_) => Ok(None),
            }
            .map_err(|e| WriteError::Internal(e.to_string()))?;
            pending.extend(revision);
        }
        if request.imported.is_none()
            && request
                .calculation
                .is_none_or(|calculation| calculation.emit_record_event)
        {
            pending.push(self.emit_record(tx, &context, collection, id, change, request).await?);
        }
        Ok((version, pending))
    }

    /// Stage 12 of a rollup write (spec p2/27): one `record.updated` naming the rollups. It makes
    /// no record version and leaves the parent's `updatedAt` alone.
    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn emit_rollups(
        &self,
        tx: &mut Tx<'_, '_>,
        request: &Request<'_>,
        parent: &Collection,
        id: Uuid,
        before: &Record,
        after: &Record,
        written: &[String],
    ) -> Result<PendingReceipt, WriteError> {
        let tenant = tx
            .tenant()
            .ok_or_else(|| WriteError::Internal("a rollup write needs a tenant".into()))?;
        let context = EventContext {
            correlation_id: request.correlation_id.map(str::to_owned),
            user_id: request.stamp(tenant),
            org_node: None,
        };
        let change = Change::Updated {
            before,
            after,
            written,
            written_protected: &[],
        };
        self.emit_record(tx, &context, parent, id, change, request).await
    }

    /// The `record.*` event of `change`.
    async fn emit_record(
        &self,
        tx: &mut Tx<'_, '_>,
        context: &EventContext,
        collection: &Collection,
        id: Uuid,
        change: Change<'_>,
        request: &Request<'_>,
    ) -> Result<PendingReceipt, WriteError> {
        let withheld = collection.withheld();
        let written_protected = match change {
            Change::Updated { written_protected, .. } => written_protected,
            _ => &[],
        };
        // Kn-dev spec p9/06 R36: the record's node after the write (a delete: the one it had),
        // and the one before an update that moved it.
        let (org_node, previous_org_node) = if crate::placement::places(collection) {
            let node_of = |record: &Record| {
                record
                    .get(core_model::tree::ORG_NODE_FIELD)
                    .and_then(serde_json::Value::as_str)
                    .and_then(|s| Uuid::parse_str(s).ok())
            };
            match change {
                Change::Created { record, .. } => (node_of(record), None),
                Change::Updated { before, after, .. } => (node_of(after), node_of(before)),
                Change::Deleted { before } => (node_of(before), None),
            }
        } else {
            (None, None)
        };
        let write = RecordWrite {
            collection: collection.name(),
            record_id: id,
            change: match change {
                Change::Created { record, .. } => RecordChange::Created { record },
                Change::Updated {
                    before, after, written, ..
                } => RecordChange::Updated { before, after, written },
                Change::Deleted { before } => RecordChange::Deleted { before },
            },
            withheld: &withheld,
            written_protected,
            contains_masked_fields: false,
            owner_scoped: collection.spec.owner.is_some(),
            flow_run: request.flow_run(),
            approval_request: request.approval_request(),
            bulk_job: request.bulk_job(),
            via: tx.tenant().and_then(|tenant| request.stamp_via(tenant)),
            org_node,
            previous_org_node,
        };
        Ok(match tx {
            Tx::Tenant(tx) => self.emitter.emit_record_changed(tx, context, write).await?,
            Tx::PlatformFor(tx, tenant) => {
                let payload = write.payload();
                let event = Event {
                    subject: record_subject(*tenant, collection.name())
                        .map_err(|e| WriteError::Internal(e.to_string()))?,
                    key: record_key(*tenant, collection.name(), id),
                    event_type: payload.change_type.event_type(),
                    org_node: write.org_node,
                    payload,
                };
                self.emitter
                    .emit_platform(tx, EventScope::Tenant(*tenant), context, event)
                    .await?
            }
            Tx::Platform(_) => return Err(WriteError::Internal("a tenant event needs a tenant".into())),
        })
    }
}

/// The `parents` of a `ConfigChanged`: each `MASTER_DETAIL` field and the parent id it holds.
pub(crate) fn parents(collection: &Collection, record: &Record) -> BTreeMap<String, Uuid> {
    collection
        .fields
        .iter()
        .filter(|f| f.relationship() == Some(Relationship::MasterDetail))
        .filter_map(|f| {
            let id = record.get(f.name())?.as_str()?;
            Some((f.name().to_owned(), Uuid::parse_str(id).ok()?))
        })
        .collect()
}

/// What a write did, for stages 11 and 12.
#[derive(Clone, Copy)]
enum Change<'a> {
    Created {
        record: &'a Record,
        /// The protected fields the create supplied with a value (spec p2/30 C8).
        written_protected: &'a [String],
    },
    Updated {
        before: &'a Record,
        after: &'a Record,
        written: &'a [String],
        written_protected: &'a [String],
    },
    Deleted {
        before: &'a Record,
    },
}

/// The row a write is about, locked. Below the root the write policies hide a `sharing` row without
/// an owner from the lock, though a read finds it: that one is read, so the access stage, which
/// always refuses it there, says why instead of `404` (kn-dev spec p11/02 R10, R45).
pub async fn locked(tx: &mut Tx<'_, '_>, collection: &Collection, id: Uuid) -> Result<Option<Record>, WriteError> {
    let found = store::find(tx, collection, id, true).await?;
    let hidden =
        found.is_none() && collection.sharing.is_some() && matches!(tx, Tx::Tenant(tenant) if !tenant.is_root());
    if hidden {
        return store::find(tx, collection, id, false).await;
    }
    Ok(found)
}

/// The pre-lock checks hold on the locked row: what a hook locked first is still what the row
/// names. A row that moved meanwhile answers a retryable `503`.
fn check_pre_locked(row: &Record, checks: &[crate::hooks::PreLocked]) -> Result<(), WriteError> {
    if checks
        .iter()
        .all(|check| row.get(check.attribute) == Some(&check.value))
    {
        return Ok(());
    }
    Err(WriteError::Unavailable {
        code: "DATABASE_BUSY",
        detail: "The record moved while it was locked; retry the change".into(),
        retry_after_secs: 1,
    })
}

/// The collections spec p4/02's service principal is written in: its `SERVICE` user, its service
/// profile and that profile's grant rows.
const MODULE_HOST_PRINCIPAL: [&str; 5] = [
    "users",
    "profiles",
    "profile-system-permissions",
    "profile-object-permissions",
    "profile-field-permissions",
];

/// kn-dev spec p4/03 C7: `MODULE_HOST`'s scope is closed. It writes the rows of a `moduleWrite:
/// host` type and the service principal's rows ([`MODULE_HOST_PRINCIPAL`]); any other write as
/// the module host is refused, whichever path reached the pipeline.
fn module_host_scope(actor: &Actor, collection: &Collection) -> Result<(), WriteError> {
    if *actor != Actor::Platform(PlatformWriter::MODULE_HOST) {
        return Ok(());
    }
    let host = collection.spec.module_write == Some(core_model::ModuleWrite::Host);
    if host || MODULE_HOST_PRINCIPAL.contains(&collection.name()) {
        return Ok(());
    }
    Err(WriteError::Forbidden(format!(
        "The module host does not write {}",
        collection.name()
    )))
}

/// Whether `field` is one `collection`'s `nativeWrite` lists (kn-dev spec p5/13 C24).
fn native_write_field(collection: &Collection, field: &str) -> bool {
    collection
        .spec
        .native_write
        .as_ref()
        .is_some_and(|native| native.fields.iter().any(|name| name == field))
}

/// Kn-dev spec p5/13 C24: `NATIVE_MODULE`'s scope is closed. It writes only a collection core's
/// package marks `nativeWrite`; any other write as the native module is refused, whichever path
/// reached the pipeline. Which members it may send is the internal route's check.
fn native_module_scope(actor: &Actor, collection: &Collection) -> Result<(), WriteError> {
    if *actor != Actor::Platform(PlatformWriter::NATIVE_MODULE) || collection.spec.native_write.is_some() {
        return Ok(());
    }
    Err(WriteError::Forbidden(format!(
        "A native module does not write {}",
        collection.name()
    )))
}

/// kn-dev spec p5/08 C13, C14: `CONNECTED_APPS`' scope is closed too. It writes an app's service
/// principal ([`MODULE_HOST_PRINCIPAL`]'s collections) and the app's own row (`principalId`, the
/// pruned `permissions`); any other write as it is refused.
fn connected_apps_scope(actor: &Actor, collection: &Collection) -> Result<(), WriteError> {
    if *actor != Actor::Platform(PlatformWriter::CONNECTED_APPS) {
        return Ok(());
    }
    if collection.name() == "connected-apps" || MODULE_HOST_PRINCIPAL.contains(&collection.name()) {
        return Ok(());
    }
    Err(WriteError::Forbidden(format!(
        "The connected apps writer does not write {}",
        collection.name()
    )))
}

/// Kn-dev spec p5/06 C4: `OIDC_DISCOVERY`'s scope is closed: it writes `oidc-providers` rows
/// only (their discovered fields, [`crate::actor::OIDC_DISCOVERY_FIELDS`]).
fn oidc_discovery_scope(actor: &Actor, collection: &Collection) -> Result<(), WriteError> {
    if *actor != Actor::Platform(PlatformWriter::OIDC_DISCOVERY) || collection.name() == "oidc-providers" {
        return Ok(());
    }
    Err(WriteError::Forbidden(format!(
        "The OIDC discovery writer does not write {}",
        collection.name()
    )))
}

/// Kn-dev spec p5/07: `FEDERATION`'s scope is closed: it writes `users` rows only. Which members it
/// sends is the federated-users route's. Kn-dev spec p9/09 R16, R17: it also creates an
/// `org-assignments` row (a node-bound provider's create) and updates one (its reapply's profile),
/// never deletes one.
fn federation_scope(actor: &Actor, collection: &Collection, write: Option<Write>) -> Result<(), WriteError> {
    if *actor != Actor::Platform(PlatformWriter::FEDERATION)
        || collection.name() == "users"
        || (collection.name() == "org-assignments" && write.is_some())
    {
        return Ok(());
    }
    Err(WriteError::Forbidden(format!(
        "The federation writer does not write {}",
        collection.name()
    )))
}

/// Kn-dev spec p5/11: `PORTAL_SIGNUP`'s scope is closed: it writes `users` rows only. Which members
/// it sends is the portal-signup routes'.
fn portal_signup_scope(actor: &Actor, collection: &Collection) -> Result<(), WriteError> {
    if *actor != Actor::Platform(PlatformWriter::PORTAL_SIGNUP) || collection.name() == "users" {
        return Ok(());
    }
    Err(WriteError::Forbidden(format!(
        "The portal signup writer does not write {}",
        collection.name()
    )))
}

/// Kn-dev spec p6/03 → Isolation: each sandbox writer's scope is closed. `SANDBOXES` writes the
/// parent's `sandboxes` rows, `SANDBOX_LIMITS` a sandbox's `setting-values` (which ones is
/// core-tenancy's `sandboxes`) and its `tenants` row (its edition), `SANDBOX_LIFECYCLE` a
/// sandbox's `tenants` row (its status). `SANDBOX_PROVISION` is spec p1/06's provisioning
/// transaction and holds no scope of its own.
fn sandbox_scope(actor: &Actor, collection: &Collection) -> Result<(), WriteError> {
    let allowed: &[&str] = match actor {
        Actor::Platform(writer) if *writer == PlatformWriter::SANDBOXES => &["sandboxes"],
        Actor::Platform(writer) if *writer == PlatformWriter::SANDBOX_LIMITS => &["setting-values", "tenants"],
        Actor::Platform(writer) if *writer == PlatformWriter::SANDBOX_LIFECYCLE => &["tenants"],
        _ => return Ok(()),
    };
    if allowed.contains(&collection.name()) {
        return Ok(());
    }
    Err(WriteError::Forbidden(format!(
        "The {} writer does not write {}",
        match actor {
            Actor::Platform(writer) => writer.label(),
            _ => "sandbox",
        },
        collection.name()
    )))
}

/// Kn-dev spec p6/10 C3: `API_TOOLS`' scope is closed: it writes `flow-tools` rows only (which
/// kind is [`crate::flows::ToolRules`]'s: `api-operation`).
fn api_tools_scope(actor: &Actor, collection: &Collection) -> Result<(), WriteError> {
    if *actor != Actor::Platform(PlatformWriter::API_TOOLS) || collection.name() == crate::flows::FLOW_TOOLS {
        return Ok(());
    }
    Err(WriteError::Forbidden(format!(
        "The api tools writer does not write {}",
        collection.name()
    )))
}

/// Kn-dev spec p6/09 C9: `BULK_JOBS`' scope is closed: it writes `bulk-jobs` rows only. A row of
/// the job's file is the owner's write (`Request::bulk`), never this writer's.
fn bulk_jobs_scope(actor: &Actor, collection: &Collection) -> Result<(), WriteError> {
    if *actor != Actor::Platform(PlatformWriter::BULK_JOBS) || collection.name() == "bulk-jobs" {
        return Ok(());
    }
    Err(WriteError::Forbidden(format!(
        "The bulk jobs writer does not write {}",
        collection.name()
    )))
}

/// Kn-dev spec p10/12 R17, R31: `LLM_CALLS`' scope is closed: `llm-calls` and `llm-recordings` rows only.
fn llm_calls_scope(actor: &Actor, collection: &Collection) -> Result<(), WriteError> {
    if *actor != Actor::Platform(PlatformWriter::LLM_CALLS)
        || matches!(collection.name(), "llm-calls" | "llm-recordings")
    {
        return Ok(());
    }
    Err(WriteError::Forbidden(format!(
        "The LLM calls writer does not write {}",
        collection.name()
    )))
}

/// Kn-dev spec p9/12 R49: `ORG_NODE_PURGE`'s scope is closed: `users` updates only.
fn org_node_purge_scope(actor: &Actor, collection: &Collection, update: bool) -> Result<(), WriteError> {
    if *actor != Actor::Platform(PlatformWriter::ORG_NODE_PURGE) || (update && collection.name() == "users") {
        return Ok(());
    }
    Err(WriteError::Forbidden(format!(
        "The purge writer does not write {}",
        collection.name()
    )))
}

/// Kn-dev spec p9/12 R10: `ORG_NODE_PROVISION`'s scope is closed: a provision's `setting-values`
/// rows only, never an update or a delete.
fn org_node_provision_scope(actor: &Actor, collection: &Collection, create: bool) -> Result<(), WriteError> {
    if *actor != Actor::Platform(PlatformWriter::ORG_NODE_PROVISION)
        || (create && collection.name() == "setting-values")
    {
        return Ok(());
    }
    Err(WriteError::Forbidden(format!(
        "The provision writer does not write {}",
        collection.name()
    )))
}

/// Kn-dev spec p9/07 R20: `ORG_INVITATIONS`' scope is closed: an invitation's new `users` row and
/// its `org-assignments` row only, never an update or a delete.
fn org_invitations_scope(actor: &Actor, collection: &Collection) -> Result<(), WriteError> {
    if *actor != Actor::Platform(PlatformWriter::ORG_INVITATIONS)
        || matches!(collection.name(), "users" | "org-assignments")
    {
        return Ok(());
    }
    Err(WriteError::Forbidden(format!(
        "The invitations writer does not write {}",
        collection.name()
    )))
}

#[cfg(test)]
mod tests;
