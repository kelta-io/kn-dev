//! The `activity-sources` rows as package data (spec p2/30 → Activity sources): what a record's
//! activity timeline reads. A row is a read of the tenant's own API, so [`check`] pins its `path`
//! and `params` at package load: the shell fills in `{collection}` and `{id}`, and nothing else.
//!
//! Kn-dev spec p3/12 C9 titles an entry from copy: `titleMessage` (a `ui-messages` key of area
//! `app`), optionally picked by the value of the enum attribute `titleVariant`, and adds a second
//! line from `detailField`. [`copy_problems`] checks a package's rows against the collections and
//! the messages they name.

use std::collections::{BTreeMap, BTreeSet};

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
    /// Record notes and tasks, with their composer (kn-dev spec p8/25 R21).
    Notes,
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
    /// The read, under `/api/` or a module's `/modules/<moduleId>/`.
    pub path: String,
    /// The path that saves a result's content, with the result's id at `{id}` (kn-dev spec p8/25
    /// R22).
    #[serde(default)]
    pub link: Option<String>,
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
    /// The `ui-messages` key (area `app`) that titles an entry (kn-dev spec p3/12 C9).
    #[serde(default)]
    pub title_message: Option<String>,
    /// The enum attribute whose value picks `<titleMessage>.<value>`.
    #[serde(default)]
    pub title_variant: Option<String>,
    /// The attribute shown as an entry's second line.
    #[serde(default)]
    pub detail_field: Option<String>,
}

/// One package row, or its parse error.
fn rows(package: &Package) -> impl Iterator<Item = Result<SourceRow, String>> + '_ {
    package
        .records_of(ACTIVITY_SOURCES)
        .into_iter()
        .flat_map(|file| file.records.iter())
        .map(|record| {
            let at = record.get("name").and_then(Value::as_str).unwrap_or("<unnamed>");
            serde_json::from_value::<SourceRow>(Value::Object(record.clone()))
                .map_err(|error| format!("activity source {at}: {error}"))
        })
}

/// Every package check over `package`'s `activity-sources` rows; empty when they pass.
pub fn check(package: &Package) -> Vec<String> {
    rows(package)
        .flat_map(|row| match row {
            Ok(row) => row_problems(&row),
            Err(error) => vec![error],
        })
        .collect()
}

/// The collection a row's `path` names: its first segment under `/api/`, when that is no
/// placeholder.
pub fn path_collection(path: &str) -> Option<&str> {
    let first = path.strip_prefix("/api/")?.split('/').next()?;
    (!first.is_empty() && !first.contains(['{', '}'])).then_some(first)
}

/// The values a row can serve for `attribute`: those its `filter[<attribute>][in]`,
/// `filter[<attribute>][eq]` or `filter[<attribute>]` names, else every value of `values`.
fn served_values(row: &SourceRow, attribute: &str, values: &[String]) -> Vec<String> {
    let named = row
        .params
        .get(&format!("filter[{attribute}][in]"))
        .map(|list| list.split(',').map(str::to_owned).collect::<Vec<_>>())
        .or_else(|| {
            row.params
                .get(&format!("filter[{attribute}][eq]"))
                .or_else(|| row.params.get(&format!("filter[{attribute}]")))
                .map(|one| vec![one.clone()])
        });
    named.unwrap_or_else(|| values.to_vec())
}

/// `(collection, attribute)` to the attribute's enum values: `None` for an unknown collection,
/// `Some(None)` for an attribute that is no enum.
pub type EnumOf<'a> = dyn Fn(&str, &str) -> Option<Option<Vec<String>>> + 'a;

/// Kn-dev spec p3/12 C9, against what the package loads with: `titleVariant` names an enum
/// attribute of the collection the row's `path` names, and a message exists for `titleMessage`
/// (without a variant) or for `<titleMessage>.<value>` of every value the row can serve.
/// `enum_of(collection, attribute)` is `None` for an unknown collection, `Some(None)` for an
/// attribute that is no enum, and `messages` holds every `ui-messages` key the package loads with.
pub fn copy_problems(package: &Package, enum_of: &EnumOf<'_>, messages: &BTreeSet<String>) -> Vec<String> {
    rows(package)
        .filter_map(Result::ok)
        .flat_map(|row| row_copy_problems(&row, enum_of, messages))
        .collect()
}

/// The allowed values of `collection`'s `attribute`; `None` when it is no enum attribute.
pub fn enum_values(collection: &crate::Collection, attribute: &str) -> Option<Vec<String>> {
    collection.field(attribute)?.spec.enum_values.clone()
}

/// Every `ui-messages` key `package` seeds.
pub fn message_keys(package: &Package) -> BTreeSet<String> {
    package
        .records_of("ui-messages")
        .into_iter()
        .flat_map(|file| file.records.iter())
        .filter_map(|record| record.get("key").and_then(Value::as_str).map(str::to_owned))
        .collect()
}

/// [`copy_problems`] for one row.
pub fn row_copy_problems(row: &SourceRow, enum_of: &EnumOf<'_>, messages: &BTreeSet<String>) -> Vec<String> {
    let name = &row.name;
    let Some(message) = &row.title_message else {
        return Vec::new();
    };
    let Some(variant) = &row.title_variant else {
        return if messages.contains(message) {
            Vec::new()
        } else {
            vec![format!("activity source {name}: no ui-messages row {message}")]
        };
    };
    let values = path_collection(&row.path).and_then(|collection| enum_of(collection, variant));
    let Some(Some(values)) = values else {
        return vec![format!(
            "activity source {name}: titleVariant {variant} is no enum attribute of the collection its path names"
        )];
    };
    served_values(row, variant, &values)
        .into_iter()
        .filter(|value| !messages.contains(&format!("{message}.{value}")))
        .map(|value| format!("activity source {name}: no ui-messages row {message}.{value}"))
        .collect()
}

/// What is wrong with `row`.
pub fn row_problems(row: &SourceRow) -> Vec<String> {
    let mut problems = Vec::new();
    if let Err(why) = check_path(&row.path) {
        problems.push(format!("activity source {}: path {why}", row.name));
    }
    if let Some(link) = &row.link
        && let Err(why) = check_link(link)
    {
        problems.push(format!("activity source {}: link {why}", row.name));
    }
    for (name, value) in &row.params {
        if let Err(why) = check_placeholders(value) {
            problems.push(format!("activity source {}: param {name} {why}", row.name));
        }
    }
    if row.kind == Kind::Entries
        && (row.time_field.is_none() || (row.title_field.is_none() && row.title_message.is_none()))
    {
        problems.push(format!(
            "activity source {}: an entries source needs timeField, and titleField or titleMessage",
            row.name
        ));
    }
    if row.title_variant.is_some() && row.title_message.is_none() {
        problems.push(format!("activity source {}: titleVariant needs titleMessage", row.name));
    }
    problems
}

/// A `path` stays under the tenant's own `/api/` or one module's `/modules/<moduleId>/` (kn-dev
/// spec p8/25 C4), whatever the placeholders hold: the shell encodes both values, so only the
/// template's own text can leave it.
fn check_path(path: &str) -> Result<(), String> {
    check_prefix(path)?;
    check_placeholders(path)
}

/// A `link` has a path's prefix and character rules; its only placeholder is `{id}`, the id of
/// the result it saves.
fn check_link(link: &str) -> Result<(), String> {
    check_prefix(link)?;
    if link.replace("{id}", "").contains(['{', '}']) {
        return Err("names a placeholder other than {id}".to_owned());
    }
    Ok(())
}

/// The prefix and character rules of a template.
fn check_prefix(path: &str) -> Result<(), String> {
    let module = path
        .strip_prefix("/modules/")
        .and_then(|rest| rest.split_once('/'))
        .is_some_and(|(id, _)| is_module_id(id));
    if !path.starts_with("/api/") && !module {
        return Err("must start /api/ or /modules/<moduleId>/".to_owned());
    }
    for refused in ["..", "%", "?", "#", "//", "\\"] {
        if path.contains(refused) {
            return Err(format!("must not contain {refused}"));
        }
    }
    Ok(())
}

/// The manifest's module id grammar (`manifest.v2` `moduleId`).
fn is_module_id(id: &str) -> bool {
    (2..=63).contains(&id.len())
        && id.starts_with(|c: char| c.is_ascii_lowercase())
        && id
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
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
            link: None,
            params: BTreeMap::new(),
            time_field: None,
            actor_field: None,
            title_field: None,
            title_message: None,
            title_variant: None,
            detail_field: None,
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

    fn entries(path: &str) -> SourceRow {
        let mut row = row(path);
        row.kind = Kind::Entries;
        row.time_field = Some("submittedAt".into());
        row
    }

    /// Kn-dev spec p3/12 C9: an `entries` row is titled by `titleField` or `titleMessage`.
    #[test]
    fn entries_take_title_field_or_message() {
        let untitled = entries("/api/approval-requests");
        assert_eq!(row_problems(&untitled).len(), 1);
        let mut by_field = entries("/api/approval-requests");
        by_field.title_field = Some("comment".into());
        assert!(row_problems(&by_field).is_empty());
        let mut by_message = entries("/api/approval-requests");
        by_message.title_message = Some("core.activity.approvalSubmitted".into());
        by_message.detail_field = Some("comment".into());
        assert!(row_problems(&by_message).is_empty());
        let mut untimed = by_message.clone();
        untimed.time_field = None;
        assert_eq!(row_problems(&untimed).len(), 1);
    }

    /// C9: `titleVariant` without `titleMessage` is refused, and a message (each variant's, for
    /// every value the row can serve) must exist.
    #[test]
    fn variant_needs_a_message() {
        let mut bare = entries("/api/approval-requests");
        bare.title_field = Some("comment".into());
        bare.title_variant = Some("status".into());
        assert_eq!(row_problems(&bare).len(), 1, "{:?}", row_problems(&bare));
        let enums = |collection: &str, attribute: &str| {
            (collection == "approval-requests").then(|| {
                (attribute == "status")
                    .then(|| vec!["PENDING".to_owned(), "RECALLED".to_owned(), "CANCELLED".to_owned()])
            })
        };
        let mut ended = entries("/api/approval-requests");
        ended.title_message = Some("core.activity.approvalEnded".into());
        ended.title_variant = Some("status".into());
        ended
            .params
            .insert("filter[status][in]".into(), "RECALLED,CANCELLED".into());
        let some: BTreeSet<String> = ["core.activity.approvalEnded.RECALLED".to_owned()].into();
        assert_eq!(
            row_copy_problems(&ended, &enums, &some),
            vec!["activity source s: no ui-messages row core.activity.approvalEnded.CANCELLED".to_owned()]
        );
        let both: BTreeSet<String> = [
            "core.activity.approvalEnded.RECALLED".to_owned(),
            "core.activity.approvalEnded.CANCELLED".to_owned(),
        ]
        .into();
        assert!(row_copy_problems(&ended, &enums, &both).is_empty());
        // Without a filter on the variant, every value of the enum needs its message.
        ended.params.clear();
        assert_eq!(row_copy_problems(&ended, &enums, &both).len(), 1);
        // Without a variant, the message itself.
        let mut plain = entries("/api/approval-requests");
        plain.title_message = Some("core.activity.approvalSubmitted".into());
        assert_eq!(row_copy_problems(&plain, &enums, &both).len(), 1);
        let submitted: BTreeSet<String> = ["core.activity.approvalSubmitted".to_owned()].into();
        assert!(row_copy_problems(&plain, &enums, &submitted).is_empty());
    }

    /// C9: `titleVariant` names an enum attribute of the collection the row's `path` names.
    #[test]
    fn variant_names_an_enum_attribute() {
        let enums = |collection: &str, attribute: &str| {
            (collection == "approval-requests").then(|| (attribute == "status").then(|| vec!["PENDING".to_owned()]))
        };
        let messages: BTreeSet<String> = ["m.PENDING".to_owned()].into();
        let mut row = entries("/api/approval-requests");
        row.title_message = Some("m".into());
        row.title_variant = Some("status".into());
        assert!(row_copy_problems(&row, &enums, &messages).is_empty());
        row.title_variant = Some("comment".into());
        assert_eq!(row_copy_problems(&row, &enums, &messages).len(), 1, "no enum");
        row.title_variant = Some("status".into());
        row.path = "/api/unknown".into();
        assert_eq!(
            row_copy_problems(&row, &enums, &messages).len(),
            1,
            "an unknown collection"
        );
        row.path = "/api/{collection}/{id}/_history".into();
        assert_eq!(
            row_copy_problems(&row, &enums, &messages).len(),
            1,
            "a path that names no collection"
        );
        assert_eq!(path_collection("/api/flow-runs"), Some("flow-runs"));
        assert_eq!(path_collection("/api/{collection}/{id}"), None);
    }

    /// Kn-dev spec p8/25 C4: one module's prefix passes; another root, a bad module id, traversal
    /// and encoding do not.
    #[test]
    fn module_path_prefix() {
        for path in ["/modules/kn-files/files", "/modules/kn-files/records/{collection}/{id}"] {
            assert!(row_problems(&row(path)).is_empty(), "{path}");
        }
        for path in [
            "/modules/kn-files",
            "/modules//x",
            "/modules/Kn-files/x",
            "/modules/kn-files/../api/x",
            "/modules/kn-files/%2e",
            "/modules/kn-files/x?y",
            "/modules/kn-files/{user}",
            "/modules/{collection}/x",
        ] {
            assert!(!row_problems(&row(path)).is_empty(), "{path}");
        }
    }

    /// R22: a `link` has the path's rules and only `{id}`.
    #[test]
    fn link() {
        let mut with = row("/api/x");
        with.link = Some("/modules/kn-files/files/{id}/content".into());
        assert!(row_problems(&with).is_empty());
        for link in [
            "/modules/kn-files/files/{collection}/content",
            "https://example.com/{id}",
            "/api/x/../{id}",
        ] {
            with.link = Some(link.into());
            assert_eq!(row_problems(&with).len(), 1, "{link}");
        }
    }

    /// R21: `notes` is a kind; it takes no `timeField` or title.
    #[test]
    fn kind_notes() {
        let parsed: SourceRow = serde_json::from_value(serde_json::json!({
            "name": "record-entries", "order": 60, "kind": "notes", "path": "/api/record-entries",
            "params": {"filter[recordCollection]": "{collection}", "filter[record]": "{id}"}
        }))
        .unwrap();
        assert_eq!(parsed.kind, Kind::Notes);
        assert!(row_problems(&parsed).is_empty());
    }

    /// C4: `{id}` is opaque text (the platform's prefixed id or a UUID); no other placeholder
    /// grammar is admitted.
    #[test]
    fn id_grammar() {
        assert!(row_problems(&row("/api/{collection}/{id}")).is_empty());
        for path in ["/api/x/{id:uuid}", "/api/x/{recordId}", "/api/x/{ id }", "/api/x/{id"] {
            assert!(!row_problems(&row(path)).is_empty(), "{path}");
        }
    }
}
