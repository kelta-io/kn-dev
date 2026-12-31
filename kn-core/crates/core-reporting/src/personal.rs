//! What is personal (kn-dev spec p11/03 R16): a field classified `pii` or `sensitive`, a reference
//! whose record is shown by such a field, and everything about a user. **Security path.**

use core_metadata::related;
use core_model::{Classification, Collection};
use core_query::grammar::{QueryField, base_name};
use core_query::report::{Column, Join, Scoped};

use crate::access::{Asking, Found};

/// The collection of a workspace's people.
const USERS: &str = "users";

fn classified(collection: &Collection, name: &str) -> bool {
    collection
        .field(base_name(collection, name))
        .and_then(|field| field.spec.classification)
        .is_some()
}

/// Whether a field is never to leave, whatever the workspace chose.
pub(crate) fn secret(collection: &Collection, name: &str) -> bool {
    collection
        .field(base_name(collection, name))
        .is_some_and(|field| field.spec.server_only || field.spec.classification == Some(Classification::Secret))
}

/// Whether the record of `target` is shown by something personal. One the caller cannot open says
/// nothing about itself, so it counts as personal.
fn personal_target(asking: &Asking<'_>, target: &str) -> bool {
    target == USERS
        || asking.collection(target).is_none_or(|at| {
            at.collection
                .spec
                .display_field
                .as_deref()
                .is_some_and(|name| classified(&at.collection, name))
        })
}

/// Whether `field` of `at`, or the record it names, is personal.
fn own(asking: &Asking<'_>, at: &Collection, field: &QueryField) -> bool {
    at.name() == USERS
        || classified(at, &field.name)
        || at
            .field(&field.name)
            .and_then(related::link)
            .is_some_and(|target| personal_target(asking, target))
}

/// Whether the field at the end of a path is personal, through what it passes too.
pub(crate) fn found(asking: &Asking<'_>, root: &Scoped, found: &Found) -> bool {
    let mut at = root;
    for (reference, target) in &found.steps {
        // A path through a person ends in something about them.
        if target == USERS || classified(&at.collection, &reference.name) {
            return true;
        }
        match asking.collection(target) {
            Some(next) => at = next,
            None => return true,
        }
    }
    own(asking, &found.collection, &found.field)
}

/// [`found`] for a column of a checked definition.
pub(crate) fn column(asking: &Asking<'_>, root: &Scoped, joins: &[Join], column: &Column) -> bool {
    let mut part = column.part;
    let mut collection = &root.collection;
    let mut end = true;
    while let Some(join) = part.checked_sub(1).and_then(|j| joins.get(j)) {
        let Some(target) = &join.target else { return true };
        if end {
            collection = &target.collection;
            end = false;
        }
        let holder = match join.from.checked_sub(1).and_then(|j| joins.get(j)) {
            Some(from) => match &from.target {
                Some(from) => &from.collection,
                None => return true,
            },
            None => &root.collection,
        };
        if target.collection.name() == USERS || classified(holder, &join.reference.name) {
            return true;
        }
        part = join.from;
    }
    own(asking, collection, &column.field)
}
