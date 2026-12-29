//! Derived values (kn-dev spec p8/16): a field's `derive`, a formula over its record with named
//! one-hop lookups of a field of the record a reference points to.
//!
//! - The `fields` validator [`Rules`] checks a derivation at save (R1–R5): it compiles with the
//!   collection's schema plus one identifier per lookup, typed as its target field; its type must
//!   coerce to the field's storage type; a lookup reads a single-valued, non-polymorphic reference
//!   and an active target field; nothing it reads is encrypted or the field itself; derivations,
//!   formula sources and lookup references form no cycle; and only a stored field of a tenant's own
//!   collection takes one. A change to another field must leave every derivation valid.
//! - A field a derivation reads, in its own collection or a lookup's target, cannot be deleted or
//!   deactivated while it stands (R6): [`Rules`] is also a `fields` delete guard, and
//!   [`crate::formulas::reference_edges`] gives the same-collection reads restrict edges.
//! - Write stage 6c ([`Pipeline::derive`](crate::pipeline::Pipeline)) stores the values (R8–R16):
//!   every derived field on create, and on update those whose sources the write supplies, in
//!   dependency order, on the merged record. A lookup reads its target with the writer's read
//!   scope ([`LookupScope`]); a writer who may not read a source cannot derive from it (R14).
//!
//! A derivation is part of its collection's definition: a `fields` write bumps the definition
//! version and emits `ConfigChanged` (R7), and the compiled plan is held by that version and the
//! versions of the lookups' targets, so a write compiles nothing.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::{Arc, Mutex, PoisonError};

use core_catalogs::{Relationship, StorageType};
use core_formula::{CompiledFormula, Diagnostic, Environment, FieldType, Limits, ValueType};
use core_model::{Collection, DeriveSpec, Field};
use core_storage::definition::{self, UserCollection};
use futures::{FutureExt as _, future::BoxFuture};
use kn_db::TenantTx;
use kn_settings::Settings;
use serde_json::{Map, Value, json};
use uuid::Uuid;

use crate::actor::{Actor, PlatformWriter};
use crate::definitions::{flag, tenant_tx, text, uuid};
use crate::error::{DerivedError, FieldError, VALIDATION_FAILED, WriteError};
use crate::formulas::{CollectionFormulas, FormulaOptions};
use crate::hooks::{DeleteGuard, DeriveHook, HookContext, HooksBuilder, StoredRead, Trigger, ValidatorHook};
use crate::pipeline::Request;
use crate::related::is_path;
use crate::store::{self, Record, Tx};

/// The hook name in the binding snapshot.
pub const NAME: &str = "derive";
/// The attribute of a `fields` row.
pub const ATTRIBUTE: &str = "derive";
/// `422`: a derivation failed at run time (R13).
pub const DERIVED_VALUE_ERROR: &str = "DERIVED_VALUE_ERROR";
/// `403`'s `meta.reason`: the writer may not read a source (R14).
pub const SOURCE_HIDDEN: &str = "derivedSourceHidden";
/// R10's detail.
pub const COMPUTED_DETAIL: &str = "A derived field's value is the server's; it cannot be supplied";
/// The diagnostic of a derivation that reads its own field (R3).
pub const SELF_REFERENCE: &str = "SELF_REFERENCE";
/// The diagnostic of a derivation that reads an encrypted field (R3).
pub const PROTECTED_FIELD: &str = "PROTECTED_FIELD";
/// The most lookups of one derivation (`derive.v1`).
pub const MAX_LOOKUPS: usize = 10;
/// The plans a process holds before it starts over (see [`crate::rules`]).
const MAX_PLANS: usize = 4096;

fn diagnostic(code: &str, message: &str) -> Diagnostic {
    Diagnostic {
        code: code.to_owned(),
        message: message.to_owned(),
        position: None,
    }
}

/// The `derive` attribute of a `fields` row, when it holds one that parses.
pub fn attribute(record: &Record) -> Option<DeriveSpec> {
    record
        .get(ATTRIBUTE)
        .filter(|value| !value.is_null())
        .and_then(|value| serde_json::from_value(value.clone()).ok())
}

/// Whether `request`'s writer derives (R16): every writer but the platform's purposes stage 8a
/// skips (imports and migrations carry stored values) and a cascade's lookup clear. Flow writes
/// and approval field updates derive.
pub fn runs_for(request: &Request<'_>) -> bool {
    let platform = matches!(request.actor, Actor::Platform(writer) if *writer != PlatformWriter::APPROVALS);
    !platform && !request.skips_rules()
}

/// What a lookup may read for the writer (R12, R14): the decision a `GET /api/{target}/{id}` by
/// that writer would make. The record entry implements it for its caller (core-api); a writer
/// without one reads as the platform.
pub trait LookupScope: Send + Sync {
    /// The fields of `collection` the writer may not read; `None` when it may not read the
    /// collection at all.
    fn hidden<'a>(
        &'a self,
        tx: &'a mut TenantTx<'_>,
        collection: &'a str,
    ) -> BoxFuture<'a, Result<Option<BTreeSet<String>>, WriteError>>;

    /// Whether the writer may read record `id` of `collection`.
    fn readable<'a>(
        &'a self,
        tx: &'a mut TenantTx<'_>,
        collection: &'a str,
        id: Uuid,
    ) -> BoxFuture<'a, Result<bool, WriteError>>;
}

/// A [`LookupScope`] on a [`Request`].
#[derive(Clone, Copy)]
pub struct LookupReader<'a>(pub &'a dyn LookupScope);

impl std::fmt::Debug for LookupReader<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("LookupReader")
    }
}

/// The logical type a lookup of `field` reads as: its type, nullable (a blank reference).
fn lookup_type(field: &Field) -> FieldType {
    FieldType {
        value_type: CollectionFormulas::logical_type(field),
        nullable: true,
    }
}

/// Whether a result of `inferred` coerces to `field`'s storage type (R1).
fn coerces(inferred: ValueType, field: &Field) -> bool {
    if inferred == ValueType::Null {
        return true;
    }
    if field.entry.codec.is_some() {
        return false;
    }
    match field.storage() {
        StorageType::String | StorageType::Text | StorageType::Uuid | StorageType::Reference => {
            inferred == ValueType::Text
        }
        StorageType::Integer | StorageType::Float | StorageType::Decimal => inferred == ValueType::Number,
        StorageType::Boolean => inferred == ValueType::Boolean,
        StorageType::Date => inferred == ValueType::Date,
        StorageType::Datetime => matches!(inferred, ValueType::Datetime | ValueType::Date),
        StorageType::Json => true,
        // Spec p10/03 R23: a derive into a MONEY field has an expression of type MONEY. The
        // `CONVERT` inside it freezes the rate of the write.
        StorageType::Money => inferred == ValueType::Money,
        StorageType::Bytes | StorageType::Vector => false,
    }
}

/// Whether `field` may hold a derivation at all (R5): a stored, single-valued field of a user
/// collection that the platform does not write.
fn takes_derive(field: &Field) -> bool {
    !field.entry.computed
        && !field.spec.system_maintained
        && !field.spec.encrypted
        && !field.audit
        && field.companion_of.is_none()
        && !field.config().many
        && field.spec.formula.is_none()
        && field.spec.rollup.is_none()
        && field.spec.auto_number.is_none()
}

/// The collections a lookup of `collection` may read, resolved: by name.
pub type Targets = BTreeMap<String, Collection>;

/// One lookup, checked.
#[derive(Clone, Debug)]
struct Lookup {
    /// Its name: an identifier of the expression.
    name: String,
    /// The reference field of the collection.
    reference: String,
    /// The reference's target collection.
    target: String,
    /// The target field.
    field: String,
}

/// Why a derivation does not stand (R1–R4).
#[derive(Debug, PartialEq)]
pub(crate) enum Problem {
    /// R1, R3: `FORMULA_INVALID` with the diagnostic.
    Invalid(Diagnostic),
    /// R2: a lookup, by name, and why.
    Lookup(String, String),
    /// R4: the cycle's path.
    Cycle(Vec<String>),
}

/// The lookups of `spec` on `collection`, checked (R2, R3): each with its target.
fn lookups(collection: &Collection, spec: &DeriveSpec, targets: &Targets) -> Result<Vec<Lookup>, Problem> {
    if spec.lookups.len() > MAX_LOOKUPS {
        return Err(Problem::Invalid(diagnostic(
            "LIMIT",
            "A derivation has at most 10 lookups",
        )));
    }
    let mut found = Vec::new();
    for (name, lookup) in &spec.lookups {
        let refuse = |why: &str| Problem::Lookup(name.clone(), why.to_owned());
        let identifier = name.chars().next().is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
            && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
        if !identifier {
            return Err(refuse("A lookup name is a field identifier"));
        }
        if collection.field(name).is_some() {
            return Err(refuse("A lookup name names no field of the collection"));
        }
        let Some(reference) = collection.field(&lookup.reference) else {
            return Err(refuse("The lookup's reference is not a field of the collection"));
        };
        let single = matches!(
            reference.relationship(),
            Some(Relationship::Lookup | Relationship::MasterDetail)
        ) && !reference.config().many;
        let Some(target) = reference
            .target()
            .filter(|_| single && reference.type_field().is_none())
        else {
            return Err(refuse(
                "A lookup's reference is a single-valued, non-polymorphic LOOKUP or MASTER_DETAIL field",
            ));
        };
        let Some(collection) = targets.get(target) else {
            return Err(refuse("The lookup's reference target is not an active collection"));
        };
        let Some(field) = collection.field(&lookup.field).filter(|f| f.companion_of.is_none()) else {
            return Err(refuse(
                "The lookup's field is not an active field of the reference's target",
            ));
        };
        // R3: never an encrypted field, directly or through a formula.
        if field.spec.encrypted || reads_encrypted(collection, field.name()) {
            return Err(Problem::Invalid(diagnostic(
                PROTECTED_FIELD,
                "A derivation cannot read a protected field",
            )));
        }
        // Kn-dev spec p8/40 R49: a lookup reads one row, never what that row's formula reads.
        if field.spec.formula.is_some() && reads_related(collection, field.name()) {
            return Err(Problem::Invalid(diagnostic(
                core_formula::RELATED_UNAVAILABLE,
                "A lookup cannot read a formula field that reads a related record",
            )));
        }
        found.push(Lookup {
            name: name.clone(),
            reference: lookup.reference.clone(),
            target: target.to_owned(),
            field: lookup.field.clone(),
        });
    }
    Ok(found)
}

/// Whether formula field `name` of `collection` reads an encrypted field.
fn reads_encrypted(collection: &Collection, name: &str) -> bool {
    let Ok(formulas) = CollectionFormulas::compile(collection, crate::rules::stored_limits()) else {
        return false;
    };
    formulas
        .closure_of(name)
        .iter()
        .any(|read| collection.field(read).is_some_and(|f| f.spec.encrypted))
}

/// Whether formula field `name` of `collection` reads a path, directly or through others.
pub fn reads_related(collection: &Collection, name: &str) -> bool {
    CollectionFormulas::compile(collection, crate::rules::stored_limits())
        .is_ok_and(|formulas| formulas.path_readers().contains(name))
}

/// The own field a name an expression reads stands for: itself, or a path's first reference
/// (kn-dev spec p8/40 R49), which is a source of the derivation as a lookup's reference is.
fn source_of(read: &str) -> &str {
    read.split('.').next().unwrap_or(read)
}

/// `formulas` with one input per lookup, typed as its target field.
fn with_lookups(formulas: &CollectionFormulas, lookups: &[Lookup], targets: &Targets) -> CollectionFormulas {
    let inputs = lookups
        .iter()
        .filter_map(|lookup| {
            let field = targets.get(&lookup.target)?.field(&lookup.field)?;
            Some((lookup.name.clone(), lookup_type(field)))
        })
        .collect();
    formulas.clone().with_inputs(inputs)
}

/// The derivation of `field`, compiled (R1, R3): its program and every field of the collection it
/// reads, through formula sources.
fn compiled(
    collection: &Collection,
    formulas: &CollectionFormulas,
    field: &Field,
    spec: &DeriveSpec,
    targets: &Targets,
    limits: Limits,
) -> Result<(CompiledFormula, Vec<Lookup>, BTreeSet<String>), Problem> {
    let lookups = lookups(collection, spec, targets)?;
    let scoped = with_lookups(formulas, &lookups, targets);
    // A derivation is a server surface (kn-dev spec p10/05 R8): it may read reference data.
    let program = scoped
        .compile_derive_expression(&spec.expression, limits)
        .map_err(Problem::Invalid)?;
    if !coerces(program.inferred_type(), field) {
        return Err(Problem::Invalid(diagnostic(
            "RETURN_TYPE",
            "A derivation's result must coerce to the field's type",
        )));
    }
    let names: BTreeSet<&str> = lookups.iter().map(|l| l.name.as_str()).collect();
    let reads: BTreeSet<String> = scoped
        .closure(&program)
        .into_iter()
        .filter(|read| !names.contains(read.as_str()))
        .collect();
    if reads.iter().any(|read| source_of(read) == field.name()) || lookups.iter().any(|l| l.reference == field.name()) {
        return Err(Problem::Invalid(diagnostic(
            SELF_REFERENCE,
            "A derivation cannot read its own field",
        )));
    }
    if reads
        .iter()
        .any(|name| collection.field(name).is_some_and(|f| f.spec.encrypted))
    {
        return Err(Problem::Invalid(diagnostic(
            PROTECTED_FIELD,
            "A derivation cannot read a protected field",
        )));
    }
    // Only the lookups the expression names are read.
    let used: BTreeSet<&String> = program.field_refs().iter().collect();
    let lookups = lookups.into_iter().filter(|l| used.contains(&l.name)).collect();
    Ok((program, lookups, reads))
}

/// The direct reads of each derivation (its expression's fields and its lookups' references) and
/// of each formula field: the edges R4 looks for a cycle in.
fn edges(
    collection: &Collection,
    formulas: &CollectionFormulas,
    targets: &Targets,
    limits: Limits,
) -> BTreeMap<String, Vec<String>> {
    let mut edges: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for field in &collection.fields {
        let name = field.name();
        if let Some(program) = formulas.get(name) {
            edges
                .entry(name.to_owned())
                .or_default()
                .extend(program.field_refs().iter().map(|read| source_of(read).to_owned()));
        }
        let Some(spec) = &field.derive else { continue };
        let found = lookups(collection, spec, targets).unwrap_or_default();
        let scoped = with_lookups(formulas, &found, targets);
        let entry = edges.entry(name.to_owned()).or_default();
        entry.extend(spec.lookups.values().map(|l| l.reference.clone()));
        if let Ok(program) = scoped.compile_derive_expression(&spec.expression, limits) {
            entry.extend(
                program
                    .field_refs()
                    .iter()
                    .filter(|read| !spec.lookups.contains_key(*read))
                    .map(|read| source_of(read).to_owned()),
            );
        }
    }
    edges
}

/// A cycle through `start` in `edges`, as the path `start → … → start` (R4).
fn cycle_through(edges: &BTreeMap<String, Vec<String>>, start: &str) -> Option<Vec<String>> {
    fn walk(
        edges: &BTreeMap<String, Vec<String>>,
        start: &str,
        at: &str,
        path: &mut Vec<String>,
        seen: &mut BTreeSet<String>,
    ) -> bool {
        for next in edges.get(at).into_iter().flatten() {
            if next == start {
                path.push(next.clone());
                return true;
            }
            if seen.insert(next.clone()) {
                path.push(next.clone());
                if walk(edges, start, next, path, seen) {
                    return true;
                }
                path.pop();
            }
        }
        false
    }
    let mut path = vec![start.to_owned()];
    let mut seen = BTreeSet::new();
    walk(edges, start, start, &mut path, &mut seen).then_some(path)
}

/// The problem of the derivation of `field`, if any: `collection` is the prospective definition
/// and `targets` the collections its references point at.
pub(crate) fn problem(
    collection: &Collection,
    formulas: &CollectionFormulas,
    field: &Field,
    targets: &Targets,
    limits: Limits,
) -> Option<Problem> {
    let spec = field.derive.as_ref()?;
    if let Err(problem) = compiled(collection, formulas, field, spec, targets, limits) {
        return Some(problem);
    }
    cycle_through(&edges(collection, formulas, targets, limits), field.name()).map(Problem::Cycle)
}

/// The error object of `problem`.
fn refusal(problem: Problem) -> FieldError {
    match problem {
        Problem::Invalid(diagnostic) => {
            crate::rules::invalid(ATTRIBUTE, "The field's derivation is invalid", &[diagnostic])
        }
        Problem::Lookup(name, why) => FieldError::new(&format!("{ATTRIBUTE}/lookups/{name}"), VALIDATION_FAILED, why),
        Problem::Cycle(path) => FieldError::new(
            ATTRIBUTE,
            VALIDATION_FAILED,
            format!("Derived values form a cycle: {}", path.join(" → ")),
        ),
    }
}

/// What a derivation of `collection` reads (R14, R18): for each derived field, the fields of its
/// own collection (through formula sources, its references included) and, per target collection,
/// the lookups' fields. `None` for a field whose derivation does not compile, which a caller
/// treats as reading everything.
pub fn reads(collection: &Collection, targets: &Targets) -> BTreeMap<String, Option<Sources>> {
    let limits = crate::rules::stored_limits();
    let formulas = CollectionFormulas::compile(collection, limits).ok();
    collection
        .fields
        .iter()
        .filter_map(|field| {
            let spec = field.derive.as_ref()?;
            let sources = formulas.as_ref().and_then(|formulas| {
                let (_, lookups, mut own) = compiled(collection, formulas, field, spec, targets, limits).ok()?;
                own.extend(spec.lookups.values().map(|l| l.reference.clone()));
                let mut foreign: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
                // Kn-dev spec p8/40 R49: a path's first reference is the collection's own source,
                // the rest of it is read where it stands.
                let paths: Vec<String> = own.iter().filter(|read| is_path(read)).cloned().collect();
                for path in paths {
                    own.remove(&path);
                    own.insert(source_of(&path).to_owned());
                    for (target, read) in formulas.related().steps(&path)?.into_iter().skip(1) {
                        foreign.entry(target).or_default().insert(read);
                    }
                }
                for lookup in lookups {
                    foreign.entry(lookup.target).or_default().insert(lookup.field);
                }
                Some(Sources { own, foreign })
            });
            Some((field.name().to_owned(), sources))
        })
        .collect()
}

/// The sources of one derivation.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Sources {
    /// Fields of its own collection: what its expression reads through formula sources, and its
    /// lookups' references.
    pub own: BTreeSet<String>,
    /// Per target collection, the fields its lookups read.
    pub foreign: BTreeMap<String, BTreeSet<String>>,
}

/// The collections `collection`'s lookups point at, resolved in `tx` (a system collection from the
/// registry, a user collection from its definition). A target that is gone is left out.
pub async fn targets(
    tx: &mut Tx<'_, '_>,
    registry: &core_model::SystemCollectionRegistry,
    collection: &Collection,
) -> Result<Targets, WriteError> {
    let names: BTreeSet<&str> = collection
        .fields
        .iter()
        .filter_map(|field| field.derive.as_ref())
        .flat_map(|spec| spec.lookups.values())
        .filter_map(|lookup| collection.field(&lookup.reference).and_then(Field::target))
        .collect();
    let mut targets = Targets::new();
    let mut catalog = None;
    for name in names {
        if name == collection.name() {
            targets.insert(name.to_owned(), collection.clone());
            continue;
        }
        if let Some(system) = registry.get(name) {
            targets.insert(name.to_owned(), system.clone());
            continue;
        }
        if !matches!(tx, Tx::Tenant(_)) {
            continue;
        }
        let Some(mut user) = definition::load_by_name(tenant_tx(tx)?, name, false)
            .await?
            .filter(|user| user.active)
        else {
            continue;
        };
        if catalog.is_none() {
            catalog = Some(crate::fields::tenant_catalog(registry, tx).await?);
        }
        user.field_types = catalog.iter().flat_map(|c| c.entries().cloned()).collect();
        if let Ok(resolved) = user.resolve(registry) {
            targets.insert(name.to_owned(), resolved);
        }
    }
    Ok(targets)
}

/// One derived field, compiled.
#[derive(Debug)]
struct Derivation {
    /// The field.
    field: String,
    /// Its expression's private root.
    root: String,
    /// `editable` (R10).
    editable: bool,
    /// `immutable` (R11): derived on create only.
    immutable: bool,
    /// The fields of its collection it reads, through formula sources (R8).
    reads: BTreeSet<String>,
    /// Its lookups' references (R8).
    references: BTreeSet<String>,
    /// The lookups its expression names.
    lookups: Vec<Lookup>,
    /// The paths it reads, through formula sources (kn-dev spec p8/40 R49).
    paths: BTreeSet<String>,
}

impl Derivation {
    /// Whether a write that supplies `supplied` supplies one of its sources (R8).
    fn supplied_by(&self, supplied: &BTreeSet<String>) -> bool {
        self.reads
            .iter()
            .chain(&self.references)
            .any(|name| supplied.contains(name))
    }
}

/// One version of a collection's derivations, compiled.
#[derive(Debug)]
struct Plan {
    formulas: CollectionFormulas,
    /// In dependency order (R9).
    derivations: Vec<Derivation>,
    /// The target formulas a lookup of a formula field evaluates, by target.
    target_formulas: BTreeMap<String, CollectionFormulas>,
}

/// A derivation that cannot run: `422 DERIVED_VALUE_ERROR` (R13, R15).
fn failure(field: &str, hidden: bool, code: &str) -> WriteError {
    let mut meta = Map::new();
    if !hidden {
        meta.insert("field".to_owned(), json!(field));
    }
    meta.insert("diagnostic".to_owned(), json!(code));
    WriteError::Derived(Box::new(DerivedError {
        status: 422,
        code: DERIVED_VALUE_ERROR,
        detail: if hidden {
            "A derived value could not be computed".to_owned()
        } else {
            format!("The derived value of '{field}' could not be computed")
        },
        field: (!hidden).then(|| field.to_owned()),
        meta,
    }))
}

/// R14's refusal of `field`.
fn source_hidden(field: &str, hidden: bool) -> WriteError {
    WriteError::Derived(Box::new(DerivedError {
        status: 403,
        code: "FORBIDDEN",
        detail: "The write would derive a value from a source the caller cannot read".to_owned(),
        field: (!hidden).then(|| field.to_owned()),
        meta: Map::from_iter([("reason".to_owned(), json!(SOURCE_HIDDEN))]),
    }))
}

impl Plan {
    fn compile(collection: &Collection, targets: &Targets) -> Result<Self, (String, String)> {
        let limits = crate::rules::stored_limits();
        let formulas = CollectionFormulas::compile(collection, limits)
            .map_err(|problems| (String::new(), format!("{} formula problem(s)", problems.len())))?;
        let mut roots = Vec::new();
        let mut found = Vec::new();
        let mut inputs = Vec::new();
        for (index, field) in collection.fields.iter().enumerate() {
            let Some(spec) = &field.derive else { continue };
            let (program, lookups, reads) = compiled(collection, &formulas, field, spec, targets, limits)
                .map_err(|problem| (field.name().to_owned(), format!("{problem:?}")))?;
            for lookup in &lookups {
                if let Some(target) = targets.get(&lookup.target).and_then(|t| t.field(&lookup.field)) {
                    inputs.push((lookup.name.clone(), lookup_type(target)));
                }
            }
            let mut root = format!("_kn_derive_{index}");
            while formulas.schema().contains_key(&root) || spec.lookups.contains_key(&root) {
                root.push('_');
            }
            let inferred = program.inferred_type();
            let (paths, reads): (BTreeSet<String>, BTreeSet<String>) = reads.into_iter().partition(|r| is_path(r));
            let references = spec
                .lookups
                .values()
                .map(|l| l.reference.clone())
                .chain(paths.iter().map(|path| source_of(path).to_owned()))
                .collect();
            roots.push((root.clone(), program, inferred));
            found.push(Derivation {
                field: field.name().to_owned(),
                root,
                editable: spec.editable,
                immutable: collection.is_immutable(field.name()),
                reads,
                references,
                lookups,
                paths,
            });
        }
        let derivations = order(found).map_err(|field| (field, "a cycle".to_owned()))?;
        let mut target_formulas = BTreeMap::new();
        for derivation in &derivations {
            for lookup in &derivation.lookups {
                let Some(target) = targets.get(&lookup.target) else {
                    continue;
                };
                if target.field(&lookup.field).is_some_and(|f| f.spec.formula.is_some())
                    && !target_formulas.contains_key(&lookup.target)
                    && let Ok(compiled) = CollectionFormulas::compile(target, limits)
                {
                    target_formulas.insert(lookup.target.clone(), compiled);
                }
            }
        }
        Ok(Self {
            formulas: formulas.with_inputs(inputs).with_typed_roots(roots),
            derivations,
            target_formulas,
        })
    }
}

/// `derivations` in dependency order (R9): one that reads another, directly, through a formula or
/// as a lookup's reference, comes after it. `Err` names a field on a cycle.
fn order(mut derivations: Vec<Derivation>) -> Result<Vec<Derivation>, String> {
    let names: BTreeSet<String> = derivations.iter().map(|d| d.field.clone()).collect();
    let mut done: BTreeSet<String> = BTreeSet::new();
    let mut ordered = Vec::new();
    while !derivations.is_empty() {
        let ready = derivations.iter().position(|d| {
            d.reads
                .iter()
                .chain(&d.references)
                .all(|read| !names.contains(read) || done.contains(read) || *read == d.field)
        });
        let Some(index) = ready else {
            return Err(derivations[0].field.clone());
        };
        let next = derivations.remove(index);
        done.insert(next.field.clone());
        ordered.push(next);
    }
    Ok(ordered)
}

/// The derivations of `plan` a write runs (R8, R10, R11), in order: on a create every one the body
/// does not supply as an editable override; on an update every one whose sources the body, or an
/// earlier derivation of this write, supplies, unless it is `immutable` or the body supplies the
/// editable field itself.
fn running<'p>(plan: &'p Plan, create: bool, body: &Record) -> Vec<&'p Derivation> {
    let mut supplied: BTreeSet<String> = body.keys().cloned().collect();
    let mut running = Vec::new();
    for derivation in &plan.derivations {
        let overridden = derivation.editable && body.contains_key(&derivation.field);
        let runs = if create {
            !overridden
        } else {
            !overridden && !derivation.immutable && derivation.supplied_by(&supplied)
        };
        if runs {
            supplied.insert(derivation.field.clone());
            running.push(derivation);
        }
    }
    running
}

/// The value of `derivation` on the merged record `after` with its lookups' `inputs` (R9),
/// coerced to its field's storage type; `Err` the runtime diagnostic's code (R13).
fn value(
    plan: &Plan,
    collection: &Collection,
    derivation: &Derivation,
    after: &Record,
    inputs: Map<String, Value>,
    environment: &Environment,
    limits: Limits,
) -> Result<Value, String> {
    let mut record = after.clone();
    record.extend(inputs);
    let requested = BTreeSet::from([derivation.root.clone()]);
    let mut results = plan
        .formulas
        .evaluate(&record, Some(&requested), |_| true, environment, limits);
    if let Some(error) = results.errors.remove(&derivation.root) {
        return Err(error.code);
    }
    let value = results.values.remove(&derivation.root).unwrap_or(Value::Null);
    Ok(match collection.field(&derivation.field) {
        Some(field) => field.coerce(value),
        None => value,
    })
}

/// R14 in the derived fields' own collection: a running derivation that reads a field the
/// writer may not read refuses the write before anything is derived.
fn refuse_hidden_sources(running: &[&Derivation], hidden: impl Fn(&str) -> bool) -> Result<(), WriteError> {
    for derivation in running {
        if derivation.reads.iter().chain(&derivation.references).any(|r| hidden(r)) {
            return Err(source_hidden(&derivation.field, hidden(&derivation.field)));
        }
    }
    Ok(())
}

/// Write stage 6c (R8–R16), bound to every collection.
pub struct Stage {
    settings: Settings,
    plans: Mutex<HashMap<PlanKey, Arc<Plan>>>,
}

/// A plan's version: its collection's, its lookups' targets' and its paths'.
type PlanKey = ((Uuid, i32), Vec<(String, Option<(Uuid, i32)>)>, crate::related::Stamps);

impl std::fmt::Debug for Stage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("derive::Stage")
    }
}

impl Stage {
    /// The stage, reading the formula options (time zone, limits) from `settings`.
    pub fn new(settings: Settings) -> Self {
        Self {
            settings,
            plans: Mutex::new(HashMap::new()),
        }
    }

    /// The compiled derivations of `collection`, compiled once per version of it and its targets.
    fn plan(
        &self,
        collection: &Collection,
        targets: &Targets,
        related: crate::related::Stamps,
    ) -> Result<Arc<Plan>, WriteError> {
        let compile = || {
            Plan::compile(collection, targets)
                .map(Arc::new)
                .map_err(|(field, why)| {
                    if field.is_empty() {
                        WriteError::Internal(format!("collection {}: {why}", collection.name()))
                    } else {
                        // A target changed under a derivation: it no longer checks.
                        failure(&field, false, "INVALID")
                    }
                })
        };
        let Some(stamp) = collection.definition_stamp else {
            return compile();
        };
        let key: PlanKey = (
            stamp,
            targets
                .iter()
                .map(|(name, target)| (name.clone(), target.definition_stamp))
                .collect(),
            related,
        );
        if let Some(plan) = self.plans.lock().unwrap_or_else(PoisonError::into_inner).get(&key) {
            return Ok(plan.clone());
        }
        let plan = compile()?;
        let mut plans = self.plans.lock().unwrap_or_else(PoisonError::into_inner);
        if plans.len() >= MAX_PLANS {
            plans.clear();
        }
        plans.insert(key, plan.clone());
        Ok(plan)
    }

    /// Stage 6c on `body`, the record as stage 6b left it (`before` the stored record on an
    /// update): the derived values set in `body` as if the caller had sent them.
    async fn run(
        &self,
        tx: &mut Tx<'_, '_>,
        request: &Request<'_>,
        registry: &core_model::SystemCollectionRegistry,
        collection: &Collection,
        before: Option<&Record>,
        body: &mut Record,
    ) -> Result<(), WriteError> {
        if !runs_for(request) || !collection.fields.iter().any(|f| f.derive.is_some()) {
            return Ok(());
        }
        let targets = targets(tx, registry, collection).await?;
        // Kn-dev spec p8/40 R49, R51: a path's targets, as this transaction defines them.
        let related = crate::related::targets(tx, registry, collection, &[]).await?;
        let stamps = crate::related::stamps(&related);
        let with_targets;
        let collection = if related.is_empty() {
            collection
        } else {
            with_targets = crate::related::with_targets(collection, related);
            &with_targets
        };
        let plan = self.plan(collection, &targets, stamps)?;
        let running = running(&plan, before.is_none(), body);
        if running.is_empty() {
            return Ok(());
        }
        // The writer's own collection's field admission: a scoped writer is one with admissions.
        let scoped = request.admissions().is_some() && !matches!(request.actor, Actor::Platform(_));
        let entry = request.admissions().and_then(|a| a.entry(collection.name()));
        let hidden_here = |name: &str| scoped && entry.as_ref().is_some_and(|e| e.hides(name));
        // R14, before anything is derived: every source of every running derivation.
        let reader = request.lookups();
        let mut foreign_hidden: BTreeMap<String, Option<BTreeSet<String>>> = BTreeMap::new();
        refuse_hidden_sources(&running, hidden_here)?;
        for derivation in &running {
            let field_hidden = hidden_here(&derivation.field);
            if !scoped {
                continue;
            }
            for lookup in &derivation.lookups {
                let Some(reader) = reader else {
                    return Err(WriteError::Internal(format!(
                        "a write of {} derives through a lookup with no reader",
                        collection.name()
                    )));
                };
                if !foreign_hidden.contains_key(&lookup.target) {
                    let hidden = reader.0.hidden(tenant_tx(tx)?, &lookup.target).await?;
                    foreign_hidden.insert(lookup.target.clone(), hidden);
                }
                let visible = foreign_hidden
                    .get(&lookup.target)
                    .and_then(Option::as_ref)
                    .is_some_and(|hidden| !hidden.contains(&lookup.field));
                if !visible {
                    return Err(source_hidden(&derivation.field, field_hidden));
                }
            }
        }
        let options = FormulaOptions::resolve(&self.settings, tx.tenant()).await?;
        let now = request
            .session()
            .map_or_else(jiff::Timestamp::now, crate::extensions::WriteSession::now);
        let mut environment = Environment::new(&now.to_string(), &options.time_zone)
            .map_err(|_| WriteError::Internal("invalid formula request environment".to_owned()))?;
        // Spec p10/03 R22, R23: a `CONVERT` or `FXRATE` in a derivation resolves against the
        // rates as they stand at this write, so the stored value freezes the rate it used.
        let converts = collection.fields.iter().filter_map(|f| f.derive.as_ref()).any(|d| {
            let text = d.expression.to_ascii_uppercase();
            text.contains("CONVERT") || text.contains("FXRATE")
        });
        if converts {
            environment.rates = crate::money::load_rates(tenant_tx(tx)?).await?;
            environment.default_source = options.fx_default_source.clone();
        }
        let mut after = before.cloned().unwrap_or_default();
        after.extend(body.iter().map(|(k, v)| (k.clone(), v.clone())));
        // R12: one read per (reference, id) per write.
        let mut read: BTreeMap<(String, String), Option<Record>> = BTreeMap::new();
        let limits = crate::lookups::HostData::of(collection)
            .map(|data| data.related_limits)
            .unwrap_or_default();
        if scoped && reader.is_none() && running.iter().any(|derivation| !derivation.paths.is_empty()) {
            return Err(WriteError::Internal(format!(
                "a write of {} derives through a path with no reader",
                collection.name()
            )));
        }
        let mut reads = crate::related::WriteReads::new(reader.filter(|_| scoped), limits.timeout);
        for derivation in running {
            let field_hidden = hidden_here(&derivation.field);
            let mut inputs = match reads
                .values(tx, plan.formulas.related(), &derivation.paths, &after)
                .await?
            {
                Ok(values) => values,
                Err(crate::related::Unread::Hidden) => return Err(source_hidden(&derivation.field, field_hidden)),
                Err(crate::related::Unread::Timeout) => {
                    return Err(failure(&derivation.field, field_hidden, crate::related::TIMEOUT));
                }
            };
            for lookup in &derivation.lookups {
                let id = after
                    .get(&lookup.reference)
                    .and_then(Value::as_str)
                    .and_then(|id| Uuid::try_parse(id).ok());
                // R9: a blank reference makes the lookup null.
                let Some(id) = id else {
                    inputs.insert(lookup.name.clone(), Value::Null);
                    continue;
                };
                let key = (lookup.reference.clone(), id.to_string());
                if !read.contains_key(&key) {
                    if scoped
                        && let Some(reader) = reader
                        && !reader.0.readable(tenant_tx(tx)?, &lookup.target, id).await?
                    {
                        return Err(source_hidden(&derivation.field, field_hidden));
                    }
                    let record = match targets.get(&lookup.target) {
                        Some(target) => store::find(tx, target, id, false).await?,
                        None => None,
                    };
                    read.insert(key.clone(), record);
                }
                let value = match read.get(&key).and_then(Option::as_ref) {
                    None => Value::Null,
                    Some(record) => match plan.target_formulas.get(&lookup.target) {
                        Some(formulas) if formulas.get(&lookup.field).is_some() => {
                            let requested = BTreeSet::from([lookup.field.clone()]);
                            let results =
                                formulas.evaluate(record, Some(&requested), |_| true, &environment, options.limits);
                            if let Some(error) = results.errors.get(&lookup.field) {
                                return Err(failure(&derivation.field, field_hidden, &error.code));
                            }
                            results.values.get(&lookup.field).cloned().unwrap_or(Value::Null)
                        }
                        _ => record.get(&lookup.field).cloned().unwrap_or(Value::Null),
                    },
                };
                inputs.insert(lookup.name.clone(), value);
            }
            // R13: a derive stores the value it read at this write, so the rate it used is frozen.
            let value = crate::lookups::run(tx, crate::lookups::HostData::of(collection), |host| {
                let mut environment = environment.clone();
                environment.host = host;
                value(
                    plan.as_ref(),
                    collection,
                    derivation,
                    &after,
                    inputs.clone(),
                    &environment,
                    options.limits,
                )
            })
            .await
            .map_err(|code| failure(&derivation.field, field_hidden, &code))?;
            after.insert(derivation.field.clone(), value.clone());
            body.insert(derivation.field.clone(), value);
        }
        Ok(())
    }
}

impl DeriveHook for Stage {
    fn derive<'a>(
        &'a self,
        context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        request: &'a Request<'a>,
        before: Option<&'a Record>,
        body: &'a mut Record,
    ) -> BoxFuture<'a, Result<(), WriteError>> {
        async move {
            self.run(tx, request, context.registry, context.collection, before, body)
                .await
        }
        .boxed()
    }

    /// R10 on the writer's body: a non-editable derived field it sent, when it derives.
    fn refused(&self, request: &Request<'_>, collection: &Collection, body: &Record) -> Vec<FieldError> {
        if !runs_for(request) {
            return Vec::new();
        }
        body.keys()
            .filter(|name| {
                collection
                    .field(name)
                    .and_then(|field| field.derive.as_ref())
                    .is_some_and(|spec| !spec.editable)
            })
            .map(|name| FieldError::new(name, "computed", COMPUTED_DETAIL))
            .collect()
    }
}

/// The save hooks of `fields` (R1–R6).
struct Rules {
    settings: Settings,
}

/// Binds write stage 6c on every collection, and the `fields` validator and delete guard.
pub fn bind(builder: HooksBuilder, settings: &Settings) -> HooksBuilder {
    let rules = Arc::new(Rules {
        settings: settings.clone(),
    });
    builder
        .derive_every(NAME, Arc::new(Stage::new(settings.clone())))
        .validator("fields", NAME, rules.clone())
        .delete_guard("fields", NAME, rules)
}

/// `VALIDATION_FAILED` at the attribute: R5's refusal.
fn not_here(detail: &str) -> FieldError {
    FieldError::new(ATTRIBUTE, VALIDATION_FAILED, detail)
}

/// R5 on the sent row: a field of a system collection, a package field, a computed,
/// `systemMaintained`, encrypted or multi-valued field, and one with a `defaultValue` or an
/// `applicableWhen`, take no derivation. `computed` and `many` are the field type's; `system`
/// says the collection is not the tenant's own; `package` that a package recorded the field.
fn standing(after: &Record, computed: bool, many: bool, system: bool, package: bool) -> Option<FieldError> {
    let set = |name: &str| after.get(name).is_some_and(|v| !v.is_null());
    if system {
        return Some(not_here("A system collection's field takes no derivation"));
    }
    if package {
        return Some(not_here("A package field takes no derivation"));
    }
    if computed || set("formula") || set("rollup") || set("autoNumber") {
        return Some(not_here("A computed field takes no derivation"));
    }
    if flag(after, "systemMaintained") {
        return Some(not_here("A system-maintained field takes no derivation"));
    }
    if flag(after, crate::protection::ENCRYPTED) {
        return Some(not_here("An encrypted field takes no derivation"));
    }
    if many {
        return Some(not_here("A multi-valued field takes no derivation"));
    }
    if set("defaultValue") {
        return Some(not_here(
            "A derived field takes no defaultValue: the derivation is its starting value",
        ));
    }
    if text(after, crate::conditions::ATTRIBUTE).is_some_and(|c| !c.trim().is_empty()) {
        return Some(not_here("A conditional field takes no derivation"));
    }
    None
}

/// `IN_USE`, as a reference guard answers (spec p2/08): `users` read `what`.
fn in_use(what: String, users: &[(String, String)]) -> WriteError {
    let dependants: Vec<Value> = users
        .iter()
        .map(|(collection, field)| json!({"type": "fields", "key": format!("{collection}.{field}"), "path": "/derive"}))
        .collect();
    let named: Vec<String> = users.iter().map(|(c, f)| format!("{c}.{f}")).collect();
    let mut meta = Map::new();
    meta.insert("dependantCount".into(), json!(dependants.len()));
    meta.insert("dependants".into(), Value::Array(dependants));
    WriteError::Conflict {
        code: crate::guards::references::IN_USE,
        detail: format!("{what} is read by derived field {}", named.join(", ")),
        meta,
    }
}

/// The derived fields of the tenant that read field `name` of collection `owner` (R6): in its own
/// collection through the expression or a lookup's reference, or as a lookup's target field.
async fn readers(tx: &mut Tx<'_, '_>, owner: &str, name: &str) -> Result<Vec<(String, String)>, WriteError> {
    let all = definition::load_all(tenant_tx(tx)?).await?;
    let limits = crate::rules::stored_limits();
    let engine = core_formula::Engine::default();
    let mut found = Vec::new();
    for user in all.iter().filter(|user| user.active) {
        for field in user
            .fields
            .iter()
            .filter(|f| f.active && (f.name != name || user.name != owner))
        {
            let Some(spec) = &field.attributes.derive else { continue };
            let reads_here = user.name == owner
                && (spec.lookups.values().any(|l| l.reference == name)
                    || engine
                        .extract_field_refs(&spec.expression, limits)
                        .is_ok_and(|refs| refs.iter().any(|r| source_of(r) == name)));
            let looked_up = spec.lookups.values().any(|lookup| {
                lookup.field == name
                    && user
                        .fields
                        .iter()
                        .find(|f| f.name == lookup.reference)
                        .and_then(|f| f.reference_target.as_deref())
                        == Some(owner)
            });
            if reads_here || looked_up {
                found.push((user.name.clone(), field.name.clone()));
            }
        }
    }
    found.sort();
    found.dedup();
    Ok(found)
}

impl Rules {
    /// The prospective definition: `user` with `after` in place of its stored row.
    fn prospective(user: &UserCollection, after: &Record) -> Result<UserCollection, WriteError> {
        let mut user = user.clone();
        let formula = after
            .get("formula")
            .filter(|value| !value.is_null())
            .and_then(|value| serde_json::from_value(value.clone()).ok());
        let field = crate::formulas::rules_prospective(after, formula)?;
        user.fields.retain(|old| old.id != field.id);
        user.fields.push(field);
        Ok(user)
    }
}

impl ValidatorHook for Rules {
    fn validate<'a>(
        &'a self,
        context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        before: Option<&'a Record>,
        after: &'a Record,
    ) -> BoxFuture<'a, Result<Vec<FieldError>, WriteError>> {
        async move {
            let Some(parent) = uuid(after, "collectionId").filter(|_| matches!(tx, Tx::Tenant(_))) else {
                return Ok(Vec::new());
            };
            let sent = after.get(ATTRIBUTE).filter(|value| !value.is_null());
            let user = definition::load_one(tenant_tx(tx)?, parent).await?;
            let name = text(after, "name").unwrap_or_default().to_owned();
            // R6: a source stays active while a derivation reads it.
            if let Some(before) = before
                && flag(before, "active")
                && after.get("active").and_then(Value::as_bool) == Some(false)
                && let Some(user) = &user
            {
                let users = readers(tx, &user.name, &name).await?;
                if !users.is_empty() {
                    return Err(in_use(format!("field '{}.{name}'", user.name), &users));
                }
            }
            let derived = user
                .as_ref()
                .is_some_and(|user| user.fields.iter().any(|f| f.attributes.derive.is_some()));
            if sent.is_none() && !derived {
                return Ok(Vec::new());
            }
            if sent.is_some() && attribute(after).is_none() {
                return Ok(vec![not_here("The derivation does not match derive.v1")]);
            }
            let catalog = crate::fields::tenant_catalog(context.registry, tx).await?;
            if sent.is_some() {
                let entry = text(after, "fieldType").and_then(|key| catalog.get(key));
                let computed = entry.is_some_and(|entry| entry.computed);
                let many = entry.is_some_and(|entry| entry.config().many);
                let package = match &user {
                    Some(user) => {
                        crate::provenance::is_recorded(tx, "fields", &format!("{}.{name}", user.name)).await?
                    }
                    None => false,
                };
                if let Some(error) = standing(after, computed, many, user.is_none(), package) {
                    return Ok(vec![error]);
                }
            }
            let Some(user) = user else {
                return Ok(Vec::new());
            };
            let mut prospective = Self::prospective(&user, after)?;
            prospective.field_types = catalog.entries().cloned().collect();
            let Ok(mut collection) = prospective.resolve(context.registry) else {
                // The field's own rules report a definition that does not resolve.
                return Ok(Vec::new());
            };
            // Kn-dev spec p8/40 R43: a path's targets are this transaction's definitions.
            let host = match tx.tenant() {
                Some(tenant) => context.pipeline.host_data(tenant).await,
                None => None,
            };
            let host = crate::related::for_save(tx, context.registry, host, &prospective, &[]).await?;
            let depth = host
                .as_ref()
                .map(|host| host.related_limits)
                .unwrap_or_default()
                .max_depth;
            if let Some(host) = host {
                collection.host_data = host.slot();
            }
            let limits = FormulaOptions::resolve(&self.settings, tx.tenant()).await?.limits;
            let Ok(formulas) = CollectionFormulas::compile(&collection, crate::rules::stored_limits()) else {
                // The formula validator reports a formula that does not compile.
                return Ok(Vec::new());
            };
            let targets = targets(tx, context.registry, &collection).await?;
            // R43, R44 of p8/40, on an expression this write sets.
            let expression = |record: &Record| attribute(record).map(|spec| spec.expression);
            if let Some(draft) = expression(after)
                .filter(|draft| before.and_then(expression).as_ref() != Some(draft))
                .filter(|draft| crate::related::reads_path(draft))
            {
                let readable = |collection: &str, field: &str| {
                    context
                        .admissions
                        .is_none_or(|admissions| admissions.can_read_fields(collection, &[field]))
                };
                if let Some(problem) = formulas.related().draft_problem(&draft, depth, limits, &readable) {
                    return Ok(vec![refusal(Problem::Invalid(problem))]);
                }
            }
            let mut errors = Vec::new();
            let mut others = Vec::new();
            for field in collection.fields.iter().filter(|f| f.derive.is_some()) {
                let own = field.name() == name;
                if own && !takes_derive(field) {
                    errors.push(not_here("This field takes no derivation"));
                    continue;
                }
                let Some(problem) = problem(&collection, &formulas, field, &targets, limits) else {
                    continue;
                };
                if own {
                    errors.push(refusal(problem));
                } else if !matches!(&problem, Problem::Cycle(path) if sent.is_some() && path.contains(&name)) {
                    // A change to another field must leave every derivation valid (as p2/26 C4).
                    let attribute = if sent.is_some() {
                        ATTRIBUTE
                    } else if after.get("active").and_then(Value::as_bool) == Some(false) {
                        "active"
                    } else {
                        "fieldType"
                    };
                    others.push(match problem {
                        Problem::Cycle(path) => FieldError::new(
                            attribute,
                            VALIDATION_FAILED,
                            format!("Derived values form a cycle: {}", path.join(" → ")),
                        ),
                        Problem::Invalid(found) => crate::rules::invalid(
                            attribute,
                            "The change breaks a derived field of the collection",
                            &[diagnostic(&found.code, "A derived field depends on this field")],
                        ),
                        Problem::Lookup(..) => crate::rules::invalid(
                            attribute,
                            "The change breaks a derived field of the collection",
                            &[diagnostic("LOOKUP", "A derived field's lookup depends on this field")],
                        ),
                    });
                }
            }
            errors.extend(others);
            errors.dedup_by(|a, b| a.field == b.field && a.code() == b.code());
            Ok(errors)
        }
        .boxed()
    }

    fn reads(&self, _collection: &Collection) -> Vec<StoredRead> {
        // A save compiles the derivation against its collection's definition, its lookups'
        // targets and the package's provenance of the field; its diagnostics reach the caller.
        [Trigger::AnyCreate, Trigger::AnyUpdate]
            .iter()
            .flat_map(|trigger| {
                let mut reads = StoredRead::each(
                    trigger,
                    "fields",
                    &[
                        "name",
                        "columnName",
                        "fieldType",
                        "active",
                        "formula",
                        "referenceTarget",
                        ATTRIBUTE,
                        "encrypted",
                        "systemMaintained",
                    ],
                );
                reads.extend(StoredRead::each(
                    trigger,
                    "field-types",
                    &["key", "computed", "storageType", "companions"],
                ));
                reads.push(StoredRead::new(trigger.clone(), "collections", "name"));
                reads
            })
            .collect()
    }
}

impl DeleteGuard for Rules {
    fn check<'a>(
        &'a self,
        _context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        record: &'a Record,
        _confirmed: bool,
    ) -> BoxFuture<'a, Result<(), WriteError>> {
        async move {
            if !matches!(tx, Tx::Tenant(_)) {
                return Ok(());
            }
            let Some(owner) = uuid(record, "collectionId") else {
                return Ok(());
            };
            let Some(owner) = definition::load_one(tenant_tx(tx)?, owner).await? else {
                return Ok(());
            };
            // A collection's own delete takes its fields with it.
            if !owner.active {
                return Ok(());
            }
            let name = text(record, "name").unwrap_or_default();
            let users = readers(tx, &owner.name, name).await?;
            if users.is_empty() {
                Ok(())
            } else {
                Err(in_use(format!("field '{}.{name}'", owner.name), &users))
            }
        }
        .boxed()
    }

    fn reads(&self, _collection: &Collection) -> Vec<StoredRead> {
        // A refusal names the derived field that reads the record: its collection and field.
        let mut reads = StoredRead::each(&Trigger::Delete, "fields", &["collectionId", "name", ATTRIBUTE]);
        reads.push(StoredRead::new(Trigger::Delete, "collections", "name"));
        reads
    }
}

#[cfg(test)]
mod tests;
