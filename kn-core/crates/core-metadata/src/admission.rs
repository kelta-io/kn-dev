//! Write admission (spec p2/24 → The model, Where admission runs): which fields one caller may
//! write of each collection a request touches. [`Admissions`] sits on [`crate::Request`], next to
//! the actor; the access stage makes one from the immutable authorization bundle, so a write and
//! a read of one request decide from the same policy.
//!
//! An `Actor::User` create, update or delete of a collection with no entry is refused, so a path
//! that forgot admission fails closed at run time. [`Admissions::closed_route`] serves a route of
//! a collection with `fieldGrants: false`, which no field grant can reach.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use core_model::{AuthorizationVersion, Collection};

use crate::error::WriteError;

/// Whether a create must be owned by its caller (spec p2/25 R2, R8).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CreateScope {
    /// The caller is scoped for `create` on an owner-scoped collection.
    Owned,
    /// The caller may create rows owned by anyone, or the collection has no owner.
    #[default]
    Free,
}

/// What stage 5b reads of the caller's owner decisions (spec p2/25 → Create).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct OwnerAdmission {
    /// The `create` decision's scope.
    pub create: CreateScope,
    /// The `edit` decision is narrowed to the caller's own rows.
    pub edit_narrowed: bool,
    /// The caller's profile is owner-exempt for `edit` (spec p2/25 R2): an `ADMIN_ONLY` record
    /// lock lets its update through (kn-dev spec p3/11 C11, D2).
    pub edit_exempt: bool,
    /// The caller's profile is owner-exempt for `delete`: an `ADMIN_ONLY` lock lets its delete
    /// through.
    pub delete_exempt: bool,
}

/// How one caller may write one collection.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WriteAdmission {
    /// Served names the caller may not write: `Hidden` or `ReadOnly`, closure-derived included,
    /// and inverse to-many names whose identity, the child's reference field, is restricted.
    restricted: BTreeSet<String>,
    /// The hidden subset of `restricted`.
    hidden: BTreeSet<String>,
    /// The caller holds collection READ.
    read: bool,
    /// The stored-value closure closed this caller's updates.
    update_closed: bool,
    /// The stored-value closure closed this caller's creates.
    create_closed: bool,
    /// The stored-value closure closed this caller's deletes.
    delete_closed: bool,
    /// References a cascade clears (`Admissions::with_cascade`): exempt from `restricted`.
    exempt: BTreeSet<String>,
    /// The ids a cascade deletes: a cleared reference is exempt only while it points at one.
    deleted: BTreeSet<String>,
    /// The caller's owner decisions on this collection.
    owner: OwnerAdmission,
    /// The system permissions the caller's profile holds (kn-dev spec p2/47 C3): the one fact a
    /// seal rule's `overrideBy` asks. Never `dataActions`, never `MODIFY_ALL_DATA`'s reach.
    held: BTreeSet<String>,
}

/// What [`WriteAdmission::new`] takes.
#[derive(Clone, Debug, Default)]
pub struct AdmissionFacts {
    /// Hidden served names.
    pub hidden: BTreeSet<String>,
    /// Read-only served names.
    pub read_only: BTreeSet<String>,
    /// Collection READ.
    pub read: bool,
    /// Updates closed.
    pub update_closed: bool,
    /// Creates closed.
    pub create_closed: bool,
    /// Deletes closed.
    pub delete_closed: bool,
    /// The owner decisions.
    pub owner: OwnerAdmission,
    /// The system permission names the caller's profile holds (kn-dev spec p2/47 C3).
    pub held: BTreeSet<String>,
}

/// The write a name pass judges.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Write {
    /// A create.
    Create,
    /// An update.
    Update,
}

impl WriteAdmission {
    /// The access stage's constructor. Scan-pinned to core-authz.
    #[doc(hidden)]
    pub fn from_access_stage(facts: AdmissionFacts) -> Self {
        let mut restricted = facts.read_only;
        restricted.extend(facts.hidden.iter().cloned());
        Self {
            restricted,
            hidden: facts.hidden,
            read: facts.read,
            update_closed: facts.update_closed,
            create_closed: facts.create_closed,
            delete_closed: facts.delete_closed,
            exempt: BTreeSet::new(),
            deleted: BTreeSet::new(),
            owner: facts.owner,
            held: facts.held,
        }
    }

    /// An admission restricting nothing, with READ: a closed route's, and a test's.
    fn open() -> Self {
        Self {
            read: true,
            ..Self::default()
        }
    }

    /// Whether the caller holds collection READ.
    pub fn can_read(&self) -> bool {
        self.read
    }

    /// Whether `name` is a field the caller may not write.
    pub fn restricts(&self, name: &str) -> bool {
        self.restricted.contains(name) && !self.exempt.contains(name)
    }

    /// Whether a field error at `name` would name a field the caller may not write. A cascade's
    /// exemption admits the clear, not the error (spec p2/25 → Cascades).
    pub fn hides_errors_at(&self, name: &str) -> bool {
        self.restricted.contains(name)
    }

    /// Whether the caller's profile holds the system permission `name` (kn-dev spec p2/47 C3).
    pub fn holds(&self, name: &str) -> bool {
        self.held.contains(name)
    }

    /// The caller's owner decisions.
    pub fn owner(&self) -> OwnerAdmission {
        self.owner
    }

    /// Whether `name` is a reference this request's cascade clears.
    pub fn clears(&self, name: &str) -> bool {
        self.exempt.contains(name)
    }

    /// Whether `body` only clears references `stored` still points into the deleted set (spec
    /// p2/25 → Cascades): the one update of a row outside the caller's edit scope a delete implies.
    pub fn is_cascade_clear(
        &self,
        stored: &serde_json::Map<String, serde_json::Value>,
        body: &serde_json::Map<String, serde_json::Value>,
    ) -> bool {
        !body.is_empty()
            && body.iter().all(|(name, value)| {
                value.is_null()
                    && self.exempt.contains(name)
                    && stored
                        .get(name)
                        .and_then(serde_json::Value::as_str)
                        .is_some_and(|id| self.deleted.contains(id))
            })
    }

    /// Whether `name` is hidden from the caller.
    pub fn hides(&self, name: &str) -> bool {
        self.hidden.contains(name)
    }

    /// Whether the closure closed `write` for the caller.
    pub fn closes(&self, write: Write) -> bool {
        match write {
            Write::Create => self.create_closed,
            Write::Update => self.update_closed,
        }
    }

    /// Whether the closure closed deletes for the caller.
    pub fn closes_delete(&self) -> bool {
        self.delete_closed
    }

    /// Whether a caller without READ may send `name`: a served stored attribute that is not
    /// restricted, computed, maintained, audit or server-only and, on an update, not immutable,
    /// derived or a picklist, because those compare against the stored row (spec p2/24 §7).
    pub fn writable_without_read(&self, collection: &Collection, name: &str, write: Write) -> bool {
        let Some(field) = collection.field(name) else {
            return false;
        };
        let fixed = write == Write::Update
            && (collection.is_immutable(name) || field.spec.derived || field.spec.picklist.is_some());
        !self.restricts(name)
            && !field.entry.computed
            && !field.spec.system_maintained
            && !field.audit
            && (!field.spec.server_only || field.spec.encrypted)
            && !fixed
    }
}

/// Makes an entry for a collection the request reaches later: a cascade's child.
pub trait AdmissionSource: std::fmt::Debug + Send + Sync {
    /// The entry of `collection`, from the bundle the request was admitted against. `None` when
    /// the bundle has no such collection: the write is refused.
    fn entry(&self, collection: &str) -> Option<WriteAdmission>;

    /// Whether the bundle the request was admitted against has the collection at all.
    fn knows(&self, collection: &str) -> bool;
}

/// The write admissions of one request.
#[derive(Clone, Debug)]
pub struct Admissions {
    entries: BTreeMap<String, WriteAdmission>,
    stamp: Option<AuthorizationVersion>,
    source: Option<Arc<dyn AdmissionSource>>,
    #[cfg(any(test, feature = "testing"))]
    open: bool,
}

impl Admissions {
    /// The access stage's constructor (core-authz; nowhere else): `stamp` the bundle every entry
    /// came from, `source` that bundle's view for a cascade.
    #[doc(hidden)]
    pub fn from_access_stage(stamp: Option<AuthorizationVersion>, source: Option<Arc<dyn AdmissionSource>>) -> Self {
        Self {
            entries: BTreeMap::new(),
            stamp,
            source,
            #[cfg(any(test, feature = "testing"))]
            open: false,
        }
    }

    /// The same admissions with `entry` for `collection`.
    #[must_use]
    pub fn with(mut self, collection: &str, entry: WriteAdmission) -> Self {
        self.entries.insert(collection.to_owned(), entry);
        self
    }

    /// The admissions of a route over `collection`, which must have `fieldGrants: false` (spec
    /// p2/24 → Writer ownership): it can never bypass a grant, because such a collection has
    /// none. Refused at run time on any other collection.
    pub fn closed_route(collection: &Collection) -> Result<Self, WriteError> {
        if collection.spec.field_grants {
            return Err(WriteError::Internal(format!(
                "closed route over field-governed collection {}",
                collection.name()
            )));
        }
        Ok(Self::from_access_stage(None, None).with(collection.name(), WriteAdmission::open()))
    }

    /// Admissions restricting nothing, for tests.
    #[cfg(any(test, feature = "testing"))]
    pub fn testing_open() -> Self {
        Self {
            open: true,
            ..Self::from_access_stage(None, None)
        }
    }

    /// The bundle stamp every entry came from.
    pub fn stamp(&self) -> Option<AuthorizationVersion> {
        self.stamp
    }

    /// The entry of `collection`.
    pub fn entry(&self, collection: &str) -> Option<std::borrow::Cow<'_, WriteAdmission>> {
        #[cfg(any(test, feature = "testing"))]
        if self.open {
            return Some(std::borrow::Cow::Owned(WriteAdmission::open()));
        }
        self.entries.get(collection).map(std::borrow::Cow::Borrowed)
    }

    /// Whether the caller can inspect the named fields of a related collection through the
    /// same pinned bundle as this write. Use for conditional lookups that run only when the
    /// caller names the related record.
    pub(crate) fn can_read_fields(&self, collection: &str, fields: &[&str]) -> bool {
        let entry = self.entry(collection).or_else(|| {
            self.source
                .as_ref()
                .and_then(|source| source.entry(collection))
                .map(std::borrow::Cow::Owned)
        });
        entry.is_some_and(|entry| entry.can_read() && fields.iter().all(|name| !entry.hidden.contains(*name)))
    }

    /// Whether the author of an expression can inspect `field` of `collection` (kn-dev spec p8/40
    /// R43): as [`Self::can_read_fields`], and a collection the pinned bundle does not have was
    /// made by this same write, since the write fence holds the bundle's revision, so there is
    /// nothing in it to hide from its author.
    pub(crate) fn can_author_over(&self, collection: &str, field: &str) -> bool {
        let made_here = !self.entries.contains_key(collection)
            && self.source.as_ref().is_some_and(|source| !source.knows(collection));
        made_here || self.can_read_fields(collection, &[field])
    }

    /// The admissions of a cascade into `collection`: its entry from the bundle if the request
    /// has none, keeping the closure's flags, with exactly `fields`, the references the plan
    /// clears, exempt, while the stored value still points at one of `deleted`. Clearing a hidden
    /// reference is the consequence of an admitted delete; failing it would turn a delete into a
    /// field oracle. Scan-pinned to `cascade.rs`.
    pub fn with_cascade(&self, collection: &str, fields: &[String], deleted: &[String]) -> Result<Self, WriteError> {
        let mut next = self.clone();
        #[cfg(any(test, feature = "testing"))]
        if self.open {
            return Ok(next);
        }
        let mut entry = match self.entries.get(collection) {
            Some(entry) => entry.clone(),
            None => self
                .source
                .as_ref()
                .and_then(|source| source.entry(collection))
                .ok_or_else(|| WriteError::Forbidden(forbidden_detail("edit", collection)))?,
        };
        entry.exempt.extend(fields.iter().cloned());
        entry.deleted.extend(deleted.iter().cloned());
        next.entries.insert(collection.to_owned(), entry);
        Ok(next)
    }
}

/// The detail of a refused operation.
pub fn forbidden_detail(action: &str, collection: &str) -> String {
    format!("Insufficient permissions for {action} on {collection}")
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    fn entry() -> WriteAdmission {
        WriteAdmission::from_access_stage(AdmissionFacts {
            hidden: BTreeSet::from(["secret".to_owned()]),
            read_only: BTreeSet::from(["fixed".to_owned()]),
            read: true,
            ..AdmissionFacts::default()
        })
    }

    /// Kn-dev spec p2/47 C3: the held permissions are a fact of the admission, and a cascade's
    /// entry keeps them.
    #[test]
    fn held_permissions_are_a_fact() {
        let held = WriteAdmission::from_access_stage(AdmissionFacts {
            held: BTreeSet::from(["OVERRIDE_SEAL".to_owned()]),
            read: true,
            ..AdmissionFacts::default()
        });
        assert!(held.holds("OVERRIDE_SEAL"));
        assert!(!held.holds("MODIFY_ALL_DATA"));
        assert!(!WriteAdmission::open().holds("OVERRIDE_SEAL"));
        let admissions = Admissions::from_access_stage(None, None).with("child", held);
        let cascaded = admissions.with_cascade("child", &[], &[]).unwrap();
        assert!(cascaded.entry("child").unwrap().holds("OVERRIDE_SEAL"));
    }

    #[test]
    fn hidden_and_read_only_are_restricted() {
        let entry = entry();
        assert!(entry.restricts("secret") && entry.hides("secret"));
        assert!(entry.restricts("fixed") && !entry.hides("fixed"));
        assert!(!entry.restricts("open"));
    }

    #[test]
    fn a_cascade_exempts_exactly_the_planned_references() {
        let admissions = Admissions::from_access_stage(None, None).with("child", entry());
        let cascaded = admissions.with_cascade("child", &["secret".to_owned()], &[]).unwrap();
        let child = cascaded.entry("child").unwrap();
        assert!(!child.restricts("secret"));
        assert!(child.restricts("fixed"));
        assert!(admissions.entry("child").unwrap().restricts("secret"));
    }

    #[test]
    fn a_cascade_with_no_entry_and_no_source_is_refused() {
        let admissions = Admissions::from_access_stage(None, None);
        assert!(matches!(
            admissions.with_cascade("child", &[], &[]),
            Err(WriteError::Forbidden(_))
        ));
    }
}
