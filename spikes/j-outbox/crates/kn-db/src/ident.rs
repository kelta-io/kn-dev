use sea_query::Alias;

use crate::error::{DbError, Result};

/// PostgreSQL silently truncates identifiers longer than this, so two long field names could
/// collapse into one column. Longer names are refused instead.
pub const PG_IDENT_MAX_LEN: usize = 63;

/// A SQL identifier (table or column) that came from runtime metadata and passed validation.
///
/// Two defenses, deliberately both:
/// 1. **Validation** (reference `SqlIdentifiers.sanitizeIdentifier` / `TableRef`): columns match
///    `^[a-zA-Z_][a-zA-Z0-9_]*$`, tables additionally allow `-` (kebab-case collection names);
///    1..=63 bytes. Anything else is rejected before any SQL is built.
/// 2. **Quoting**: every use renders through sea-query as a double-quoted identifier with
///    embedded quotes doubled, so reserved words (`user`, `order`) parse and a validation bug
///    still could not break out of the identifier.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Ident(String);

impl Ident {
    /// A table name: `^[a-zA-Z_][a-zA-Z0-9_-]*$`, at most 63 bytes.
    pub fn table(value: &str) -> Result<Self> {
        validate("table", value, true)?;
        Ok(Self(value.to_owned()))
    }

    /// A column name: `^[a-zA-Z_][a-zA-Z0-9_]*$`, at most 63 bytes.
    pub fn column(value: &str) -> Result<Self> {
        validate("column", value, false)?;
        Ok(Self(value.to_owned()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// The sea-query identifier. `Alias` renders owned, so sea-query doubles embedded quotes.
    pub(crate) fn alias(&self) -> Alias {
        Alias::new(self.0.clone())
    }

    /// The double-quoted form for the few statements sea-query does not model (RLS DDL).
    pub(crate) fn quoted(&self) -> String {
        format!("\"{}\"", self.0.replace('"', "\"\""))
    }
}

fn validate(kind: &'static str, value: &str, allow_hyphen: bool) -> Result<()> {
    let invalid = |reason| DbError::InvalidIdentifier {
        kind,
        value: value.to_owned(),
        reason,
    };
    if value.is_empty() {
        return Err(invalid("empty"));
    }
    if value.len() > PG_IDENT_MAX_LEN {
        return Err(invalid("longer than 63 bytes (Postgres would truncate it)"));
    }
    let mut chars = value.chars();
    let first = chars.next().unwrap_or_default();
    if !(first.is_ascii_alphabetic() || first == '_') {
        return Err(invalid("must start with a letter or underscore"));
    }
    if !chars.all(|c| c.is_ascii_alphanumeric() || c == '_' || (allow_hyphen && c == '-')) {
        return Err(invalid(if allow_hyphen {
            "only letters, digits, '_' and '-' are allowed"
        } else {
            "only letters, digits and '_' are allowed"
        }));
    }
    Ok(())
}

/// camelCase to snake_case, matching the reference `SqlIdentifiers.toSnakeCase`:
/// `([a-z])([A-Z])` becomes `$1_$2`, then `([A-Z]+)([A-Z][a-z])` becomes `$1_$2`, then lower-case.
/// Input is ASCII here (field names are validated first).
pub fn to_snake_case(camel: &str) -> String {
    // Pass 1: lower followed by upper.
    let chars: Vec<char> = camel.chars().collect();
    let mut pass1 = Vec::with_capacity(chars.len() + 4);
    for (i, &c) in chars.iter().enumerate() {
        pass1.push(c);
        if c.is_ascii_lowercase() && chars.get(i + 1).is_some_and(|n| n.is_ascii_uppercase()) {
            pass1.push('_');
        }
    }
    // Pass 2: an upper that follows an upper and precedes a lower starts a new word.
    let mut out = String::with_capacity(pass1.len() + 4);
    for (i, &c) in pass1.iter().enumerate() {
        if i > 0
            && c.is_ascii_uppercase()
            && pass1[i - 1].is_ascii_uppercase()
            && pass1.get(i + 1).is_some_and(|n| n.is_ascii_lowercase())
        {
            out.push('_');
        }
        out.push(c.to_ascii_lowercase());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use sea_query::{Expr, ExprTrait, PostgresQueryBuilder, Query};

    #[test]
    fn snake_case_matches_reference_examples() {
        assert_eq!(to_snake_case("firstName"), "first_name");
        assert_eq!(to_snake_case("emailAddress"), "email_address");
        assert_eq!(to_snake_case("XMLParser"), "xml_parser");
        assert_eq!(to_snake_case("name"), "name");
        assert_eq!(to_snake_case("aBC"), "a_bc");
        assert_eq!(
            to_snake_case("getHTTPResponseCode"),
            "get_http_response_code"
        );
    }

    #[test]
    fn rejects_injection_shaped_names() {
        for bad in [
            "",
            "orders\"; DROP TABLE x; --",
            "a b",
            "1abc",
            "naïve",
            "semi;colon",
            "quote\"",
            "dash-ok-for-tables-only",
            &"x".repeat(64),
        ] {
            assert!(
                Ident::column(bad).is_err(),
                "column {bad:?} must be rejected"
            );
        }
        assert!(Ident::table("program-translations").is_ok());
        assert!(Ident::table("orders\"; DROP TABLE x; --").is_err());
        assert!(Ident::table(&"t".repeat(63)).is_ok());
        assert!(Ident::table(&"t".repeat(64)).is_err());
    }

    #[test]
    fn sea_query_doubles_embedded_quotes_even_if_validation_were_bypassed() {
        // Defense in depth: build an Ident without validation and render it.
        let evil = Ident("x\" OR 1=1 --".to_owned());
        let (sql, _) = Query::select()
            .column(evil.alias())
            .from(Ident("t".to_owned()).alias())
            .and_where(Expr::col(evil.alias()).eq(1))
            .build(PostgresQueryBuilder);
        assert_eq!(
            sql,
            r#"SELECT "x"" OR 1=1 --" FROM "t" WHERE "x"" OR 1=1 --" = $1"#
        );
        assert_eq!(evil.quoted(), r#""x"" OR 1=1 --""#);
    }
}
