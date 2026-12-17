//! Database errors by kind (spec p1/08 C23), and constraint names mapped to their fields by
//! computing every field's constraint name from the definition, never by parsing the name.

use core_model::{Collection, Origin};
use kn_db::DbError;
use kn_db::ddl::names;

/// PostgreSQL's longest identifier, in bytes.
const NAME_MAX: usize = 63;

/// The name PostgreSQL gives a constraint it names itself (`makeObjectName`): `<table>_<columns>_<label>`,
/// the table and columns parts shortened, the longer first, until the name fits 63 bytes.
fn postgres_default(table: &str, columns: &str, label: &str) -> String {
    let available = NAME_MAX - (label.len() + 2);
    let (mut a, mut b) = (table.len(), columns.len());
    while a + b > available {
        if a > b {
            a -= 1;
        } else {
            b -= 1;
        }
    }
    // Identifiers are ASCII (package check 1, spec p1/07 naming).
    let cut = |s: &str, n: usize| s.get(..n).unwrap_or(s).to_owned();
    format!("{}_{}_{label}", cut(table, a), cut(columns, b))
}

/// The names a unique constraint on `column` may have: the user-table unique index, or the
/// name PostgreSQL gives `UNIQUE (tenant_id, column)` or `UNIQUE (column)` on a system table.
fn unique_names(collection: &Collection, column: &str) -> Vec<String> {
    match collection.origin {
        Origin::User => vec![names::unique(collection.table(), column)],
        _ => vec![
            postgres_default(collection.table(), &format!("tenant_id_{column}"), "key"),
            postgres_default(collection.table(), column, "key"),
        ],
    }
}

/// The names a reference constraint on `column` may have.
fn reference_names(collection: &Collection, column: &str) -> Vec<String> {
    match collection.origin {
        Origin::User => vec![names::reference(collection.table(), column)],
        _ => vec![
            postgres_default(collection.table(), &format!("tenant_id_{column}"), "fkey"),
            postgres_default(collection.table(), column, "fkey"),
        ],
    }
}

/// The field a unique constraint named `constraint` is on.
pub fn unique_field<'c>(collection: &'c Collection, constraint: &str) -> Option<&'c str> {
    collection
        .fields
        .iter()
        .filter(|f| f.has_unique_index())
        .find(|f| unique_names(collection, &f.column).iter().any(|n| n == constraint))
        .map(|f| f.name())
        .or_else(|| natural_key_field(collection, constraint))
}

/// The last field of a system collection's composite natural key, when `constraint` is the name
/// PostgreSQL gives its `UNIQUE (tenant_id, <key columns>)` (spec p2/04: one grant per profile
/// and target).
fn natural_key_field<'c>(collection: &'c Collection, constraint: &str) -> Option<&'c str> {
    if collection.origin == Origin::User {
        return None;
    }
    let key = collection.natural_key();
    if key.len() < 2 {
        return None;
    }
    let fields: Vec<&core_model::Field> = key.iter().map(|name| collection.field(name)).collect::<Option<_>>()?;
    let columns: Vec<&str> = fields.iter().map(|f| f.column.as_str()).collect();
    let name = postgres_default(collection.table(), &format!("tenant_id_{}", columns.join("_")), "key");
    (name == constraint).then(|| fields.last().map(|f| f.name())).flatten()
}

/// The fields, in key order, of the unique key whose index is named `constraint` (spec p2/05 →
/// Unique constraints contract): a field's own unique index, or a `uniqueConstraints` item.
pub fn unique_key<'c>(collection: &'c Collection, constraint: &str) -> Option<Vec<&'c str>> {
    if let Some(field) = unique_field(collection, constraint) {
        return Some(vec![field]);
    }
    if collection.origin != Origin::User {
        return None;
    }
    collection
        .unique_keys
        .iter()
        // Kn-dev spec p9/03 R31: a `node` key's index leads with `org_node_id`, so its name does.
        .find(|k| {
            names::unique_key_scoped(
                collection.table(),
                &k.columns,
                core_storage::plan::unique_scope(k.scope),
            ) == constraint
        })
        .map(|k| k.fields.iter().map(String::as_str).collect())
}

/// The range key whose exclusion constraint is named `constraint` (kn-dev spec p2/48 R9, R11):
/// every key's name is computed from the definition, never parsed.
pub fn range_key<'c>(collection: &'c Collection, constraint: &str) -> Option<&'c core_model::RangeKey> {
    // A packaged collection's keys too (kn-dev spec p10/03 C6): its migration names the constraint
    // as kn-db computes it.
    collection.range_keys.iter().find(|k| {
        names::range_key(
            collection.table(),
            &k.key_columns,
            &k.from_column,
            &k.to_column,
            range_kind(k.kind),
            core_storage::plan::unique_scope(k.scope),
        ) == constraint
    })
}

/// The data layer's kind of a collection's range kind.
pub fn range_kind(kind: core_model::RangeKind) -> kn_db::RangeKind {
    match kind {
        core_model::RangeKind::Date => kn_db::RangeKind::Date,
        core_model::RangeKind::DateTime => kn_db::RangeKind::DateTime,
    }
}

/// The reference field a foreign key named `constraint` is on.
pub fn reference_field<'c>(collection: &'c Collection, constraint: &str) -> Option<&'c str> {
    collection
        .fields
        .iter()
        .filter(|f| f.target().is_some())
        .find(|f| reference_names(collection, &f.column).iter().any(|n| n == constraint))
        .map(|f| f.name())
}

/// What a database error means for a request, before the statement's own context.
#[derive(Debug, PartialEq, Eq)]
pub enum Kind {
    /// `57014`: `503 QUERY_TIMEOUT`.
    Timeout,
    /// A pool timeout, `40P01`, `40001`, `55P03`: `503 DATABASE_BUSY`.
    Busy,
    /// `42703`, `42P01`: the definition changed under the request (C21).
    StaleDefinition,
    /// `23505` on this constraint.
    Unique(String),
    /// `23P01` on this constraint: a range key's exclusion (kn-dev spec p2/48 R9).
    Exclusion(String),
    /// `23503` on this constraint.
    ForeignKey(String),
    /// Anything else: `500`, logged as a defect (`42501`, the grammar's `22P02`, `22007`,
    /// `22008`, `42883`, …).
    Defect,
}

/// The kind of `error`.
pub fn kind(error: &DbError) -> Kind {
    match error {
        DbError::StatementTimeout => Kind::Timeout,
        DbError::PoolTimeout | DbError::Deadlock | DbError::SerializationFailure | DbError::LockTimeout => Kind::Busy,
        DbError::UndefinedColumn(_) | DbError::UndefinedTable(_) => Kind::StaleDefinition,
        DbError::UniqueViolation { constraint } => Kind::Unique(constraint.clone()),
        DbError::ExclusionViolation { constraint } => Kind::Exclusion(constraint.clone()),
        DbError::ForeignKey { constraint } => Kind::ForeignKey(constraint.clone()),
        _ => Kind::Defect,
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;
    use crate::testing::registry;

    /// C23 (finding 16): a name past 63 bytes is computed as PostgreSQL computes it.
    #[test]
    fn constraint_names_are_computed_not_parsed() {
        let long = "a".repeat(40);
        let name = postgres_default(&long, &format!("tenant_id_{}", "b".repeat(40)), "key");
        assert_eq!(name.len(), 63);
        assert!(name.starts_with(&"a".repeat(28)), "{name}");
        assert_eq!(
            postgres_default("gadget", "tenant_id_code", "key"),
            "gadget_tenant_id_code_key"
        );
        let registry = registry();
        let mut user = registry.get("gadgets").unwrap().clone();
        user.origin = Origin::User;
        for field in &mut user.fields {
            if field.spec.name == "name" {
                field.spec.unique = true;
            }
        }
        assert_eq!(unique_field(&user, &names::unique("gadget", "name")), Some("name"));
        assert_eq!(unique_field(&user, "gadget_name_key"), None);
        assert_eq!(
            reference_field(&user, &names::reference("gadget", "owner")),
            Some("owner")
        );
        // Unmapped: the primary key, the tenant key and the tenant check (a `23514` on it is a
        // defect, spec p2/12).
        for name in [
            names::primary_key("gadget"),
            names::tenant_key("gadget"),
            names::tenant_check("gadget"),
        ] {
            assert_eq!(unique_field(&user, &name), None);
            assert_eq!(reference_field(&user, &name), None);
        }
    }

    /// Spec p2/04 R3–R5: a race on a grant's composite natural key maps to its last field, so it
    /// answers `409 UNIQUE_VIOLATION` like a one-field key.
    #[test]
    fn composite_natural_key_maps_to_its_last_field() {
        // Core's package without its platform files, which need kn-core's declared resources.
        let files: Vec<(&str, &str)> = core_model::package::CORE_FILES
            .iter()
            .filter(|(p, _)| !p.starts_with("platform/"))
            .copied()
            .collect();
        let package = core_model::Package::parse(&files, &core_model::kernel::collections(), "0.0.0").unwrap();
        let registry = core_model::SystemCollectionRegistry::build(
            package,
            Vec::new(),
            &[],
            core_model::registry::DEFAULT_REGEX_BACKTRACK_LIMIT,
        )
        .unwrap();
        for (collection, constraint, field) in [
            (
                "profile-system-permissions",
                // PostgreSQL cuts the longer part of a name over 63 characters.
                "profile_system_permission_tenant_id_profile_id_permission_n_key",
                "permissionName",
            ),
            (
                "profile-object-permissions",
                "profile_object_permission_tenant_id_profile_id_collection_i_key",
                "collectionId",
            ),
            (
                "profile-field-permissions",
                "profile_field_permission_tenant_id_profile_id_field_id_key",
                "fieldId",
            ),
            ("profiles", "profile_tenant_id_name_key", "name"),
        ] {
            assert_eq!(unique_field(registry.get(collection).unwrap(), constraint), Some(field));
        }
    }

    /// C23: every kind of database error.
    #[test]
    fn kinds() {
        assert_eq!(kind(&DbError::StatementTimeout), Kind::Timeout);
        assert_eq!(kind(&DbError::Deadlock), Kind::Busy);
        assert_eq!(kind(&DbError::SerializationFailure), Kind::Busy);
        assert_eq!(kind(&DbError::PoolTimeout), Kind::Busy);
        assert_eq!(kind(&DbError::UndefinedColumn("x".into())), Kind::StaleDefinition);
        assert_eq!(kind(&DbError::PermissionDenied("x".into())), Kind::Defect);
    }

    /// Kn-dev spec p2/48 R9: `23P01` is an exclusion on its constraint, and the constraint maps
    /// to its range key by its computed name, never by parsing it.
    #[test]
    fn exclusion_kind() {
        let name = "rk_gadget_0123456789ab";
        assert_eq!(
            kind(&DbError::ExclusionViolation {
                constraint: name.into()
            }),
            Kind::Exclusion(name.into())
        );
        let registry = registry();
        let mut user = registry.get("gadgets").unwrap().clone();
        user.origin = Origin::User;
        let key = core_model::RangeKey {
            key: vec!["name".into()],
            key_columns: vec!["name".into()],
            from: "createdAt".into(),
            from_column: "created_at".into(),
            to: "updatedAt".into(),
            to_column: "updated_at".into(),
            kind: core_model::RangeKind::DateTime,
            scope: core_model::UniqueScope::Node,
        };
        user.range_keys = vec![key.clone()];
        let computed = names::range_key(
            user.table(),
            &["name"],
            "created_at",
            "updated_at",
            kn_db::RangeKind::DateTime,
            kn_db::UniqueScope::Node,
        );
        assert_eq!(range_key(&user, &computed), Some(&key));
        assert_eq!(key.fields(), ["name", "createdAt", "updatedAt"]);
        // Another scope or kind is another constraint; an unknown name maps to nothing.
        assert_eq!(range_key(&user, name), None);
        assert_eq!(range_key(&user, &names::unique_key(user.table(), &["name"])), None);
    }
}
