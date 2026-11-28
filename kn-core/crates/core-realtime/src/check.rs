//! The per-event check (spec p2/02 → The per-event check): whether one record event reaches a
//! subscription, from its read scope and the event's images, in memory.
//!
//! | Scope | `CREATED` | `UPDATED` | `DELETED` |
//! |---|---|---|---|
//! | `All` | deliver | deliver | deliver |
//! | `Rows(p)` | `p(data)` | `p(previousData)` or `p(data)` | `p(data)` (the record before the delete) |
//!
//! An answer the images cannot give (a slim event, or `p` naming a field absent from an image)
//! is [`Verdict::Undecidable`]: a create or update is re-read as the subscriber; a delete is not
//! delivered (D9).

use core_model::Collection;
use core_query::ReadScope;
use core_query::eval::{Image, matches};

/// A record event's change type.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Change {
    /// `CREATED`.
    Created,
    /// `UPDATED`.
    Updated,
    /// `DELETED`.
    Deleted,
}

impl Change {
    /// The contract's name.
    pub fn as_str(self) -> &'static str {
        match self {
            Change::Created => "CREATED",
            Change::Updated => "UPDATED",
            Change::Deleted => "DELETED",
        }
    }

    /// From the contract's name.
    pub fn parse(name: &str) -> Option<Self> {
        match name {
            "CREATED" => Some(Change::Created),
            "UPDATED" => Some(Change::Updated),
            "DELETED" => Some(Change::Deleted),
            _ => None,
        }
    }
}

/// The images of one event: `data` (after a create or update, before a delete) and
/// `previousData` (before an update); both `None` in a slim event.
#[derive(Clone, Copy, Debug)]
pub struct Images<'a> {
    /// `data`.
    pub data: Option<&'a Image>,
    /// `previousData`.
    pub previous: Option<&'a Image>,
}

/// What the check decided for one subscription.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    /// Send the change.
    Deliver,
    /// The subscriber may not see this record (`filtered{reason="no-access"}`).
    NoAccess,
    /// The images cannot decide: re-read a create or update; never deliver a delete.
    Undecidable,
}

fn on(scope: &ReadScope, image: Option<&Image>) -> Option<bool> {
    matches(scope.conditions(), image?)
}

/// The field rule (spec p2/24 §5.5), ahead of [`check`], whose early return looks at rows only:
/// an `UPDATED` reaches a subscriber with a restriction on the collection only when `changed`
/// holds a name that subscriber reads and that is neither an audit attribute nor server-only. A
/// name the definitions no longer hold counts as not readable.
pub fn field_admits(scope: &ReadScope, collection: &Collection, change: Change, changed: &[String]) -> bool {
    if change != Change::Updated {
        return true;
    }
    let restricted = collection
        .fields
        .iter()
        .any(|field| !field.spec.server_only && !scope.admits_field(field.name()));
    !restricted
        || changed.iter().any(|name| {
            collection
                .field(name)
                .is_some_and(|field| !field.audit && !field.spec.server_only && scope.admits_field(name))
        })
}

/// The check of the table above.
pub fn check(scope: &ReadScope, change: Change, images: Images<'_>) -> Verdict {
    if scope.is_all() {
        return Verdict::Deliver;
    }
    let decided = match change {
        Change::Created | Change::Deleted => on(scope, images.data),
        Change::Updated => match (on(scope, images.previous), on(scope, images.data)) {
            // A record leaving or entering the view is a change the subscriber must see.
            (Some(true), _) | (_, Some(true)) => Some(true),
            (Some(false), Some(false)) => Some(false),
            _ => None,
        },
    };
    match decided {
        Some(true) => Verdict::Deliver,
        Some(false) => Verdict::NoAccess,
        None => Verdict::Undecidable,
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use core_catalogs::{StorageConfig, StorageType};
    use core_query::grammar::{Condition, QueryField, Typed};
    use core_query::operator::Operator;
    use serde_json::json;

    use super::*;

    const ME: &str = "0195a1b2-0000-7000-8000-00000000000a";
    const OTHER: &str = "0195a1b2-0000-7000-8000-00000000000b";

    fn owner_field() -> QueryField {
        QueryField {
            name: "owner".into(),
            column: "owner".into(),
            storage: StorageType::Reference,
            config: StorageConfig::default(),
            type_name: "LOOKUP".into(),
            codec: None,
        }
    }

    fn mine() -> ReadScope {
        ReadScope::testing_rows(vec![Condition::Compare {
            field: owner_field(),
            op: Operator::Eq,
            value: Typed::Uuid(ME.parse().unwrap()),
        }])
    }

    fn image(owner: &str) -> Image {
        json!({"id": "0195a1b2-0000-7000-8000-000000000001", "owner": owner})
            .as_object()
            .unwrap()
            .clone()
    }

    fn without_owner() -> Image {
        json!({"id": "0195a1b2-0000-7000-8000-000000000001"})
            .as_object()
            .unwrap()
            .clone()
    }

    /// C3: every cell of the table, with images in and out of the scope, and every undecidable
    /// form (a slim event, a field absent from an image).
    #[test]
    fn rows_scope_matrix() {
        use Change::*;
        use Verdict::*;
        let (i, o, a) = (&image(ME), &image(OTHER), &without_owner());
        let images = |data, previous| Images { data, previous };
        let cases: Vec<(ReadScope, Change, Images<'_>, Verdict)> = vec![
            // All: always.
            (ReadScope::testing_all(), Created, images(Some(o), None), Deliver),
            (ReadScope::testing_all(), Updated, images(Some(o), Some(o)), Deliver),
            (ReadScope::testing_all(), Deleted, images(Some(o), None), Deliver),
            (ReadScope::testing_all(), Created, images(None, None), Deliver),
            // CREATED: p(data).
            (mine(), Created, images(Some(i), None), Deliver),
            (mine(), Created, images(Some(o), None), NoAccess),
            (mine(), Created, images(Some(a), None), Undecidable),
            (mine(), Created, images(None, None), Undecidable),
            // UPDATED: p(previousData) or p(data).
            (mine(), Updated, images(Some(i), Some(i)), Deliver),
            (mine(), Updated, images(Some(o), Some(i)), Deliver),
            (mine(), Updated, images(Some(i), Some(o)), Deliver),
            (mine(), Updated, images(Some(o), Some(o)), NoAccess),
            (mine(), Updated, images(Some(i), Some(a)), Deliver),
            (mine(), Updated, images(Some(a), Some(o)), Undecidable),
            (mine(), Updated, images(Some(o), Some(a)), Undecidable),
            (mine(), Updated, images(None, None), Undecidable),
            // DELETED: p(data), the record before the delete.
            (mine(), Deleted, images(Some(i), None), Deliver),
            (mine(), Deleted, images(Some(o), None), NoAccess),
            (mine(), Deleted, images(Some(a), None), Undecidable),
            (mine(), Deleted, images(None, None), Undecidable),
        ];
        for (scope, change, images, expected) in cases {
            assert_eq!(
                check(&scope, change, images),
                expected,
                "{change:?} {images:?} {scope:?}"
            );
        }
    }

    #[test]
    fn change_names_round_trip() {
        for change in [Change::Created, Change::Updated, Change::Deleted] {
            assert_eq!(Change::parse(change.as_str()), Some(change));
        }
        assert_eq!(Change::parse("created"), None);
    }
}
