//! A caller's read scope on a collection (spec p2/02 → Terms; spec p2/03 → Access contract):
//! what the access stage admits of a read. Every read path applies it: the list adds its
//! conditions to the query's filters, a `GET` and a re-read add them to the id lookup, each
//! include level and the aggregate add them to their statement, and the realtime check
//! evaluates them in memory on an event's images ([`crate::eval`]).
//!
//! **Only the access stage makes one** (spec p2/03 D5, rule 4's pattern): the fields are
//! private, the one constructor is [`ReadScope::from_access_stage`], and kn-core's
//! `read_scope_is_made_only_by_the_access_stage` test fails a build that calls it outside
//! core-authz's `read_scope` module. Tests build one with the `testing` feature.

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};

use core_model::{AuthorizationVersion, Collection};
use uuid::Uuid;

use crate::grammar::{Condition, Typed};

/// What a caller may read of one collection, once the access stage admitted the read: a row
/// predicate (the `AND` of its conditions; none for every row) and a field set (`None` for every
/// served field).
#[derive(Clone, Debug, PartialEq)]
pub struct ReadScope {
    rows: Option<Vec<Condition>>,
    fields: Option<BTreeSet<String>>,
    /// The bundle the decision came from (spec p2/24 P4); `None` on a framework gate.
    stamp: Option<AuthorizationVersion>,
    /// The readable field identities, for keys a stored version names by identity (§5.4).
    identities: Option<BTreeSet<Uuid>>,
    /// The governance tier: complete definitions, and nothing more (spec p2/24 §1).
    governance: bool,
    /// Served `JSON` fields reduced to some of their members (kn-dev spec p3/12 C6): each serves
    /// only the named members of its object, and no request may name it in a filter, a sort, a
    /// `groupBy` or a measure, since its stored value holds more than is served.
    reduced: BTreeMap<String, BTreeSet<String>>,
    /// `DEFINED_VALUES` fields and the keys of their `values` this caller may not read (kn-dev
    /// spec p10/11 R25): every read path leaves them out, as if the set did not define them.
    denied: BTreeMap<String, BTreeSet<String>>,
}

/// Whether locked row `stored` is inside a write's `conditions` (spec p2/25 → Writes). Undecidable
/// is outside: a caller never writes a row the scope cannot place.
///
/// The locked row was read by a statement that carried the reach (the point probe, kn-dev spec
/// p9/03 C5), so a [`Condition::Reach`] is answered `true` here.
pub fn in_scope(stored: &crate::eval::Image, conditions: &[Condition]) -> bool {
    conditions.is_empty() || crate::eval::matches_in_reach(conditions, stored, Some(true)) == Some(true)
}

impl ReadScope {
    /// **The access stage's constructor** (core-authz `read_scope`; nowhere else): `rows` the
    /// conditions narrowing hooks answered (`None`: every row), `fields` the intersection of
    /// their field sets (`None`: every served field), `stamp` the bundle that decided.
    #[doc(hidden)]
    pub fn from_access_stage(
        rows: Option<Vec<Condition>>,
        fields: Option<BTreeSet<String>>,
        stamp: Option<AuthorizationVersion>,
    ) -> Self {
        Self {
            rows,
            fields,
            stamp,
            identities: None,
            governance: false,
            reduced: BTreeMap::new(),
            denied: BTreeMap::new(),
        }
    }

    /// The same scope narrowed to a binding's reach (kn-dev spec p9/03 R20), intersected with
    /// every other row condition.
    #[doc(hidden)]
    #[must_use]
    pub fn with_reach(mut self, reach: crate::grammar::Reach) -> Self {
        self.rows.get_or_insert_with(Vec::new).push(Condition::Reach(reach));
        self
    }

    /// The same scope with one more row condition, intersected with every other (kn-dev spec
    /// p9/07 R10, R14, R16: a node admin's reach over the org tree's system collections).
    #[doc(hidden)]
    #[must_use]
    pub fn with_condition(mut self, condition: Condition) -> Self {
        self.rows.get_or_insert_with(Vec::new).push(condition);
        self
    }

    /// The same scope serving at most `allowed` (kn-dev spec p9/07 R17), intersected with the
    /// fields it already serves.
    #[doc(hidden)]
    #[must_use]
    pub fn restrict_fields(mut self, allowed: &[&str]) -> Self {
        let allowed: BTreeSet<String> = allowed.iter().map(|f| (*f).to_owned()).collect();
        self.fields = Some(match self.fields.take() {
            Some(fields) => fields.intersection(&allowed).cloned().collect(),
            None => allowed,
        });
        self
    }

    /// The same scope without its reach (kn-dev spec p9/05 R19): what a realtime subscription
    /// keeps, so no event is ever decided against the node-id array the subscribe read (p9/03
    /// C19). `None` when the scope held no reach. The access stage puts a reach only as a
    /// top-level conjunct ([`Self::with_reach`]), so taking it out leaves the other conditions'
    /// meaning unchanged; [`Self::reach_is_top_level`] checks it.
    #[must_use]
    pub fn without_reach(&self) -> Option<Self> {
        let rows = self.rows.as_ref()?;
        if !rows.iter().any(|c| matches!(c, Condition::Reach(_))) {
            return None;
        }
        let mut scope = self.clone();
        scope.rows = Some(
            rows.iter()
                .filter(|c| !matches!(c, Condition::Reach(_)))
                .cloned()
                .collect(),
        );
        Some(scope)
    }

    /// The scope in words, for a comparison with the same caller's scope at another time (kn-dev
    /// spec p11/02 R28): equal marks admit the same rows by the same rules, and the same fields. The
    /// bundle stamp is left out, since every change of anyone's authorization moves it. A mark is
    /// hashed, never shown or parsed.
    pub fn mark(&self) -> String {
        let unstamped = Self {
            stamp: None,
            ..self.clone()
        };
        format!("{unstamped:?}")
    }

    /// Whether every [`Condition::Reach`] of the scope is a top-level conjunct, never inside an
    /// `Any` (kn-dev spec p9/05 R19).
    pub fn reach_is_top_level(&self) -> bool {
        fn nested(condition: &Condition) -> bool {
            match condition {
                Condition::Reach(_) => true,
                Condition::Any(inner) => inner.iter().any(nested),
                _ => false,
            }
        }
        self.conditions().iter().all(|c| match c {
            Condition::Any(inner) => !inner.iter().any(nested),
            _ => true,
        })
    }

    /// The same scope with the access stage's readable identities and governance answer.
    #[doc(hidden)]
    #[must_use]
    pub fn with_identities(mut self, identities: BTreeSet<Uuid>, governance: bool) -> Self {
        self.identities = Some(identities);
        self.governance = governance;
        self
    }

    /// The same scope with `field` reduced to `members` (kn-dev spec p3/12 C6): the access
    /// stage's only.
    #[doc(hidden)]
    #[must_use]
    pub fn with_reduced(mut self, field: &str, members: &[&str]) -> Self {
        self.reduced.insert(
            field.to_owned(),
            members.iter().map(|member| (*member).to_owned()).collect(),
        );
        self
    }

    /// Every row and every served field, for tests.
    #[cfg(any(test, feature = "testing"))]
    pub fn testing_all() -> Self {
        Self {
            rows: None,
            fields: None,
            stamp: None,
            identities: None,
            governance: true,
            reduced: BTreeMap::new(),
            denied: BTreeMap::new(),
        }
    }

    /// The rows matching `conditions`, every served field, for tests.
    #[cfg(any(test, feature = "testing"))]
    pub fn testing_rows(conditions: Vec<Condition>) -> Self {
        Self {
            rows: Some(conditions),
            fields: None,
            stamp: None,
            identities: None,
            governance: true,
            reduced: BTreeMap::new(),
            denied: BTreeMap::new(),
        }
    }

    /// The same scope limited to `fields`, for tests.
    #[cfg(any(test, feature = "testing"))]
    #[must_use]
    pub fn testing_fields(mut self, fields: &[&str]) -> Self {
        self.fields = Some(fields.iter().map(|f| (*f).to_owned()).collect());
        self
    }

    /// The conditions a read adds to its own: none when every row is admitted.
    pub fn conditions(&self) -> &[Condition] {
        self.rows.as_deref().unwrap_or_default()
    }

    /// `true` when no hook narrowed the rows.
    pub fn is_all(&self) -> bool {
        self.rows.is_none()
    }

    /// The field set, `None` for every served field.
    pub fn fields(&self) -> Option<&BTreeSet<String>> {
        self.fields.as_ref()
    }

    /// Whether the field set holds `name` (`id` always).
    pub fn admits_field(&self, name: &str) -> bool {
        name == "id" || self.fields.as_ref().is_none_or(|f| f.contains(name))
    }

    /// Whether keys are decided by identity; a framework gate's are not.
    pub fn restricts_identities(&self) -> bool {
        self.identities.is_some()
    }

    /// Whether the field identity `id` is readable.
    pub fn admits_identity(&self, id: Uuid) -> bool {
        self.identities.as_ref().is_none_or(|ids| ids.contains(&id))
    }

    /// Whether the caller is in the governance tier.
    pub fn governance(&self) -> bool {
        self.governance
    }

    /// The bundle stamp.
    pub fn stamp(&self) -> Option<AuthorizationVersion> {
        self.stamp
    }

    /// The members a reduced field serves (kn-dev spec p3/12 C6); `None` for a field served whole.
    pub fn reduced(&self, name: &str) -> Option<&BTreeSet<String>> {
        self.reduced.get(name)
    }

    /// The same scope with the keys of the `DEFINED_VALUES` field `field` that the caller may not
    /// read (kn-dev spec p10/11 R25). The access stage computes them from the definition sets.
    #[doc(hidden)]
    #[must_use]
    pub fn with_denied_keys(mut self, field: &str, keys: BTreeSet<String>) -> Self {
        if !keys.is_empty() {
            self.denied.insert(field.to_owned(), keys);
        }
        self
    }

    /// Whether any defined key is omitted.
    pub fn denies_defined_keys(&self) -> bool {
        !self.denied.is_empty()
    }

    /// The keys of `field`'s `values` this scope omits.
    pub fn denied_keys(&self, field: &str) -> Option<&BTreeSet<String>> {
        self.denied.get(field)
    }

    /// `record` (field name to stored value) without the defined keys the caller may not read
    /// (kn-dev spec p10/11 R25, R32): the object keeps its `set`.
    pub fn omit_denied(&self, record: &mut serde_json::Map<String, serde_json::Value>) {
        for field in self.denied.keys() {
            if let Some(value) = record.get_mut(field) {
                self.omit_denied_value(field, value);
            }
        }
    }

    /// Remove the unreadable keys of a single defined value, leaving its pin.
    pub fn omit_denied_value(&self, field: &str, value: &mut serde_json::Value) {
        if let Some(keys) = self.denied_keys(field)
            && let Some(values) = value.get_mut("values").and_then(serde_json::Value::as_object_mut)
        {
            values.retain(|key, _| !keys.contains(key));
        }
    }

    /// Every reduced field and the members it serves.
    pub fn reductions(&self) -> impl Iterator<Item = (&str, &BTreeSet<String>)> {
        self.reduced.iter().map(|(name, members)| (name.as_str(), members))
    }

    /// Whether `name` is a served field or to-many relationship of `collection` this scope hides
    /// (spec p2/24 §7 step 3), or a reduced field, which no request names either (kn-dev spec
    /// p3/12 C6). A server-only name is not: it is never reported as a visibility, and an unknown
    /// one stays the grammar's `400`.
    pub fn hides(&self, collection: &Collection, name: &str) -> bool {
        let served = crate::grammar::served_field(collection, name) || collection.to_many(name).is_some();
        served && (!self.admits_field(name) || self.reduced.contains_key(name))
    }

    /// `collection` as this scope may select it: a field outside the field set is treated like a
    /// server-only one, so no statement selects its column and no lookup matches on it. The type
    /// field of an admitted polymorphic reference stays selected (kn-dev spec p3/11 C3, p3/12 C6):
    /// the reference's linkage names its type, so a reader of the reference reads the type with it;
    /// the field itself is served as an attribute only when the set admits it.
    pub fn view<'c>(&self, collection: &'c Collection) -> Cow<'c, Collection> {
        let typed: BTreeSet<&str> = collection
            .fields
            .iter()
            .filter(|field| self.admits_field(field.name()))
            .filter_map(|field| field.type_field())
            .collect();
        let hidden = |name: &str| !self.admits_field(name) && !typed.contains(name);
        if !collection.fields.iter().any(|field| hidden(field.name())) {
            return Cow::Borrowed(collection);
        }
        let hidden: BTreeSet<String> = collection
            .fields
            .iter()
            .map(|field| field.name().to_owned())
            .filter(|name| hidden(name))
            .collect();
        let mut view = collection.clone();
        for field in view
            .fields
            .iter_mut()
            .filter(|field| hidden.contains(field.spec.name.as_str()))
        {
            field.spec.server_only = true;
        }
        Cow::Owned(view)
    }

    /// Whether the row predicate excludes the record `id` by id alone: a definition row removed
    /// from the caller's reads (spec p2/24 D3), which that caller may not write either.
    pub fn excludes(&self, id: Uuid) -> bool {
        self.conditions().iter().any(|condition| match condition {
            Condition::Compare {
                field,
                op,
                value: Typed::Uuid(excluded),
            } => field.name == "id" && *op == crate::operator::Operator::Neq && *excluded == id,
            _ => false,
        })
    }
}
