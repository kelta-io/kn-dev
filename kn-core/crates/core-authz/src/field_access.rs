//! Field-level security (spec p2/24): one value, [`FieldAccess`], carries the decision. It is
//! computed once per bundle from the field grants, the definitions and the hooks' declared
//! stored reads, and it is stored in the immutable bundle beside the object policies. Nothing
//! else may build one: a read takes it through `ReadScope`, a write through `WriteAdmission`.
//!
//! - A grant names a field UUID; this module resolves it to a served name.
//! - A companion has no row and no grant: it inherits its parent.
//! - A computed field is readable only if every field of its static closure is (§5.1).
//! - A rollup is readable only with its child collection and every field it reads (spec p2/27).
//! - **Stored-value closure** (§1): a write a hook would answer from a hidden field is not
//!   available to that caller. A stored field counts as hidden here if it is `Hidden`, or if the
//!   caller has no READ on its collection. A derived restriction feeds `readOnlyFields`, so Cedar
//!   and `FieldAccess` agree.
//! - **Copies** (§1): a permission whose route serves a stored copy of a field is lost by a
//!   profile that hides it.

use std::collections::{BTreeMap, BTreeSet};

use core_metadata::formulas::CollectionFormulas;
use core_metadata::hooks::{StoredRead, Trigger};
use core_metadata::{AdmissionFacts, WriteAdmission};
use core_model::{Collection, to_many_of};
use serde_json::Value;
use uuid::Uuid;

use crate::access::{Action, Visibility};
use crate::compiler::{self, Input, Refused};

/// The collection whose `writePermission` makes a caller the governance tier (§1).
const GRANT_COLLECTION: &str = "profile-field-permissions";

/// One (profile, collection) decision. Absent names are `Visible` (R1).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FieldAccess {
    restricted: BTreeMap<String, Visibility>,
    create_closed: bool,
    update_closed: bool,
    delete_closed: bool,
}

impl FieldAccess {
    /// The visibility of served `name`.
    pub fn visibility(&self, name: &str) -> Visibility {
        self.restricted.get(name).copied().unwrap_or(Visibility::Visible)
    }

    /// The restricted names and their visibility, in name order.
    pub fn restricted(&self) -> &BTreeMap<String, Visibility> {
        &self.restricted
    }

    /// A member launch's access (kn-dev spec p8/19 R5): creates left open. The launch hooks'
    /// declared reads (the flow, its event type, a retried run, the users' profiles) would close
    /// a create for a caller who cannot read `flows`; `flow_launch::decide` refuses every launch
    /// the caller may not make with one `403` at stage 1a, before any of those reads, and a
    /// launchable flow's read names are what `launchable-flows` serves the caller anyway.
    pub(crate) fn launch_open(&self) -> Self {
        Self {
            create_closed: false,
            ..self.clone()
        }
    }

    /// Whether no field and no write is restricted.
    pub fn is_open(&self) -> bool {
        self.restricted.is_empty() && !self.create_closed && !self.update_closed && !self.delete_closed
    }

    /// Everything of `collection` a read may name: served fields and to-many relationships that
    /// are not hidden. Never a server-only field (p2/21 is a ceiling above this value).
    pub fn readable(&self, collection: &Collection) -> BTreeSet<String> {
        let fields = collection
            .fields
            .iter()
            .filter(|field| !field.spec.server_only)
            .map(|field| field.name());
        let relationships = collection.to_many.iter().map(|relation| relation.name.as_str());
        fields
            .chain(relationships)
            .filter(|name| self.visibility(name) != Visibility::Hidden)
            .map(str::to_owned)
            .collect()
    }

    /// The write admission of a caller with this access, `read` its collection READ.
    pub fn admission(&self, read: bool) -> WriteAdmission {
        self.owned_admission(read, core_metadata::OwnerAdmission::default(), BTreeSet::new())
    }

    /// [`Self::admission`] with the caller's owner decisions (spec p2/25 → Create).
    /// `held` is the caller's system permission names (kn-dev spec p2/47 C3).
    pub fn owned_admission(
        &self,
        read: bool,
        owner: core_metadata::OwnerAdmission,
        held: BTreeSet<String>,
    ) -> WriteAdmission {
        let named = |wanted: Visibility| -> BTreeSet<String> {
            self.restricted
                .iter()
                .filter(|(_, visibility)| **visibility == wanted)
                .map(|(name, _)| name.clone())
                .collect()
        };
        WriteAdmission::from_access_stage(AdmissionFacts {
            hidden: named(Visibility::Hidden),
            read_only: named(Visibility::ReadOnly),
            read,
            update_closed: self.update_closed,
            create_closed: self.create_closed,
            delete_closed: self.delete_closed,
            owner,
            held,
        })
    }

    /// An access restricting exactly `restricted`, for tests.
    #[cfg(test)]
    pub(crate) fn of(restricted: &[(&str, Visibility)]) -> Self {
        Self {
            restricted: restricted.iter().map(|(name, v)| ((*name).to_owned(), *v)).collect(),
            ..Self::default()
        }
    }

    /// The stricter of `self` and `other` (kn-dev spec p5/01 C11): each field's tighter
    /// visibility, and a write closed when either closes it.
    pub fn meet(&self, other: &FieldAccess) -> FieldAccess {
        let mut met = self.clone();
        for (name, visibility) in &other.restricted {
            met.tighten(name, *visibility);
        }
        met.create_closed |= other.create_closed;
        met.update_closed |= other.update_closed;
        met.delete_closed |= other.delete_closed;
        met
    }

    fn tighten(&mut self, name: &str, visibility: Visibility) {
        let current = self.visibility(name);
        if visibility.tighter_than(current) {
            self.restricted.insert(name.to_owned(), visibility);
        }
    }
}

/// One profile's decisions.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ProfileFields {
    collections: BTreeMap<String, FieldAccess>,
    readable_collections: BTreeSet<String>,
    governance: bool,
    removed_rows: BTreeSet<Uuid>,
}

impl ProfileFields {
    /// This profile's access to `collection`.
    pub fn access(&self, collection: &str) -> FieldAccess {
        self.collections.get(collection).cloned().unwrap_or_default()
    }

    /// Whether the profile holds READ on `collection`, by its own grants.
    pub fn reads(&self, collection: &str) -> bool {
        self.readable_collections.contains(collection)
    }

    /// The governance tier (§1): it can lift a restriction on itself, so it sees complete
    /// definitions. Its record session stays bound (Q2).
    pub fn governance(&self) -> bool {
        self.governance
    }

    /// The `fields` rows D3 removes from this profile's reads.
    pub fn removed_rows(&self) -> &BTreeSet<Uuid> {
        &self.removed_rows
    }

    /// The decisions of a request both `self` and `other` must permit (kn-dev spec p5/01 C11):
    /// each collection's [`FieldAccess::meet`], a collection read by both, the governance tier only
    /// when both hold it, and every `fields` row either removes.
    pub fn meet(&self, other: &ProfileFields) -> ProfileFields {
        let names: BTreeSet<&String> = self.collections.keys().chain(other.collections.keys()).collect();
        let collections = names
            .into_iter()
            .map(|name| (name.clone(), self.access(name).meet(&other.access(name))))
            .collect();
        ProfileFields {
            collections,
            readable_collections: self
                .readable_collections
                .intersection(&other.readable_collections)
                .cloned()
                .collect(),
            governance: self.governance && other.governance,
            removed_rows: self.removed_rows.union(&other.removed_rows).copied().collect(),
        }
    }
}

/// Every profile's field decisions in one bundle.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FieldTable {
    profiles: BTreeMap<Uuid, ProfileFields>,
    /// Each collection's active field identities by name.
    identities: BTreeMap<String, BTreeMap<String, Uuid>>,
    /// Every collection the bundle was compiled from, served or not.
    collections: BTreeSet<String>,
}

impl FieldTable {
    /// One profile's decisions; `None` for a profile the bundle does not hold.
    pub fn profile(&self, profile: Uuid) -> Option<&ProfileFields> {
        self.profiles.get(&profile)
    }

    /// Whether the bundle was compiled from `collection`.
    pub fn knows(&self, collection: &str) -> bool {
        self.collections.contains(collection)
    }

    /// The identities of `collection`'s fields `access` does not hide.
    pub fn readable_identities(&self, collection: &str, access: &FieldAccess) -> BTreeSet<Uuid> {
        self.identities
            .get(collection)
            .into_iter()
            .flatten()
            .filter(|(name, _)| access.visibility(name) != Visibility::Hidden)
            .map(|(_, id)| *id)
            .collect()
    }
}

/// Whether a permission listing `copies` is lost: an explicit `HIDDEN` on a listed field, with a
/// listed name that resolves to no field counting as hidden. The one predicate behind both
/// enforcement points, `principal::read` and the compile (§1 Copies).
pub fn copies_lost(copies: &[String], known: &BTreeSet<String>, hidden: &BTreeSet<String>) -> bool {
    copies.iter().any(|name| !known.contains(name) || hidden.contains(name))
}

/// Whether a `fields` create or update of `owner` names a hidden controller (spec p2/24 §6).
pub fn dependency_refused(
    fields: &ProfileFields,
    owner: &Collection,
    sent: Option<&core_metadata::store::Record>,
) -> bool {
    let access = fields.access(owner.name());
    sent.and_then(|sent| sent.get("picklist"))
        .and_then(|picklist| picklist.pointer("/dependency/field"))
        .and_then(Value::as_str)
        .is_some_and(|name| access.visibility(name) == Visibility::Hidden)
}

/// Whether a `fields` create or update of `owner` sends an `applicableWhen` that reads a hidden
/// field (kn-dev spec p8/13 R13): its compile diagnostics, and the records it would refuse, would
/// answer from that field. A condition that does not compile is scanned word by word.
pub fn condition_refused(
    fields: &ProfileFields,
    owner: &Collection,
    sent: Option<&core_metadata::store::Record>,
) -> bool {
    let access = fields.access(owner.name());
    let Some(expression) = sent
        .and_then(|sent| sent.get(core_metadata::conditions::ATTRIBUTE))
        .and_then(Value::as_str)
    else {
        return false;
    };
    let hidden = |name: &str| access.visibility(name) == Visibility::Hidden;
    match core_metadata::conditions::expression_reads(owner, expression) {
        Some(reads) => reads.iter().any(|name| hidden(name)),
        None => expression
            .split(|c: char| !(c.is_alphanumeric() || c == '_'))
            .any(|word| !word.is_empty() && hidden(word)),
    }
}

/// Whether a `collections` write names, or removes, a hidden field in `uniqueConstraints`,
/// `rangeKeys` (kn-dev spec p2/48) or `displayFieldId` (spec p2/24 §6). Making a hidden field
/// unique would report whether its stored values repeat. `sent` is `None` on a revert, whose body is not read here: refused whenever
/// either definition holds a hidden field.
pub fn keys_refused(fields: &ProfileFields, target: &Collection, sent: Option<&core_metadata::store::Record>) -> bool {
    let access = fields.access(target.name());
    let hidden = |name: &str| access.visibility(name) == Visibility::Hidden;
    let keyed = target
        .unique_keys
        .iter()
        .any(|key| key.fields.iter().any(|f| hidden(f)));
    let ranged = target.range_keys.iter().any(|key| key.fields().into_iter().any(hidden));
    let keyed = keyed || ranged;
    let displayed = target.spec.display_field.as_deref().is_some_and(hidden);
    let Some(sent) = sent else {
        return keyed || displayed;
    };
    let constraints = sent.get("uniqueConstraints").or_else(|| sent.get("rangeKeys"));
    let names_hidden = ["uniqueConstraints", "rangeKeys"]
        .into_iter()
        .filter_map(|attribute| sent.get(attribute))
        .any(|value| value.to_string().split('"').any(hidden));
    let display = sent.get("displayFieldId");
    let hides_display = display
        .and_then(Value::as_str)
        .and_then(|id| Uuid::try_parse(id).ok())
        .is_some_and(|id| fields.removed_rows().contains(&id));
    (constraints.is_some() && keyed) || names_hidden || (display.is_some() && displayed) || hides_display
}

/// C25 (spec p2/25): what `Guest` never sees of any collection: the audit user ids, every reference
/// into a collection it cannot read, `users` included, and the to-many relationships into one.
fn guest_hidden(
    definitions: &Definitions<'_>,
    readable: &BTreeSet<String>,
    collections: &mut BTreeMap<String, FieldAccess>,
) {
    for (name, collection) in &definitions.collections {
        let access = collections.entry((*name).to_owned()).or_default();
        for audit in ["createdBy", "updatedBy"] {
            access.tighten(audit, Visibility::Hidden);
        }
        for field in &collection.fields {
            if field.target().is_some_and(|target| !readable.contains(target)) {
                access.tighten(field.name(), Visibility::Hidden);
            }
        }
        for relation in definitions.to_many.get(name).into_iter().flatten() {
            if !readable.contains(&relation.child) {
                access.tighten(&relation.name, Visibility::Hidden);
            }
        }
    }
}

/// A `<collection>.<field>` name.
fn qualified(collection: &str, field: &str) -> String {
    format!("{collection}.{field}")
}

/// What the compile reads of the definitions, once per bundle.
struct Definitions<'a> {
    /// Served collections by name.
    collections: BTreeMap<&'a str, &'a Collection>,
    /// Active rows by id: collection name, field name.
    rows: BTreeMap<Uuid, (&'a str, &'a str)>,
    /// Active rows by qualified name.
    ids: BTreeMap<String, Uuid>,
    /// Each collection's inverse relationships, its own `to_many` or from the served set.
    to_many: BTreeMap<&'a str, Vec<core_model::ToMany>>,
    /// Compiled formulas of the collections that compute fields.
    formulas: BTreeMap<&'a str, CollectionFormulas>,
    /// What each collection's validation rules read, by rule name (spec p2/26); absent when one
    /// does not compile, which closes the rule's writes.
    rule_reads: BTreeMap<&'a str, BTreeMap<String, BTreeSet<String>>>,
    /// What each conditional field's condition reads (kn-dev spec p8/13); a collection is absent
    /// when one does not compile, which makes every condition read everything.
    condition_reads: BTreeMap<&'a str, BTreeMap<String, BTreeSet<String>>>,
    /// What each path of a collection's formulas, rules and derivations reads, its own reference
    /// first (kn-dev spec p8/40 R46); `None` when it does not resolve in the served set, which
    /// reads as what nobody may.
    paths: BTreeMap<&'a str, BTreeMap<String, Option<Vec<core_metadata::related::Step>>>>,
}

impl<'a> Definitions<'a> {
    fn read(input: &'a Input, served: &'a BTreeMap<Uuid, Collection>) -> Self {
        let collections: BTreeMap<&str, &Collection> = served.values().map(|c| (c.name(), c)).collect();
        let mut rows = BTreeMap::new();
        let mut ids = BTreeMap::new();
        for row in input.field_rows.iter().filter(|row| row.active) {
            if let Some(collection) = served.get(&row.collection) {
                rows.insert(row.id, (collection.name(), row.name.as_str()));
                ids.insert(qualified(collection.name(), &row.name), row.id);
            }
        }
        let to_many = collections
            .iter()
            .map(|(name, collection)| {
                let mut relations = to_many_of(name, served.values());
                relations.extend(collection.to_many.iter().cloned());
                relations.sort_by(|a, b| a.name.cmp(&b.name));
                relations.dedup_by(|a, b| a.name == b.name);
                (*name, relations)
            })
            .collect();
        // Definitions are trusted metadata: a formula that fails here has no plan, and `compile`
        // below treats its fields as unreadable.
        let formulas = collections
            .iter()
            .filter(|(_, collection)| collection.fields.iter().any(|field| field.entry.computed))
            .filter_map(|(name, collection)| {
                let limits = core_formula::Limits {
                    max_expression_bytes: 1_048_576,
                    max_nesting: 512,
                    ..core_formula::Limits::default()
                };
                CollectionFormulas::compile(collection, limits)
                    .ok()
                    .map(|plan| (*name, plan))
            })
            .collect();
        let rule_reads = collections
            .iter()
            .filter(|(_, collection)| !collection.rules.is_empty())
            .filter_map(|(name, collection)| core_metadata::rules::reads(collection).map(|reads| (*name, reads)))
            .collect();
        let condition_reads = collections
            .iter()
            .filter(|(_, collection)| collection.fields.iter().any(|f| f.applicable_when.is_some()))
            .filter_map(|(name, collection)| core_metadata::conditions::reads(collection).map(|reads| (*name, reads)))
            .collect();
        // The same served set decides what a path reads and who reads it.
        let mut related: Option<core_metadata::related::Related> = None;
        let paths = collections
            .iter()
            .filter(|(_, collection)| core_metadata::related::has_paths(collection))
            .map(|(name, collection)| {
                let related = related.get_or_insert_with(|| {
                    let targets: BTreeMap<String, std::sync::Arc<Collection>> = collections
                        .iter()
                        .map(|(name, collection)| ((*name).to_owned(), std::sync::Arc::new((*collection).clone())))
                        .collect();
                    core_metadata::related::Related::stored(std::sync::Arc::new(targets))
                });
                (
                    *name,
                    core_metadata::related::collection_paths(collection, Some(related.clone())),
                )
            })
            .collect();
        Self {
            collections,
            rows,
            ids,
            to_many,
            formulas,
            rule_reads,
            condition_reads,
            paths,
        }
    }
}

/// `field` of the picklist definition that controls `spec`, if any.
fn controller(spec: &core_model::FieldSpec) -> Option<&str> {
    spec.picklist
        .as_ref()
        .and_then(|picklist| picklist.pointer("/dependency/field"))
        .and_then(Value::as_str)
}

/// One profile: explicit grants, companions, formula closure, then the stored-value closure.
fn profile_fields(
    definitions: &Definitions<'_>,
    input: &Input,
    profile: &compiler::ProfileInput,
    closure: &BTreeMap<String, Vec<StoredRead>>,
    guest: bool,
) -> ProfileFields {
    let mut collections: BTreeMap<String, FieldAccess> = BTreeMap::new();
    for (id, visibility) in &profile.field_grants {
        if let Some((collection, field)) = definitions.rows.get(id) {
            collections
                .entry((*collection).to_owned())
                .or_default()
                .tighten(field, *visibility);
        }
    }
    let readable_collections: BTreeSet<String> = input
        .collections
        .iter()
        .filter(|collection| {
            if guest {
                // A guest owns nothing, so a scope on reads leaves it no row (C9).
                compiler::guest_grants(profile, collection, Action::Read)
                    && collection.owner.as_ref().is_none_or(|owner| !owner.reads)
            } else {
                compiler::grants_action(profile, &input.catalog, collection, Action::Read, false)
            }
        })
        .map(|collection| collection.access.name.clone())
        .collect();
    if guest {
        guest_hidden(definitions, &readable_collections, &mut collections);
    }
    let mut removed_rows = BTreeSet::new();
    let hidden = |collections: &BTreeMap<String, FieldAccess>, collection: &str, field: &str| {
        !readable_collections.contains(collection)
            || !definitions.collections.contains_key(collection)
            || collections
                .get(collection)
                .is_some_and(|access| access.visibility(field) == Visibility::Hidden)
    };
    // Spec p2/27: a rollup reveals its child, so it needs the child and every field it reads. The
    // check is static: the stored value counts rows an owner scope would hide from the reader.
    for (name, collection) in &definitions.collections {
        for field in &collection.fields {
            let Some(rollup) = &field.spec.rollup else { continue };
            if rollup
                .reads()
                .any(|read| hidden(&collections, &rollup.child_collection, read))
            {
                collections
                    .entry((*name).to_owned())
                    .or_default()
                    .tighten(field.name(), Visibility::Hidden);
            }
        }
    }
    // Companions follow their parent; a computed root follows its closure.
    for (name, collection) in &definitions.collections {
        let Some(access) = collections.get_mut(*name) else {
            continue;
        };
        for field in &collection.fields {
            if let Some(parent) = &field.companion_of {
                let visibility = access.visibility(parent);
                access.tighten(field.name(), visibility);
            }
        }
    }
    // Kn-dev spec p8/40 R46: a path is hidden, under its own text, when its target collection or
    // any field on it is: what reads it (a formula field, a rule, a derivation) follows below as
    // it follows a hidden field of its own collection. Decided from the definitions alone.
    for (name, paths) in &definitions.paths {
        for (path, steps) in paths {
            let unreadable = steps.as_ref().is_none_or(|steps| {
                steps
                    .iter()
                    .any(|(collection, field)| hidden(&collections, collection, field))
            });
            if unreadable {
                collections
                    .entry((*name).to_owned())
                    .or_default()
                    .tighten(path, Visibility::Hidden);
            }
        }
    }
    for (name, collection) in &definitions.collections {
        let Some(access) = collections.get_mut(*name) else {
            continue;
        };
        for field in collection.fields.iter().filter(|field| field.entry.computed) {
            let readable = definitions.formulas.get(name).is_some_and(|plan| {
                plan.is_readable(field.name(), |dependency| {
                    access.visibility(dependency) != Visibility::Hidden
                }) && plan
                    .paths_of(field.name())
                    .iter()
                    .all(|path| access.visibility(path) != Visibility::Hidden)
            });
            if !readable {
                access.tighten(field.name(), Visibility::Hidden);
            }
        }
    }
    // The hooks' declared reads.
    for (name, reads) in closure {
        for read in reads {
            if !hidden(&collections, &read.collection, &read.field) {
                continue;
            }
            let access = collections.entry(name.clone()).or_default();
            match &read.trigger {
                Trigger::Field(field) => access.tighten(field, Visibility::ReadOnly),
                Trigger::AnyCreate => access.create_closed = true,
                Trigger::AnyUpdate => access.update_closed = true,
                Trigger::Delete => access.delete_closed = true,
            }
        }
    }
    // Tenant relations: picklist dependencies, both ways, and composite unique keys.
    for (name, collection) in &definitions.collections {
        for field in &collection.fields {
            let Some(controlling) = controller(&field.spec) else {
                continue;
            };
            if hidden(&collections, name, controlling) {
                collections
                    .entry((*name).to_owned())
                    .or_default()
                    .tighten(field.name(), Visibility::ReadOnly);
                if let Some(id) = definitions.ids.get(&qualified(name, field.name())) {
                    removed_rows.insert(*id);
                }
            }
            if hidden(&collections, name, field.name()) {
                collections
                    .entry((*name).to_owned())
                    .or_default()
                    .tighten(controlling, Visibility::ReadOnly);
            }
        }
        // Kn-dev spec p8/13 R13: a condition answers from what it reads, both ways. A condition over a
        // hidden field closes its field (as a hidden controller does); a hidden conditional field
        // closes what its condition reads, whose change would report whether it holds a value.
        for field in collection.fields.iter().filter(|f| f.applicable_when.is_some()) {
            let reads = definitions
                .condition_reads
                .get(name)
                .and_then(|reads| reads.get(field.name()));
            let source_hidden = reads.is_none_or(|reads| reads.iter().any(|read| hidden(&collections, name, read)));
            if source_hidden {
                collections
                    .entry((*name).to_owned())
                    .or_default()
                    .tighten(field.name(), Visibility::ReadOnly);
                if let Some(id) = definitions.ids.get(&qualified(name, field.name())) {
                    removed_rows.insert(*id);
                }
            }
            if hidden(&collections, name, field.name()) {
                let access = collections.entry((*name).to_owned()).or_default();
                for read in reads.into_iter().flatten() {
                    access.tighten(read, Visibility::ReadOnly);
                }
            }
        }
        // Kn-dev spec p2/48 R9: a range key's members restrict as a unique key's do.
        for key in &collection.range_keys {
            let members = key.fields();
            if members.iter().any(|member| hidden(&collections, name, member)) {
                for member in members {
                    collections
                        .entry((*name).to_owned())
                        .or_default()
                        .tighten(member, Visibility::ReadOnly);
                }
            }
        }
        for key in &collection.unique_keys {
            let restricted = key.fields.iter().any(|member| hidden(&collections, name, member));
            if restricted {
                for member in &key.fields {
                    collections
                        .entry((*name).to_owned())
                        .or_default()
                        .tighten(member, Visibility::ReadOnly);
                }
            }
        }
    }
    // Validation rules (spec p2/26): a rule answers from what it reads, so a write that runs a rule
    // over a field hidden from this caller is not available to them.
    for (name, collection) in &definitions.collections {
        for rule in &collection.rules {
            let reads = definitions.rule_reads.get(name).and_then(|reads| reads.get(&rule.name));
            if !reads.is_none_or(|reads| reads.iter().any(|field| hidden(&collections, name, field))) {
                continue;
            }
            let access = collections.entry((*name).to_owned()).or_default();
            access.create_closed |= rule.evaluate_on.runs_on(true);
            access.update_closed |= rule.evaluate_on.runs_on(false);
        }
    }
    // An inverse relation's identity is the child's reference field.
    for (name, relations) in &definitions.to_many {
        for relation in relations {
            let visibility = collections
                .get(&relation.child)
                .map_or(Visibility::Visible, |access| access.visibility(&relation.field));
            if visibility != Visibility::Visible {
                collections
                    .entry((*name).to_owned())
                    .or_default()
                    .tighten(&relation.name, visibility);
            }
        }
    }
    for (name, access) in &collections {
        for (field, visibility) in access.restricted() {
            if *visibility == Visibility::Hidden
                && let Some(id) = definitions.ids.get(&qualified(name, field))
            {
                removed_rows.insert(*id);
            }
        }
    }
    collections.retain(|_, access| !access.is_open());
    let governance = input
        .collections
        .iter()
        .find(|collection| collection.access.name == GRANT_COLLECTION)
        .and_then(|collection| collection.access.write_permission.as_ref())
        .is_some_and(|names| names.iter().any(|name| profile.permissions.contains(name)));
    if governance {
        removed_rows.clear();
    }
    ProfileFields {
        collections,
        readable_collections,
        governance,
        removed_rows,
    }
}

/// The explicit `HIDDEN` qualified names of `profile`.
fn explicitly_hidden(definitions: &Definitions<'_>, profile: &compiler::ProfileInput) -> BTreeSet<String> {
    profile
        .field_grants
        .iter()
        .filter(|(_, visibility)| **visibility == Visibility::Hidden)
        .filter_map(|(id, _)| definitions.rows.get(id))
        .map(|(collection, field)| qualified(collection, field))
        .collect()
}

/// Compiles `input`'s field decisions and writes what Cedar and the edge consume back into it:
/// each profile's `hidden_fields` and `read_only_fields`, and its permissions without any lost
/// through copies. `closure` is each collection's declared stored reads.
pub fn compile(
    input: &mut Input,
    served: &BTreeMap<Uuid, Collection>,
    closure: &BTreeMap<String, Vec<StoredRead>>,
) -> Result<FieldTable, Refused> {
    let mut decided = Vec::new();
    let mut table = FieldTable {
        collections: input
            .collections
            .iter()
            .map(|collection| collection.access.name.clone())
            .chain(served.values().map(|collection| collection.name().to_owned()))
            .collect(),
        ..FieldTable::default()
    };
    {
        let definitions = Definitions::read(input, served);
        for (id, (collection, field)) in &definitions.rows {
            table
                .identities
                .entry((*collection).to_owned())
                .or_default()
                .insert((*field).to_owned(), *id);
        }
        let known: BTreeSet<String> = definitions.ids.keys().cloned().collect();
        for (id, profile) in &input.profiles {
            let hidden = explicitly_hidden(&definitions, profile);
            let lost: BTreeSet<String> = input
                .catalog
                .iter()
                .filter(|entry| !entry.copies.is_empty() && copies_lost(&entry.copies, &known, &hidden))
                .map(|entry| entry.name.clone())
                .collect();
            let mut stripped = profile.clone();
            stripped.permissions.retain(|name| !lost.contains(name));
            let guest = input.guest_profile == Some(*id);
            let fields = profile_fields(&definitions, input, &stripped, closure, guest);
            let mut hidden_fields = BTreeSet::new();
            let mut read_only_fields = BTreeSet::new();
            for (name, access) in &fields.collections {
                for (field, visibility) in access.restricted() {
                    let Some(row) = definitions.ids.get(&qualified(name, field)) else {
                        continue;
                    };
                    match visibility {
                        Visibility::Hidden => hidden_fields.insert(*row),
                        Visibility::ReadOnly => read_only_fields.insert(*row),
                        Visibility::Visible => false,
                    };
                }
            }
            decided.push((*id, stripped.permissions, hidden_fields, read_only_fields, fields));
        }
    }
    for (id, permissions, hidden_fields, read_only_fields, fields) in decided {
        let profile = input
            .profiles
            .get_mut(&id)
            .ok_or_else(|| Refused("field decision for an unknown profile".to_owned()))?;
        profile.permissions = permissions;
        profile.hidden_fields = hidden_fields;
        profile.read_only_fields = read_only_fields;
        table.profiles.insert(id, fields);
    }
    Ok(table)
}

#[cfg(test)]
pub(crate) mod scans;
#[cfg(test)]
mod tests;
