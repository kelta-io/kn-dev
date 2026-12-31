//! Personal rows (spec p2/22 → Personal rows, P1–P8): a row whose `personalField` is set is one
//! user's data in a config type. [`crate::Pipeline::for_owner`] is the one way to write one; a
//! pipeline without an owner never reaches one. The rows are outside every config surface: the
//! walk, the items, the graph and the export see shared rows only (P3).

use core_model::Collection;
use serde_json::Value;
use uuid::Uuid;

use crate::error::{FieldError, WriteError};
use crate::store::Record;

/// The code of a request that names the field the server sets.
pub const PERSONAL_FIELD: &str = "personalField";

/// The user `record` belongs to: its `personalField`, or its `sharing.owner` (kn-dev spec p11/02
/// R3).
pub fn owner<'a>(collection: &Collection, record: &'a Record) -> Option<&'a str> {
    let field = collection.spec.user_field()?;
    record.get(field).and_then(Value::as_str)
}

/// *Is it owned?* The one question that decides whether a row is configuration: an owned one has
/// no version, no event and no place in a tree (P4, kn-dev spec p11/02 R3).
pub fn is_personal(collection: &Collection, record: &Record) -> bool {
    owner(collection, record).is_some()
}

/// P1, P2: the owner is the server's, never in a request.
///
/// An owner of a `sharing` collection changes only through a transfer (kn-dev spec p11/02 R2,
/// R14), so naming it is a write of an immutable field.
pub(crate) fn refuse_named_owner(collection: &Collection, body: &Record, transfer: bool) -> Result<(), WriteError> {
    if let Some(sharing) = &collection.spec.sharing {
        return if transfer || !body.contains_key(&sharing.owner) {
            Ok(())
        } else {
            Err(WriteError::Validation(vec![FieldError::new(
                &sharing.owner,
                "immutable",
                crate::messages::render("immutable", &[]),
            )]))
        };
    }
    match collection.spec.personal_field.as_deref() {
        Some(field) if body.contains_key(field) => Err(WriteError::Validation(vec![FieldError::new(
            field,
            PERSONAL_FIELD,
            format!("{field} is set by the server"),
        )])),
        _ => Ok(()),
    }
}

/// P1, P2: a pipeline reaches the shared rows without an owner, and only that owner's rows with
/// one. Anything else answers as a missing row, so an id reveals nothing.
///
/// A `sharing` row is reached by whom the access stage lets in (kn-dev spec p11/02 R8, R10).
///
/// With `personalRead: self` (kn-dev spec p8/27 R27) a signed-in actor also reaches the rows that
/// name them, and no one reaches another's, whatever they hold.
pub(crate) fn check_reach(
    collection: &Collection,
    stored: &Record,
    reader: Option<Uuid>,
    actor: &crate::actor::Actor,
) -> Result<(), WriteError> {
    if collection.spec.sharing.is_some() {
        return Ok(());
    }
    let own = collection.spec.personal_read.as_deref() == Some("self");
    let reader = match (reader, actor) {
        (None, crate::actor::Actor::User { user_id, .. }) if own => Some(*user_id),
        (reader, _) => reader,
    };
    let reachable = match (owner(collection, stored), reader) {
        (None, None) => true,
        (Some(owner), Some(reader)) => Uuid::parse_str(owner).is_ok_and(|owner| owner == reader),
        _ => false,
    };
    if reachable { Ok(()) } else { Err(WriteError::NotFound) }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use core_model::SystemCollectionRegistry;
    use serde_json::json;

    use super::*;
    use crate::actor::Actor;
    use crate::testing::registry_with;

    fn core_registry() -> SystemCollectionRegistry {
        registry_with(&[], Vec::new())
    }

    fn menus(registry: &SystemCollectionRegistry) -> &Collection {
        registry.get("ui-menus").unwrap()
    }

    fn row(owner: Option<Uuid>) -> Record {
        let mut record = Record::new();
        record.insert("ownerId".into(), json!(owner.map(|o| o.to_string())));
        record
    }

    /// P1, P2: each pipeline reaches its own rows only, and a miss is a `404`.
    #[test]
    fn a_pipeline_reaches_only_its_rows() {
        let registry = core_registry();
        let menus = menus(&registry);
        let (mine, theirs) = (Uuid::now_v7(), Uuid::now_v7());
        assert!(check_reach(menus, &row(None), None, &Actor::MIGRATE).is_ok());
        assert!(check_reach(menus, &row(Some(mine)), Some(mine), &Actor::MIGRATE).is_ok());
        for (stored, reader) in [
            (row(Some(mine)), None),
            (row(Some(mine)), Some(theirs)),
            (row(None), Some(mine)),
        ] {
            assert!(matches!(
                check_reach(menus, &stored, reader, &Actor::MIGRATE),
                Err(WriteError::NotFound)
            ));
        }
    }

    /// P1: a request never names the owner.
    #[test]
    fn a_request_never_names_the_owner() {
        let registry = core_registry();
        let WriteError::Validation(errors) = refuse_named_owner(menus(&registry), &row(None), false).unwrap_err()
        else {
            panic!("expected a field error");
        };
        assert_eq!(errors[0].pointer(), "/data/attributes/ownerId");
        assert!(refuse_named_owner(menus(&registry), &Record::new(), false).is_ok());
    }
}
