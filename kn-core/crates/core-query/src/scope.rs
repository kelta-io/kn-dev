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

use std::collections::BTreeSet;

use crate::grammar::Condition;

/// What a caller may read of one collection, once the access stage admitted the read: a row
/// predicate (the `AND` of its conditions; none for every row) and a field set (`None` for every
/// served field).
#[derive(Clone, Debug, PartialEq)]
pub struct ReadScope {
    rows: Option<Vec<Condition>>,
    fields: Option<BTreeSet<String>>,
}

impl ReadScope {
    /// **The access stage's constructor** (core-authz `read_scope`; nowhere else): `rows` the
    /// conditions narrowing hooks answered (`None`: every row), `fields` the intersection of
    /// their field sets (`None`: every served field).
    #[doc(hidden)]
    pub fn from_access_stage(rows: Option<Vec<Condition>>, fields: Option<BTreeSet<String>>) -> Self {
        Self { rows, fields }
    }

    /// Every row and every served field, for tests.
    #[cfg(any(test, feature = "testing"))]
    pub fn testing_all() -> Self {
        Self {
            rows: None,
            fields: None,
        }
    }

    /// The rows matching `conditions`, every served field, for tests.
    #[cfg(any(test, feature = "testing"))]
    pub fn testing_rows(conditions: Vec<Condition>) -> Self {
        Self {
            rows: Some(conditions),
            fields: None,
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
}
