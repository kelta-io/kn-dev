//! `GET /api/{collection}/{id}` (spec p1/08 R5, R6): by id, or, when the id is no UUID, by the
//! collection's display field if that field is unique and required.

use core_model::Collection;
use uuid::Uuid;

use crate::grammar::{QueryField, Typed, query_field, typed};

/// How a `GET` finds its record.
#[derive(Clone, Debug, PartialEq)]
pub enum Lookup {
    /// By id.
    Id(Uuid),
    /// By the display field (R6).
    DisplayField(QueryField, Typed),
    /// Nothing can match: `404` (R5, R6).
    Nothing,
    /// The id is shaped like an id and is not this collection's (kn-dev spec p10/09 R21, R25): `404`
    /// with the reason.
    BadId(core_model::IdProblem),
}

/// The lookup of `raw` in `collection`.
pub fn lookup(collection: &Collection, raw: &str) -> Lookup {
    // Kn-dev spec p10/09 R21, R25, R26: a wire-shaped segment or a bare UUID is an id and never a
    // display value; the display lookup is for the rest.
    if kn_wire_id::is_wire_shaped(raw) || Uuid::try_parse(raw).is_ok() {
        return match collection.prefixes.stored_or_bare(collection.name(), raw) {
            Ok(id) => Lookup::Id(id),
            Err(problem) => Lookup::BadId(problem),
        };
    }
    let Some(name) = collection.spec.display_field.as_deref() else {
        return Lookup::Nothing;
    };
    let Some(field) = collection.field(name).filter(|f| f.spec.unique && f.required) else {
        return Lookup::Nothing;
    };
    let Some(field) = query_field(collection, field.name()) else {
        return Lookup::Nothing;
    };
    match typed(&field, raw) {
        Some(value) => Lookup::DisplayField(field, value),
        None => Lookup::Nothing,
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;
    use crate::testing::gadgets;

    /// R6: the display field is used only when it is unique and required, and only for an id
    /// that is no UUID.
    #[test]
    fn display_field_only_when_unique_and_required() {
        let mut collection = gadgets();
        assert_eq!(lookup(&collection, "widget-1"), Lookup::Nothing);
        collection.spec.display_field = Some("name".into());
        // `name` is required but not unique.
        assert_eq!(lookup(&collection, "widget-1"), Lookup::Nothing);
        for field in &mut collection.fields {
            if field.spec.name == "name" {
                field.spec.unique = true;
            }
        }
        assert!(matches!(
            lookup(&collection, "widget-1"),
            Lookup::DisplayField(ref f, Typed::Text(ref v)) if f.name == "name" && v == "widget-1"
        ));
        let id = "0192f1a2-b3c4-7d5e-8f70-8192a3b4c5d6";
        assert_eq!(lookup(&collection, id), Lookup::Id(Uuid::parse_str(id).unwrap()));
        // Unique but not required.
        for field in &mut collection.fields {
            if field.spec.name == "name" {
                field.required = false;
            }
        }
        assert_eq!(lookup(&collection, "widget-1"), Lookup::Nothing);
    }

    /// Spec p2/21 R8: a protected display field answers no lookup by value.
    #[test]
    fn a_protected_display_field_is_no_lookup() {
        let mut collection = gadgets();
        collection.spec.display_field = Some("name".into());
        for field in &mut collection.fields {
            if field.spec.name == "name" {
                field.spec.unique = true;
                field.spec.encrypted = true;
            }
        }
        assert_eq!(lookup(&collection, "widget-1"), Lookup::Nothing);
    }
}
