//! The `activity-sources` rows as package data (spec p2/30 → Activity sources): what a record's
//! activity timeline reads. A row is a read of the tenant's own API, so [`check`] pins its `path`
//! and `params` at package load: the shell fills in `{collection}` and `{id}`, and nothing else.

use std::collections::BTreeMap;

use serde::Deserialize;
use serde_json::Value;

use crate::package::Package;

/// The collection.
pub const ACTIVITY_SOURCES: &str = "activity-sources";

/// How the timeline renders a source.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    /// Record versions.
    Versions,
    /// Generic results, through the `*Field` attributes.
    Entries,
}

/// One `activity-sources` record (`activity-sources.v1`).
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SourceRow {
    /// The natural key.
    pub name: String,
    /// The tie-break for equal times.
    pub order: i64,
    /// How it renders.
    pub kind: Kind,
    /// The read, under `/api/`.
    pub path: String,
    /// Its query parameters.
    #[serde(default)]
    pub params: BTreeMap<String, String>,
    /// The attribute holding a result's time.
    #[serde(default)]
    pub time_field: Option<String>,
    /// The attribute holding a result's author.
    #[serde(default)]
    pub actor_field: Option<String>,
    /// The attribute holding a result's title.
    #[serde(default)]
    pub title_field: Option<String>,
}

/// Every package check over `package`'s `activity-sources` rows; empty when they pass.
pub fn check(package: &Package) -> Vec<String> {
    package
        .records_of(ACTIVITY_SOURCES)
        .into_iter()
        .flat_map(|file| file.records.iter())
        .flat_map(|record| {
            let at = record
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or("<unnamed>")
                .to_owned();
            match serde_json::from_value::<SourceRow>(Value::Object(record.clone())) {
                Ok(row) => row_problems(&row),
                Err(error) => vec![format!("activity source {at}: {error}")],
            }
        })
        .collect()
}

/// What is wrong with `row`.
pub fn row_problems(row: &SourceRow) -> Vec<String> {
    let mut problems = Vec::new();
    if let Err(why) = check_path(&row.path) {
        problems.push(format!("activity source {}: path {why}", row.name));
    }
    for (name, value) in &row.params {
        if let Err(why) = check_placeholders(value) {
            problems.push(format!("activity source {}: param {name} {why}", row.name));
        }
    }
    if row.kind == Kind::Entries && (row.time_field.is_none() || row.title_field.is_none()) {
        problems.push(format!(
            "activity source {}: an entries source needs timeField and titleField",
            row.name
        ));
    }
    problems
}

/// A `path` stays under the tenant's own `/api/`, whatever the placeholders hold: the shell
/// encodes both values, so only the template's own text can leave it.
fn check_path(path: &str) -> Result<(), String> {
    if !path.starts_with("/api/") {
        return Err("must start /api/".to_owned());
    }
    for refused in ["..", "%", "?", "#", "//", "\\"] {
        if path.contains(refused) {
            return Err(format!("must not contain {refused}"));
        }
    }
    check_placeholders(path)
}

/// `text` names only `{collection}` and `{id}`, and has no other brace.
fn check_placeholders(text: &str) -> Result<(), String> {
    let rest = text.replace("{collection}", "").replace("{id}", "");
    if rest.contains(['{', '}']) {
        return Err("names a placeholder other than {collection} and {id}".to_owned());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    fn row(path: &str) -> SourceRow {
        SourceRow {
            name: "s".into(),
            order: 0,
            kind: Kind::Versions,
            path: path.into(),
            params: BTreeMap::new(),
            time_field: None,
            actor_field: None,
            title_field: None,
        }
    }

    /// Spec p2/30 → Activity sources: the seeded shapes pass.
    #[test]
    fn a_read_under_api_with_both_placeholders_passes() {
        assert!(row_problems(&row("/api/{collection}/{id}/_history")).is_empty());
        let mut mail = row("/api/notify/email-messages");
        mail.kind = Kind::Entries;
        mail.time_field = Some("createdAt".into());
        mail.title_field = Some("subject".into());
        mail.params.insert("filter[record]".into(), "{id}".into());
        mail.params.insert("filter[recordType]".into(), "{collection}".into());
        assert!(row_problems(&mail).is_empty());
    }

    /// Absolute paths, traversal, encoding, a query, a fragment, another placeholder and a read
    /// outside `/api/` are refused.
    #[test]
    fn a_path_that_could_leave_the_api_is_refused() {
        for path in [
            "https://example.com/api/x",
            "//example.com/api/x",
            "/api/../internal/x",
            "/api/%2e%2e/x",
            "/api/x?y=1",
            "/api/x#y",
            "/api/{tenant}/x",
            "/api//x",
            "/internal/x",
            "/api\\x",
            "api/x",
        ] {
            assert!(!row_problems(&row(path)).is_empty(), "{path}");
        }
    }

    /// A parameter value has the path's placeholders and no other.
    #[test]
    fn a_param_names_only_the_two_placeholders() {
        let mut bad = row("/api/x");
        bad.params.insert("filter[a]".into(), "{user}".into());
        assert_eq!(row_problems(&bad).len(), 1);
    }

    /// An `entries` source says which attributes render it.
    #[test]
    fn an_entries_source_names_its_time_and_title() {
        let mut bad = row("/api/x");
        bad.kind = Kind::Entries;
        assert_eq!(row_problems(&bad).len(), 1);
    }
}
