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
//!
//! A subscription below the root of a `node` collection holds its scope without the reach
//! (kn-dev spec p9/05 R19): the reach of each image is the probe's answer ([`InReach`]), and an
//! image is admitted when it is in reach **and** the scope's other conditions match it. A reach
//! with no answer (no `orgNode` on the image) is undecidable, never satisfied.

use core_model::Collection;
use core_query::ReadScope;
use core_query::eval::{Image, in_reach_and, matches};
use uuid::Uuid;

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

/// Whether each image of an event is in one target's reach (kn-dev spec p9/05 R19), from the
/// probe: `None` for an image with no answer (absent, or without `orgNode`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct InReach {
    /// `data`'s.
    pub data: Option<bool>,
    /// `previousData`'s.
    pub previous: Option<bool>,
}

impl InReach {
    /// The answers for a target bound at `target` (`up`: `down-and-up`), from the probe's pairs
    /// and each image's `orgNode`.
    pub fn of(pairs: &core_org_tree::ReachPairs, target: Uuid, up: bool, images: Images<'_>) -> Self {
        let answer = |image: Option<&Image>| org_node(image?).map(|node| pairs.reaches(target, node, up));
        Self {
            data: answer(images.data),
            previous: answer(images.previous),
        }
    }
}

/// An image's `orgNode` (kn-dev spec p9/03 C8; p9/05 A2), if it holds one.
pub fn org_node(image: &Image) -> Option<Uuid> {
    image
        .get(core_model::tree::ORG_NODE_FIELD)
        .and_then(serde_json::Value::as_str)
        .and_then(|id| Uuid::try_parse(id).ok())
}

/// The nodes an event's images name (kn-dev spec p9/05 R19): `data`'s, and `previousData`'s.
pub fn event_nodes(images: Images<'_>) -> Vec<Uuid> {
    let mut nodes: Vec<Uuid> = [images.data, images.previous]
        .into_iter()
        .flatten()
        .filter_map(org_node)
        .collect();
    nodes.sort_unstable();
    nodes.dedup();
    nodes
}

fn on(scope: &ReadScope, image: Option<&Image>, reach: Option<Option<bool>>) -> Option<bool> {
    match reach {
        None => matches(scope.conditions(), image?),
        // In reach and the rest: a false reach decides without the image's fields.
        Some(reach) => in_reach_and(reach, image.and_then(|image| matches(scope.conditions(), image))),
    }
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

/// The check of the table above. `reach` is the probe's answer when the subscription holds a
/// reach apart (kn-dev spec p9/05 R19), `None` when no reach applies to it.
pub fn check(scope: &ReadScope, reach: Option<InReach>, change: Change, images: Images<'_>) -> Verdict {
    if scope.is_all() && reach.is_none() {
        return Verdict::Deliver;
    }
    let data = reach.map(|reach| reach.data);
    let previous = reach.map(|reach| reach.previous);
    let decided = match change {
        Change::Created | Change::Deleted => on(scope, images.data, data),
        // `(reach(previous) ∧ rest(previous)) ∨ (reach(data) ∧ rest(data))`.
        Change::Updated => match (on(scope, images.previous, previous), on(scope, images.data, data)) {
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
            money: None,
            defined: None,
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
                check(&scope, None, change, images),
                expected,
                "{change:?} {images:?} {scope:?}"
            );
        }
    }

    fn imgs<'a>(data: &'a Image, previous: Option<&'a Image>) -> Images<'a> {
        Images {
            data: Some(data),
            previous,
        }
    }

    fn at(owner: &str, node: Option<Uuid>) -> Image {
        let mut image = image(owner);
        if let Some(node) = node {
            image.insert(core_model::tree::ORG_NODE_FIELD.into(), json!(node.to_string()));
        }
        image
    }

    /// Kn-dev spec p9/05 R19: each image's reach comes from the probe's closure pairs and its
    /// `orgNode`: a node in the target's subtree (its own included), an ancestor's only with
    /// `down-and-up`, a sibling's never; an image without `orgNode` has no answer.
    #[test]
    fn reach_from_the_probe() {
        let (root, a, a1, b) = (Uuid::now_v7(), Uuid::now_v7(), Uuid::now_v7(), Uuid::now_v7());
        // The closure rows a probe for targets {A, A1} and events {A, A1, B, root} returns.
        let pairs = core_org_tree::ReachPairs::new([(a, a), (a, a1), (a1, a1), (root, a), (root, a1)]);
        let images = imgs;
        let (in_a1, in_a, in_b, in_root) = (at(ME, Some(a1)), at(ME, Some(a)), at(ME, Some(b)), at(ME, Some(root)));
        let answer = |target, up, data: &Image| InReach::of(&pairs, target, up, images(data, None)).data;
        assert_eq!(answer(a, false, &in_a1), Some(true), "a descendant's row");
        assert_eq!(answer(a, false, &in_a), Some(true), "its own node's row");
        assert_eq!(answer(a1, false, &in_a), Some(false), "an ancestor's row, down");
        assert_eq!(answer(a1, true, &in_a), Some(true), "an ancestor's row, down-and-up");
        assert_eq!(answer(a1, true, &in_root), Some(true), "the root's row, down-and-up");
        assert_eq!(answer(a, true, &in_b), Some(false), "a sibling's row, either way");
        assert_eq!(answer(a, false, &image(ME)), None, "no orgNode: no answer");
        let moved = InReach::of(&pairs, a1, false, images(&in_b, Some(&in_a1)));
        assert_eq!(
            moved,
            InReach {
                data: Some(false),
                previous: Some(true)
            }
        );
        assert_eq!(event_nodes(images(&in_b, Some(&in_a1))), {
            let mut nodes = vec![b, a1];
            nodes.sort_unstable();
            nodes
        });
        // A scope held without its reach: in reach and the rest, or nothing.
        let held = ReadScope::testing_rows(Vec::new());
        let reach = |data| Some(InReach { data, previous: None });
        assert_eq!(
            check(&held, reach(Some(true)), Change::Created, images(&in_a1, None)),
            Verdict::Deliver
        );
        assert_eq!(
            check(&held, reach(Some(false)), Change::Created, images(&in_a1, None)),
            Verdict::NoAccess
        );
        assert_eq!(
            check(&held, reach(None), Change::Created, images(&in_a1, None)),
            Verdict::Undecidable
        );
        assert_eq!(
            check(&held, reach(Some(false)), Change::Deleted, images(&in_a1, None)),
            Verdict::NoAccess
        );
        // In reach but outside the owner scope admits nothing.
        let other = at(OTHER, Some(a1));
        assert_eq!(
            check(&mine(), reach(Some(true)), Change::Created, images(&other, None)),
            Verdict::NoAccess
        );
        // A false reach decides even when the image cannot answer the rest.
        let bare = without_owner();
        assert_eq!(
            check(&mine(), reach(Some(false)), Change::Created, images(&bare, None)),
            Verdict::NoAccess
        );
        assert_eq!(
            check(&mine(), reach(Some(true)), Change::Created, images(&bare, None)),
            Verdict::Undecidable
        );
        // An all-row scope that held a reach still waits for the reach's answer.
        assert_eq!(
            check(
                &ReadScope::testing_all(),
                reach(None),
                Change::Created,
                images(&in_a1, None)
            ),
            Verdict::Undecidable
        );
    }

    /// Kn-dev spec p9/05 R19, R21 (e): an `UPDATED` is delivered when `(reach(previous) ∧
    /// rest(previous)) ∨ (reach(data) ∧ rest(data))`: a record moving into or out of reach is
    /// heard, one moving between two nodes outside reach is not, and an image in reach that fails
    /// the owner scope admits nothing.
    #[test]
    fn update_admits_per_image() {
        let node = Some(Uuid::now_v7());
        let (i, o) = (at(ME, node), at(OTHER, node));
        let images = |data, previous| imgs(data, Some(previous));
        let reach = |data, previous| Some(InReach { data, previous });
        use Verdict::*;
        let cases = [
            // Into reach, out of reach, both, neither.
            (reach(Some(true), Some(false)), &i, &i, Deliver),
            (reach(Some(false), Some(true)), &i, &i, Deliver),
            (reach(Some(true), Some(true)), &i, &i, Deliver),
            (reach(Some(false), Some(false)), &i, &i, NoAccess),
            // In reach, but the owner scope admits neither image.
            (reach(Some(true), Some(true)), &o, &o, NoAccess),
            // In reach only before, the owner scope only after: neither image is both.
            (reach(Some(false), Some(true)), &i, &o, NoAccess),
            // One image undecided, the other false: undecidable.
            (reach(None, Some(false)), &i, &i, Undecidable),
            (reach(Some(true), None), &o, &i, Undecidable),
            // One image admitted decides.
            (reach(None, Some(true)), &i, &i, Deliver),
        ];
        for (reach, data, previous, expected) in cases {
            assert_eq!(
                check(&mine(), reach, Change::Updated, images(data, previous)),
                expected,
                "{reach:?} {data:?} {previous:?}"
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
