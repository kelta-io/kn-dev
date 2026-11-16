//! Names (storage contract, items 4 and 9): a field's column, set once when the field is
//! created (C6), and the 63-byte bound of every identifier (C8).

use kn_db::SystemColumn;

/// Postgres's identifier limit, in bytes.
pub const MAX_IDENTIFIER_BYTES: usize = 63;

/// The column of a field named `name`: today's snake_case rule (`ST/SqlIdentifiers.java:94-102`):
/// `([a-z])([A-Z])` → `$1_$2`, then `([A-Z]+)([A-Z][a-z])` → `$1_$2`, then lower case. A digit
/// before an upper-case letter gets no `_` (`field1Name` → `field1name`), as today.
pub fn column_name(name: &str) -> String {
    let chars: Vec<char> = name.chars().collect();
    // 1. `([a-z])([A-Z])` → `$1_$2`.
    let mut first = Vec::with_capacity(chars.len() + 4);
    for (i, &c) in chars.iter().enumerate() {
        first.push(c);
        if c.is_ascii_lowercase() && chars.get(i + 1).is_some_and(char::is_ascii_uppercase) {
            first.push('_');
        }
    }
    // 2. `([A-Z]+)([A-Z][a-z])` → `$1_$2`: an upper-case run of two or more followed by a
    // lower-case letter splits before its last upper-case letter.
    let mut second = String::with_capacity(first.len() + 4);
    let mut i = 0;
    while i < first.len() {
        if first[i].is_ascii_uppercase() {
            let start = i;
            while i < first.len() && first[i].is_ascii_uppercase() {
                i += 1;
            }
            let run = &first[start..i];
            let followed = first.get(i).is_some_and(char::is_ascii_lowercase);
            if run.len() >= 2 && followed {
                second.extend(&run[..run.len() - 1]);
                second.push('_');
                second.push(run[run.len() - 1]);
            } else {
                second.extend(run);
            }
        } else {
            second.push(first[i]);
            i += 1;
        }
    }
    // 3.
    second.to_ascii_lowercase()
}

/// Whether `column` is one of the user-table template's system columns.
pub fn is_system_column(column: &str) -> bool {
    SystemColumn::named(column).is_some()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// C6: today's examples, and the cases where today's rule differs from a naive one.
    #[test]
    fn column_name_is_snake_case_of_name() {
        for (name, column) in [
            ("createdAt", "created_at"),
            ("firstName", "first_name"),
            ("accountId", "account_id"),
            ("name", "name"),
            ("already_snake", "already_snake"),
            ("HTMLParser", "html_parser"),
            ("userID", "user_id"),
            ("userIDs", "user_i_ds"),
            ("ABC", "abc"),
            ("ABCDef", "abc_def"),
            ("aBCDef", "a_bc_def"),
            ("field1Name", "field1name"),
            ("Title", "title"),
            ("fooBar", "foo_bar"),
            ("foo_bar", "foo_bar"),
            ("ownerScopeReads", "owner_scope_reads"),
            ("X", "x"),
            ("getHTTPResponseCode", "get_http_response_code"),
        ] {
            assert_eq!(column_name(name), column, "{name}");
        }
    }

    #[test]
    fn system_columns() {
        for column in [
            "id",
            "tenant_id",
            "created_at",
            "created_by",
            "updated_at",
            "updated_by",
        ] {
            assert!(is_system_column(column), "{column}");
        }
        assert!(!is_system_column("name"));
    }
}
