//! Hooks: code a slice binds to a collection by name, explicitly in `main()` (C21). There is
//! no discovery and no switch that turns them off. [`Hooks::build`] refuses a name that is not
//! a collection or a declared platform resource, so a typo fails startup instead of a hook
//! that silently never runs.
//!
//! Kinds, by pipeline stage (spec p1/03 → Write-pipeline contract):
//!
//! - **access** (stage 1a, create, update and delete, right after the read-only stage; spec
//!   p1/06 Users contract, spec p1/08 access stage): may refuse the caller (`403`) before any
//!   value is coerced or checked, so a refused caller learns nothing from a validation error.
//! - **normalize** (stage 6, create and update, after coercion; spec p1/06 R12): rewrite the
//!   written values into their stored form before anything checks them, e.g. a lower-cased email.
//! - **defaults** (stage 6, create): fill absent values from data, e.g. slice p1/04's
//!   `tenancy.default-tier` for `tenants.edition` (C32).
//! - **validator** (stage 8): field errors, or a refusal (`403`, C23).
//! - **pre-store** (stage 9a, create and update, after quota; kn-dev spec p5/08 C14): with the
//!   transaction and the stored row, sets system-maintained values of a record that passed every
//!   check, writing the rows they name through the pipeline first (an app's service principal),
//!   so the write's answer carries them. Its events join the write's.
//! - **rules** (stage 8a, every collection, spec p2/26): the record against the collection's
//!   validation rules, after the validators and before quota. Every actor but a platform writer.
//! - **effect** (stage 10b, spec p1/07 review 2026-11-01): after the store, in the same
//!   transaction, with the stored and the previous record.
//! - **delete guard** (before a delete): may refuse, or ask for confirmation with
//!   `409 CONFIRMATION_REQUIRED` unless the request is `confirmed` (`?confirmDestructive=true`); once every
//!   guard passed, its `prepare` deletes the rows that depend on the record (spec p1/07 C12).
//! - **delete effect** (after a delete, same transaction).
//! - **ownership** (no stage; spec p2/08 → Tree membership): whether the platform owns a row,
//!   so its provenance is `platform`. The same predicate as the type's `403`, so the two agree.
//!
//! Access, normalize, defaults, validator, pre-store and delete-guard hooks declare the stored fields they
//! read ([`StoredRead`], spec p2/24 §1): a hook can answer from a field the caller cannot see, so
//! the bundle compile closes the trigger for that caller. There is no default: a new hook states
//! its reads, and an empty answer is a reviewed statement.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use core_model::{Collection, SystemCollectionRegistry};
use core_outbox::Emitter;
use futures::future::BoxFuture;
use kn_outbox::PendingReceipt;
use serde_json::Value;
use uuid::Uuid;

use crate::actor::{Actor, UserAuthorization};
use crate::error::{FieldError, WriteError};
use crate::pipeline::Pipeline;
use crate::store::{Record, Tx};

/// What makes a hook read a stored value (spec p2/24 §1).
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Trigger {
    /// Writing this field of the hook's collection.
    Field(String),
    /// Any create.
    AnyCreate,
    /// Any update.
    AnyUpdate,
    /// A delete.
    Delete,
}

/// One stored field a hook branches on or echoes, and what triggers that read.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct StoredRead {
    /// What makes the hook read it.
    pub trigger: Trigger,
    /// The stored field's collection: a hook can read another row.
    pub collection: String,
    /// The stored field.
    pub field: String,
}

impl StoredRead {
    /// `field` of `collection`, read on `trigger`.
    pub fn new(trigger: Trigger, collection: &str, field: &str) -> Self {
        Self {
            trigger,
            collection: collection.to_owned(),
            field: field.to_owned(),
        }
    }

    /// Each of `fields` of `collection`, read on `trigger`.
    pub fn each(trigger: &Trigger, collection: &str, fields: &[&str]) -> Vec<Self> {
        fields
            .iter()
            .map(|field| Self::new(trigger.clone(), collection, field))
            .collect()
    }
}

/// What a hook sees of the write.
#[derive(Clone, Copy, Debug)]
pub struct HookContext<'a> {
    /// The collection written.
    pub collection: &'a Collection,
    /// The caller.
    pub actor: &'a Actor,
    /// Request-local verified user evidence. A user hook checks its identity against actor;
    /// missing/mismatched evidence is never a reason to elevate or bypass metadata guards.
    pub user_authorization: Option<&'a dyn UserAuthorization>,
    /// The caller's admissions; `None` for every other writer.
    pub admissions: Option<&'a crate::Admissions>,
    /// The request id, the events' `correlationId`.
    pub correlation_id: Option<&'a str>,
    /// The request's client, for an effect hook's audit event.
    pub client: Option<&'a kn_audit::Client>,
    /// The system collections, to read related rows.
    pub registry: &'a SystemCollectionRegistry,
    /// The write's emitter, for an effect hook's own events (spec p1/06: `kn.inval.principal`).
    pub emitter: &'a Emitter,
    /// The pipeline running the write: an effect hook or a delete guard writes the rows the
    /// write implies through it, with their own hooks, versions and events (spec p1/07: a new
    /// user collection's audit fields, a deleted collection's fields).
    pub pipeline: &'a Pipeline,
    /// The write is a delete of a cascade (`Request::in_cascade`): a record a `MASTER_DETAIL`
    /// chain takes with the record the caller deletes, never the caller's own write.
    pub in_cascade: bool,
    /// The write is a calculation run's result row (`Request::calculation`, kn-dev spec p10/06
    /// R5): the only write an output collection admits.
    pub calculation: bool,
    /// The write is a transfer (`Request::transferring`, kn-dev spec p11/02 R14): its route judged
    /// who may give the row to whom.
    pub transfer: bool,
    /// Reads other collections' records as the writer would (kn-dev spec p8/16 R12, p8/40 R48);
    /// `None` when no caller's scope applies.
    pub lookups: Option<crate::derive::LookupReader<'a>>,
}

/// What a write does, for an [`AccessHook`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Access {
    /// A create.
    Create,
    /// An update.
    Update,
    /// A delete.
    Delete,
}

/// Stage 1a: may refuse the write before anything else reads its values.
pub trait AccessHook: Send + Sync {
    /// `stored` on update and delete; `body` (the values as sent) on create and update.
    fn check<'a>(
        &'a self,
        context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        access: Access,
        stored: Option<&'a Record>,
        body: Option<&'a Record>,
    ) -> BoxFuture<'a, Result<(), WriteError>>;

    /// The stored fields this hook reads when bound to `collection` (spec p2/24 §1).
    fn reads(&self, collection: &Collection) -> Vec<StoredRead>;
}

/// Stage 6, create and update: rewrites written values into their stored form.
pub trait NormalizeHook: Send + Sync {
    /// Rewrites values of `body` (the attributes written); `before` on update.
    fn normalize<'a>(
        &'a self,
        context: HookContext<'a>,
        before: Option<&'a Record>,
        body: &'a mut Record,
    ) -> Result<(), WriteError>;

    /// The stored fields this hook reads when bound to `collection` (spec p2/24 §1).
    fn reads(&self, collection: &Collection) -> Vec<StoredRead>;
}

/// Stage 6: fills absent values of a created record.
pub trait DefaultsHook: Send + Sync {
    /// Sets values on `record`.
    fn fill<'a>(
        &'a self,
        context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        record: &'a mut Record,
    ) -> BoxFuture<'a, Result<(), WriteError>>;

    /// The stored fields this hook reads when bound to `collection` (spec p2/24 §1).
    fn reads(&self, collection: &Collection) -> Vec<StoredRead>;
}

/// Stage 9a, create and update: sets values of a record that passed every check.
pub trait PreStoreHook: Send + Sync {
    /// Sets values on `body` (on update the attributes written; `before` the stored row). Returns
    /// the events of the rows it wrote.
    fn before_store<'a>(
        &'a self,
        context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        before: Option<&'a Record>,
        body: &'a mut Record,
    ) -> BoxFuture<'a, Result<Vec<PendingReceipt>, WriteError>>;

    /// The stored fields this hook reads when bound to `collection` (spec p2/24 §1).
    fn reads(&self, collection: &Collection) -> Vec<StoredRead>;

    /// The fields a create stores only once its row exists (kn-dev spec p9/02 C2: a user's
    /// `profileId` is its root assignment's): the pipeline takes them out of the insert and hands
    /// their values to [`PreStoreHook::after_insert`], then reads the row again, so the answer,
    /// history and events carry what that wrote.
    fn withholds(&self) -> &'static [&'static str] {
        &[]
    }

    /// Stage 10a, a create whose body held a [`PreStoreHook::withholds`] field: writes what
    /// `withheld` names now that `stored` exists. Returns the events of the rows it wrote.
    fn after_insert<'a>(
        &'a self,
        _context: HookContext<'a>,
        _tx: &'a mut Tx<'_, '_>,
        _stored: &'a Record,
        _withheld: &'a Record,
    ) -> BoxFuture<'a, Result<Vec<PendingReceipt>, WriteError>> {
        Box::pin(async { Ok(Vec::new()) })
    }
}

/// Stage 8: checks the record to be stored.
pub trait ValidatorHook: Send + Sync {
    /// The problems with `after` (`before` on update), or a refusal.
    fn validate<'a>(
        &'a self,
        context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        before: Option<&'a Record>,
        after: &'a Record,
    ) -> BoxFuture<'a, Result<Vec<FieldError>, WriteError>>;

    /// The stored fields this hook reads when bound to `collection` (spec p2/24 §1).
    fn reads(&self, collection: &Collection) -> Vec<StoredRead>;
}

/// A `WARNING` rule that was true: the write stored the record, and its answer reports the rule
/// (spec p2/26 C1).
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub struct RuleWarning {
    /// The rule's name.
    pub rule: String,
    /// Its `errorMessage`.
    pub message: String,
    /// Its `errorField`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub field: Option<String>,
}

/// Stage 8a (spec p2/26): the rule's answer about the final merged record. Its declared reads are
/// the rules themselves, data the bundle compile reads from the definitions (spec p2/24 §1).
pub trait RuleHook: Send + Sync {
    /// The warnings for `after` (the record about to be stored), or a refusal. `create` says
    /// which write it is; `before` is the stored record of an update, `None` on a create (kn-dev
    /// spec p2/47 R18).
    fn check<'a>(
        &'a self,
        context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        create: bool,
        before: Option<&'a Record>,
        after: &'a Record,
    ) -> BoxFuture<'a, Result<Vec<RuleWarning>, WriteError>>;
}

/// What a seal rule judges (kn-dev spec p2/47 R5): the stored record, and the write against it.
#[derive(Clone, Copy, Debug)]
pub struct SealedWrite<'a> {
    /// The stored record, loaded under its row lock.
    pub before: &'a Record,
    /// The body of an update, as sent; `None` for a delete and for an admission with no body.
    pub body: Option<&'a Record>,
    /// Whether the write is a delete.
    pub delete: bool,
    /// Whether the write is an erasure (kn-dev spec p10/08 R43): an anonymizing update passes a rule
    /// that allows erasure, and a platform writer is bound like any other.
    pub erasure: bool,
    /// The override permissions an erasure's confirmer held (R43), standing for the caller's own.
    pub overrides: Option<&'a std::collections::BTreeSet<String>>,
}

/// The seal admission (kn-dev spec p2/47 R5): after the row is loaded under its lock, before the
/// stale-write check and the field stages. A refusal changes nothing; a used override returns the
/// audit event to commit with the write.
pub trait SealHook: Send + Sync {
    /// `Ok` when the write is not sealed, or the caller overrides every seal that refuses it.
    fn check<'a>(
        &'a self,
        context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        write: SealedWrite<'a>,
    ) -> BoxFuture<'a, Result<Vec<PendingReceipt>, WriteError>>;
}

/// What a transition's guard judges (kn-dev spec p10/01 R5, R16): the stored record and the record
/// as the firing would leave it.
#[derive(Clone, Copy, Debug)]
pub struct GuardedWrite<'a> {
    /// The lifecycle fired.
    pub lifecycle: &'a str,
    /// The transition fired.
    pub transition: &'a str,
    /// The stored record, loaded under its row lock: what `PRIORVALUE` reads.
    pub before: &'a Record,
    /// The merged record after the firing's own changes.
    pub after: &'a Record,
}

/// Guard answers: `(lifecycle, transition)` to whether the guard is true.
pub type GuardAnswers = BTreeMap<(String, String), bool>;

/// The lifecycle guards (kn-dev spec p10/01 R5, R16, R19, R30), bound to every collection.
pub trait LifecycleHook: Send + Sync {
    /// Stage 8a: `Ok` when the transition's guard is true; `422 TRANSITION_GUARD_FAILED` when it is
    /// false and `409 TRANSITION_GUARD_ERROR` when it cannot be evaluated.
    fn check<'a>(
        &'a self,
        context: HookContext<'a>,
        tenant: Option<kn_db::TenantId>,
        write: GuardedWrite<'a>,
    ) -> BoxFuture<'a, Result<(), WriteError>>;

    /// Each guard of `collection`'s lifecycles on the stored `record` alone (R19): `(lifecycle,
    /// transition)` to whether it is true. A guard that errors is false.
    fn guards<'a>(
        &'a self,
        collection: &'a Collection,
        tenant: Option<kn_db::TenantId>,
        record: &'a Record,
    ) -> BoxFuture<'a, Result<GuardAnswers, WriteError>>;
}

/// What stage 8a′ (kn-dev spec p8/13) judges: the write about to be stored.
#[derive(Clone, Copy, Debug)]
pub struct Applicability<'a> {
    /// The stored record on an update; `None` on a create.
    pub before: Option<&'a Record>,
    /// The body after stages 6 to 8 (defaults included on a create), without protected values.
    pub body: &'a Record,
    /// The protected fields the write supplied, by name (their values stay in their map).
    pub protected: &'a BTreeSet<String>,
    /// Whether each encrypted conditional field holds a value on the record about to be stored:
    /// the supplied value's, else the stored column's null-ness (R12). No value is opened.
    pub filled: &'a BTreeMap<String, bool>,
    /// On a create, the fields whose value came only from their field default (stage 6).
    pub defaulted: &'a BTreeSet<String>,
}

/// Stage 8a′ (kn-dev spec p8/13): after the validation rules, before quota.
pub trait ApplicabilityHook: Send + Sync {
    /// A refusal of `write`, or the defaulted fields to leave out of it: a create's default of a
    /// field that does not apply is dropped, not refused.
    fn check<'a>(
        &'a self,
        context: HookContext<'a>,
        tenant: Option<kn_db::TenantId>,
        write: Applicability<'a>,
    ) -> BoxFuture<'a, Result<BTreeSet<String>, WriteError>>;
}

/// Stage 6c (kn-dev spec p8/16): after the module before-save hooks, before validation. It sets
/// the derived values in `body` as if the caller had sent them.
pub trait DeriveHook: Send + Sync {
    /// The derived values of the write of `body` (`before` the stored record of an update).
    fn derive<'a>(
        &'a self,
        context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        request: &'a crate::pipeline::Request<'a>,
        before: Option<&'a Record>,
        body: &'a mut Record,
    ) -> BoxFuture<'a, Result<(), WriteError>>;

    /// R10: the values of `body` the writer may not supply, refused at stage 1 to 5.
    fn refused(
        &self,
        request: &crate::pipeline::Request<'_>,
        collection: &Collection,
        body: &Record,
    ) -> Vec<FieldError>;
}

/// Stage 10b: runs after the store, in the same transaction. The events it enqueues (through
/// [`HookContext::emitter`]) commit with the write.
pub trait EffectHook: Send + Sync {
    /// `stored` as written; `previous` on update. Returns the events it enqueued.
    fn after_write<'a>(
        &'a self,
        context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        previous: Option<&'a Record>,
        stored: &'a Record,
    ) -> BoxFuture<'a, Result<Vec<PendingReceipt>, WriteError>>;
}

/// Before a delete.
pub trait DeleteGuard: Send + Sync {
    /// Refuses, asks for confirmation (unless `confirmed`), or lets the delete go on.
    fn check<'a>(
        &'a self,
        context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        record: &'a Record,
        confirmed: bool,
    ) -> BoxFuture<'a, Result<(), WriteError>>;

    /// The stored fields this hook reads when bound to `collection` (spec p2/24 §1).
    fn reads(&self, collection: &Collection) -> Vec<StoredRead>;

    /// Runs once every guard's [`DeleteGuard::check`] passed, before the delete: deletes the
    /// rows that depend on `record` through [`HookContext::pipeline`], so each gets its own
    /// version and events (spec p1/07 C12: a collection's fields). Returns their events. None
    /// by default.
    fn prepare<'a>(
        &'a self,
        _context: HookContext<'a>,
        _tx: &'a mut Tx<'_, '_>,
        _record: &'a Record,
    ) -> BoxFuture<'a, Result<Vec<PendingReceipt>, WriteError>> {
        Box::pin(async { Ok(Vec::new()) })
    }
}

/// After a delete, same transaction.
pub trait DeleteEffect: Send + Sync {
    /// `deleted` as it was.
    fn after_delete<'a>(
        &'a self,
        context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        deleted: &'a Record,
    ) -> BoxFuture<'a, Result<(), WriteError>>;
}

/// Before an update or a delete locks its own row: takes the locks that must come first (spec
/// p2/32 §9.5: a `fields` row's `collection` row, so every definition write locks the collection
/// before anything else of it).
pub trait PreLockHook: Send + Sync {
    /// Locks what must precede the row `id`'s own lock. Answers a check the pipeline runs on the
    /// locked row, or `None`.
    fn lock<'a>(
        &'a self,
        context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        id: Uuid,
    ) -> BoxFuture<'a, Result<Option<PreLocked>, WriteError>>;
}

/// What a [`PreLockHook`] locked: the value `attribute` of the row must still be `value` once
/// the row itself is locked.
#[derive(Clone, Debug, PartialEq)]
pub struct PreLocked {
    /// The attribute.
    pub attribute: &'static str,
    /// Its value when the hook read it.
    pub value: Value,
}

/// The rows an [`OwnershipCheck`] may read: a loaded row of another collection by id.
pub trait Rows {
    /// The row `id` of `collection`, if loaded.
    fn get(&self, collection: &str, id: &str) -> Option<&Record>;
}

/// Whether the platform owns a row (provenance `platform`, spec p2/08 → Tree membership).
pub trait OwnershipCheck: Send + Sync {
    /// Whether `record` (stored form) is the platform's; `rows` reads the rows it depends on.
    fn platform_owned(&self, record: &Record, rows: &dyn Rows) -> bool;
}

/// The hooks of one collection, in registration order.
#[derive(Clone, Default)]
pub struct CollectionHooks {
    /// Before an update or a delete locks its row.
    pub pre_lock: Vec<(String, Arc<dyn PreLockHook>)>,
    /// Stage 1a.
    pub access: Vec<(String, Arc<dyn AccessHook>)>,
    /// Stage 6, create and update.
    pub normalizers: Vec<(String, Arc<dyn NormalizeHook>)>,
    /// Stage 6.
    pub defaults: Vec<(String, Arc<dyn DefaultsHook>)>,
    /// Stage 8.
    pub validators: Vec<(String, Arc<dyn ValidatorHook>)>,
    /// Stage 9a.
    pub pre_store: Vec<(String, Arc<dyn PreStoreHook>)>,
    /// Stage 10b.
    pub effects: Vec<(String, Arc<dyn EffectHook>)>,
    /// Before a delete.
    pub delete_guards: Vec<(String, Arc<dyn DeleteGuard>)>,
    /// After a delete.
    pub delete_effects: Vec<(String, Arc<dyn DeleteEffect>)>,
    /// Ownership checks.
    pub ownership: Vec<(String, Arc<dyn OwnershipCheck>)>,
}

/// Every hook, by collection name, and the access hooks bound to every collection.
#[derive(Clone, Default)]
pub struct Hooks {
    by_collection: BTreeMap<String, CollectionHooks>,
    /// Stage 1a hooks of every collection, system or user, run before the collection's own
    /// (spec p1/08 Q9: the permission hook).
    every: Vec<(String, Arc<dyn AccessHook>)>,
    /// Stage 8a hooks of every collection (spec p2/26), so a new write path cannot miss them.
    every_rules: Vec<(String, Arc<dyn RuleHook>)>,
    /// The seal admission of every collection (kn-dev spec p2/47).
    every_seal: Vec<(String, Arc<dyn SealHook>)>,
    /// The lifecycle guards of every collection (kn-dev spec p10/01).
    every_lifecycle: Vec<(String, Arc<dyn LifecycleHook>)>,
    /// Stage 8a′ hooks of every collection (kn-dev spec p8/13), after the rules.
    every_applicability: Vec<(String, Arc<dyn ApplicabilityHook>)>,
    /// Stage 6c hooks of every collection (kn-dev spec p8/16).
    every_derive: Vec<(String, Arc<dyn DeriveHook>)>,
    /// Delete guards of every collection (kn-dev spec p6/12 C28: a record's documents go with
    /// it), run before each collection's own; a cascade's deletes run them too.
    every_delete_guards: Vec<(String, Arc<dyn DeleteGuard>)>,
    every_effects: Vec<(String, Arc<dyn EffectHook>)>,
    /// The module-binding runtime (kn-dev spec p4/11): stages 6b and 8 and the before-delete
    /// hooks of every user collection that has bindings.
    extensions: Option<Arc<dyn crate::extensions::Extensions>>,
}

impl std::fmt::Debug for Hooks {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.debug_struct("Hooks").finish_non_exhaustive()
    }
}

static NONE: std::sync::LazyLock<CollectionHooks> = std::sync::LazyLock::new(CollectionHooks::default);

impl Hooks {
    /// Starts an explicit registration.
    pub fn builder() -> HooksBuilder {
        HooksBuilder::default()
    }

    /// The access hooks bound to every collection, in registration order.
    pub fn every_access(&self) -> &[(String, Arc<dyn AccessHook>)] {
        &self.every
    }

    /// The stage 8a hooks bound to every collection, in registration order.
    pub fn every_rules(&self) -> &[(String, Arc<dyn RuleHook>)] {
        &self.every_rules
    }

    /// The lifecycle guard hooks bound to every collection, in registration order.
    pub fn every_lifecycle(&self) -> &[(String, Arc<dyn LifecycleHook>)] {
        &self.every_lifecycle
    }

    /// The seal admission hooks bound to every collection, in registration order.
    pub fn every_seal(&self) -> &[(String, Arc<dyn SealHook>)] {
        &self.every_seal
    }

    /// The stage 8a′ hooks bound to every collection, in registration order.
    pub fn every_applicability(&self) -> &[(String, Arc<dyn ApplicabilityHook>)] {
        &self.every_applicability
    }

    /// The stage 6c hooks bound to every collection, in registration order.
    pub fn every_derive(&self) -> &[(String, Arc<dyn DeriveHook>)] {
        &self.every_derive
    }

    /// The delete guards bound to every collection, in registration order.
    /// The effect hooks bound to every collection, in registration order (run after the
    /// collection's own).
    pub fn every_effects(&self) -> &[(String, Arc<dyn EffectHook>)] {
        &self.every_effects
    }

    /// The delete guards bound to every collection, in registration order.
    pub fn every_delete_guards(&self) -> &[(String, Arc<dyn DeleteGuard>)] {
        &self.every_delete_guards
    }

    /// The module-binding runtime, when one is wired.
    pub fn extensions(&self) -> Option<&Arc<dyn crate::extensions::Extensions>> {
        self.extensions.as_ref()
    }

    /// The hooks bound to `collection`.
    pub fn of(&self, collection: &str) -> &CollectionHooks {
        self.by_collection.get(collection).unwrap_or(&NONE)
    }

    /// What the hooks bound to `collection` read, the access hooks of every collection included
    /// (spec p2/24 §1), sorted and without repeats.
    pub fn reads(&self, collection: &Collection) -> Vec<StoredRead> {
        let hooks = self.of(collection.name());
        let mut reads: Vec<StoredRead> = self
            .every
            .iter()
            .chain(&hooks.access)
            .flat_map(|(_, hook)| hook.reads(collection))
            .collect();
        reads.extend(hooks.normalizers.iter().flat_map(|(_, hook)| hook.reads(collection)));
        reads.extend(hooks.defaults.iter().flat_map(|(_, hook)| hook.reads(collection)));
        reads.extend(hooks.validators.iter().flat_map(|(_, hook)| hook.reads(collection)));
        reads.extend(hooks.pre_store.iter().flat_map(|(_, hook)| hook.reads(collection)));
        reads.extend(
            self.every_delete_guards
                .iter()
                .chain(&hooks.delete_guards)
                .flat_map(|(_, hook)| hook.reads(collection)),
        );
        reads.sort();
        reads.dedup();
        reads
    }

    /// One line per binding: `<collection> <kind> <hook name>`, in registration order (the
    /// startup snapshot of C21).
    pub fn bindings(&self) -> Vec<String> {
        let mut lines: Vec<String> = self.every.iter().map(|(n, _)| format!("* access {n}")).collect();
        lines.extend(self.every_seal.iter().map(|(n, _)| format!("* seal {n}")));
        lines.extend(self.every_rules.iter().map(|(n, _)| format!("* rules {n}")));
        lines.extend(self.every_lifecycle.iter().map(|(n, _)| format!("* lifecycle {n}")));
        lines.extend(
            self.every_applicability
                .iter()
                .map(|(n, _)| format!("* applicability {n}")),
        );
        lines.extend(self.every_derive.iter().map(|(n, _)| format!("* derive {n}")));
        lines.extend(self.every_effects.iter().map(|(n, _)| format!("* effect {n}")));
        lines.extend(
            self.every_delete_guards
                .iter()
                .map(|(n, _)| format!("* delete-guard {n}")),
        );
        if self.extensions.is_some() {
            lines.push("* extensions module-bindings".to_owned());
        }
        for (collection, hooks) in &self.by_collection {
            let mut add = |kind: &str, names: Vec<&String>| {
                lines.extend(names.into_iter().map(|n| format!("{collection} {kind} {n}")));
            };
            add("pre-lock", hooks.pre_lock.iter().map(|(n, _)| n).collect());
            add("access", hooks.access.iter().map(|(n, _)| n).collect());
            add("normalize", hooks.normalizers.iter().map(|(n, _)| n).collect());
            add("defaults", hooks.defaults.iter().map(|(n, _)| n).collect());
            add("validator", hooks.validators.iter().map(|(n, _)| n).collect());
            add("pre-store", hooks.pre_store.iter().map(|(n, _)| n).collect());
            add("effect", hooks.effects.iter().map(|(n, _)| n).collect());
            add("delete-guard", hooks.delete_guards.iter().map(|(n, _)| n).collect());
            add("delete-effect", hooks.delete_effects.iter().map(|(n, _)| n).collect());
            add("ownership", hooks.ownership.iter().map(|(n, _)| n).collect());
        }
        lines
    }
}

/// Collects bindings; [`HooksBuilder::build`] checks the names.
#[derive(Default)]
pub struct HooksBuilder {
    hooks: Hooks,
}

impl HooksBuilder {
    fn entry(&mut self, collection: &str) -> &mut CollectionHooks {
        self.hooks.by_collection.entry(collection.to_owned()).or_default()
    }

    /// Binds a pre-lock hook named `name` to `collection`.
    #[must_use]
    pub fn pre_lock(mut self, collection: &str, name: &str, hook: Arc<dyn PreLockHook>) -> Self {
        self.entry(collection).pre_lock.push((name.to_owned(), hook));
        self
    }

    /// Binds an access hook named `name` to `collection`.
    #[must_use]
    pub fn access(mut self, collection: &str, name: &str, hook: Arc<dyn AccessHook>) -> Self {
        self.entry(collection).access.push((name.to_owned(), hook));
        self
    }

    /// Binds an access hook named `name` to every collection, system or user: it runs before
    /// each collection's own access hooks.
    #[must_use]
    pub fn access_every(mut self, name: &str, hook: Arc<dyn AccessHook>) -> Self {
        self.hooks.every.push((name.to_owned(), hook));
        self
    }

    /// Binds a lifecycle guard hook named `name` to every collection (kn-dev spec p10/01).
    pub fn lifecycle_every(mut self, name: &str, hook: Arc<dyn LifecycleHook>) -> Self {
        self.hooks.every_lifecycle.push((name.to_owned(), hook));
        self
    }

    /// Binds a seal admission hook named `name` to every collection (kn-dev spec p2/47).
    #[must_use]
    pub fn seal_every(mut self, name: &str, hook: Arc<dyn SealHook>) -> Self {
        self.hooks.every_seal.push((name.to_owned(), hook));
        self
    }

    /// Binds a stage 8a hook named `name` to every collection.
    #[must_use]
    pub fn rules_every(mut self, name: &str, hook: Arc<dyn RuleHook>) -> Self {
        self.hooks.every_rules.push((name.to_owned(), hook));
        self
    }

    /// Binds a stage 8a′ hook named `name` to every collection (kn-dev spec p8/13).
    #[must_use]
    pub fn applicability_every(mut self, name: &str, hook: Arc<dyn ApplicabilityHook>) -> Self {
        self.hooks.every_applicability.push((name.to_owned(), hook));
        self
    }

    /// Binds a stage 6c hook named `name` to every collection (kn-dev spec p8/16).
    #[must_use]
    pub fn derive_every(mut self, name: &str, hook: Arc<dyn DeriveHook>) -> Self {
        self.hooks.every_derive.push((name.to_owned(), hook));
        self
    }

    /// Binds a delete guard named `name` to every collection, system or user: it runs before
    /// each collection's own delete guards.
    #[must_use]
    pub fn delete_guard_every(mut self, name: &str, hook: Arc<dyn DeleteGuard>) -> Self {
        self.hooks.every_delete_guards.push((name.to_owned(), hook));
        self
    }

    /// Wires the module-binding runtime (kn-dev spec p4/11) to every user collection.
    #[must_use]
    pub fn extensions(mut self, runtime: Arc<dyn crate::extensions::Extensions>) -> Self {
        self.hooks.extensions = Some(runtime);
        self
    }

    /// Binds a normalize hook named `name` to `collection`.
    #[must_use]
    pub fn normalize(mut self, collection: &str, name: &str, hook: Arc<dyn NormalizeHook>) -> Self {
        self.entry(collection).normalizers.push((name.to_owned(), hook));
        self
    }

    /// Binds a defaults hook named `name` to `collection`.
    #[must_use]
    pub fn defaults(mut self, collection: &str, name: &str, hook: Arc<dyn DefaultsHook>) -> Self {
        self.entry(collection).defaults.push((name.to_owned(), hook));
        self
    }

    /// Binds a pre-store hook named `name` to `collection` (stage 9a).
    #[must_use]
    pub fn pre_store(mut self, collection: &str, name: &str, hook: Arc<dyn PreStoreHook>) -> Self {
        self.entry(collection).pre_store.push((name.to_owned(), hook));
        self
    }

    /// Binds a validator hook.
    #[must_use]
    pub fn validator(mut self, collection: &str, name: &str, hook: Arc<dyn ValidatorHook>) -> Self {
        self.entry(collection).validators.push((name.to_owned(), hook));
        self
    }

    /// Binds an effect hook.
    #[must_use]
    pub fn effect(mut self, collection: &str, name: &str, hook: Arc<dyn EffectHook>) -> Self {
        self.entry(collection).effects.push((name.to_owned(), hook));
        self
    }

    /// Binds an effect hook named `name` to every collection: it runs after each collection's own
    /// effect hooks, in the write's transaction.
    #[must_use]
    pub fn effect_every(mut self, name: &str, hook: Arc<dyn EffectHook>) -> Self {
        self.hooks.every_effects.push((name.to_owned(), hook));
        self
    }

    /// Binds a delete guard.
    #[must_use]
    pub fn delete_guard(mut self, collection: &str, name: &str, hook: Arc<dyn DeleteGuard>) -> Self {
        self.entry(collection).delete_guards.push((name.to_owned(), hook));
        self
    }

    /// Binds a delete effect.
    #[must_use]
    pub fn delete_effect(mut self, collection: &str, name: &str, hook: Arc<dyn DeleteEffect>) -> Self {
        self.entry(collection).delete_effects.push((name.to_owned(), hook));
        self
    }

    /// Binds an ownership check.
    #[must_use]
    pub fn ownership(mut self, collection: &str, name: &str, hook: Arc<dyn OwnershipCheck>) -> Self {
        self.entry(collection).ownership.push((name.to_owned(), hook));
        self
    }

    /// The hooks, if every bound name is in `known` (collections and declared platform
    /// resources); else every unknown name (C21).
    pub fn build(self, known: &dyn Fn(&str) -> bool) -> Result<Hooks, Vec<String>> {
        let unknown: Vec<String> = self
            .hooks
            .by_collection
            .keys()
            .filter(|name| !known(name))
            .map(|name| format!("hook bound to {name}, which is neither a collection nor a platform resource"))
            .collect();
        if unknown.is_empty() {
            Ok(self.hooks)
        } else {
            Err(unknown)
        }
    }
}

/// Whether `name` is a collection or a declared platform resource of `registry`: the names a
/// hook or a `ConfigChanged` handler may bind to (C21).
pub fn is_bindable(registry: &SystemCollectionRegistry, name: &str) -> bool {
    registry.get(name).is_some() || registry.platform_resource(name).is_some()
}
