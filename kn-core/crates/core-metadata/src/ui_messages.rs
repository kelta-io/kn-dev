//! `ui-messages` (spec p2/41 → Copy): admin and app copy, per key and locale.
//!
//! The save hook checks a row's `text` (a string, or a plural map that holds `other`; each text at
//! most [`MAX_TEXT`] characters), refuses a tenant-created key outside [`TENANT_PREFIXES`]
//! (`messageKeyReserved`) and keeps a packaged key's `{placeholders}` (`messagePlaceholders`).
//! Each is a `400` field error, like the other field constraint codes. The packaged keys and texts come from
//! the embedded package, never from the tenant's rows, so the rule binds at the write: an upgrade
//! that changes a key's placeholders leaves an edited row as it was.
//!
//! The catalog half ([`locale_chain`], [`catalog`], [`version`]) is pure: core-authz reads the rows
//! in the caller's `TenantTx` and serves `GET /api/ui/messages` and the manifest's
//! `messagesVersion` from them.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use core_model::Collection;
use futures::FutureExt as _;
use futures::future::BoxFuture;
use serde_json::{Map, Value};

use crate::error::{FieldError, WriteError};
use crate::hooks::{HookContext, HooksBuilder, NormalizeHook, StoredRead, Trigger, ValidatorHook};
use crate::store::{Record, Tx};

/// The collection.
pub const UI_MESSAGES: &str = "ui-messages";

/// The hook name in the binding snapshot.
pub const NAME: &str = "ui-message-rules";

/// The code of a tenant-created key outside [`TENANT_PREFIXES`].
pub const KEY_RESERVED: &str = "messageKeyReserved";

/// The code of a write that changes a packaged key's placeholders.
pub const PLACEHOLDERS: &str = "messagePlaceholders";

/// The prefixes a key the package does not ship must start with.
pub const TENANT_PREFIXES: [&str; 2] = ["tenant.", "label."];

/// The first segment of a module's message keys, `module.<id>.` (kn-dev spec p4/08 C13). No
/// shipped key has the form `module.<x>.<more>` (C24).
pub const MODULE_PREFIX: &str = "module.";

/// The longest text, in characters, of each form.
pub const MAX_TEXT: usize = 2000;

/// The plural forms a map may hold (CLDR categories).
pub const PLURAL_FORMS: [&str; 6] = ["zero", "one", "two", "few", "many", "other"];

/// The locale every chain ends with.
pub const FALLBACK_LOCALE: &str = "en";

/// The area every caller receives; any other stored value reads as `setup`.
pub const APP_AREA: &str = "app";

/// The area of kn-identity's tenant pages (kn-dev spec p5/02 C9): never in `GET /api/ui/messages`,
/// written only with `MANAGE_USERS`, and only on a key kn-identity's package ships.
pub const IDENTITY_AREA: &str = "identity";

/// The prefix of the keys kn-identity's package ships.
pub const IDENTITY_PREFIX: &str = "module.kn-identity.";

/// The prefix of the label overlay rows of `auth-methods` (kn-dev spec p5/02 C15): identity copy
/// whatever their area.
pub const AUTH_METHOD_LABEL_PREFIX: &str = "label.auth-methods.";

/// The code of `area: identity` on a key kn-identity's package does not ship.
pub const AREA_RESERVED: &str = "messageAreaReserved";

/// The placeholder names of one text: every `{name}` whose name is a word.
pub fn placeholders(text: &str) -> BTreeSet<String> {
    let mut names = BTreeSet::new();
    let mut rest = text;
    while let Some(open) = rest.find('{') {
        rest = &rest[open + 1..];
        let Some(close) = rest.find('}') else {
            break;
        };
        let name = &rest[..close];
        if !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
            names.insert(name.to_owned());
            rest = &rest[close + 1..];
        }
    }
    names
}

/// The texts of a well-formed `text` value, by form (`""` for a plain string), or `None`.
pub fn forms(text: &Value) -> Option<Vec<(&str, &str)>> {
    match text {
        Value::String(text) => (text.chars().count() <= MAX_TEXT).then(|| vec![("", text.as_str())]),
        Value::Object(map) => {
            if !map.contains_key("other") {
                return None;
            }
            map.iter()
                .map(|(form, text)| {
                    let text = text.as_str()?;
                    (PLURAL_FORMS.contains(&form.as_str()) && text.chars().count() <= MAX_TEXT)
                        .then_some((form.as_str(), text))
                })
                .collect()
        }
        _ => None,
    }
}

/// The problems of a `text` value: its shape, one error per wrong form.
pub fn text_problems(text: &Value) -> Vec<FieldError> {
    let too_long = |at: &str| {
        FieldError::new(
            at,
            "maxLength",
            format!("A message text holds at most {MAX_TEXT} characters"),
        )
    };
    match text {
        Value::String(value) if value.chars().count() > MAX_TEXT => vec![too_long("text")],
        Value::String(_) => Vec::new(),
        Value::Object(map) => {
            let mut errors = Vec::new();
            if !map.contains_key("other") {
                errors.push(FieldError::new("text", "required", "A plural map holds other"));
            }
            for (form, value) in map {
                let at = format!("text/{form}");
                if !PLURAL_FORMS.contains(&form.as_str()) {
                    errors.push(FieldError::new(
                        &at,
                        "enum",
                        format!("A plural form is one of: {}", PLURAL_FORMS.join(", ")),
                    ));
                } else if let Some(value) = value.as_str() {
                    if value.chars().count() > MAX_TEXT {
                        errors.push(too_long(&at));
                    }
                } else {
                    errors.push(FieldError::new(&at, "type", "A plural form is a string"));
                }
            }
            errors
        }
        _ => vec![FieldError::new(
            "text",
            "type",
            "A message text is a string or a plural map",
        )],
    }
}

/// Every placeholder name of every form of `text`.
fn all_placeholders(text: &Value) -> BTreeSet<String> {
    forms(text)
        .unwrap_or_default()
        .into_iter()
        .flat_map(|(_, text)| placeholders(text))
        .collect()
}

/// The packaged rows' placeholders, by key: the union over every packaged locale and form.
pub fn packaged(registry: &core_model::SystemCollectionRegistry) -> BTreeMap<String, BTreeSet<String>> {
    let mut keys: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    let rows = registry
        .package()
        .records_of(UI_MESSAGES)
        .into_iter()
        .flat_map(|file| &file.records);
    for row in rows {
        if let Some(key) = row.get("key").and_then(Value::as_str) {
            let names = row.get("text").map(all_placeholders).unwrap_or_default();
            keys.entry(key.to_owned()).or_default().extend(names);
        }
    }
    keys
}

/// The packaged rows' areas, by key (the first packaged row of a key decides).
pub fn packaged_areas(registry: &core_model::SystemCollectionRegistry) -> BTreeMap<String, String> {
    let mut areas = BTreeMap::new();
    let rows = registry
        .package()
        .records_of(UI_MESSAGES)
        .into_iter()
        .flat_map(|file| &file.records);
    for row in rows {
        if let (Some(key), Some(area)) = (
            row.get("key").and_then(Value::as_str),
            row.get("area").and_then(Value::as_str),
        ) {
            areas.entry(key.to_owned()).or_insert_with(|| area.to_owned());
        }
    }
    areas
}

/// Whether a row is identity copy (kn-dev spec p5/02 → Who may write identity copy): area
/// `identity` as stored or written, a key whose packaged row is of area `identity`, or a label row
/// of `auth-methods`.
pub fn is_identity_copy(key: &str, areas: &[Option<&str>], packaged: &BTreeMap<String, String>) -> bool {
    key.starts_with(AUTH_METHOD_LABEL_PREFIX)
        || areas.contains(&Some(IDENTITY_AREA))
        || packaged.get(key).is_some_and(|area| area == IDENTITY_AREA)
}

/// The problem of `area: identity` on a key with no packaged `module.kn-identity.*` row.
pub fn area_problems(record: &Record, packaged: &BTreeMap<String, String>) -> Vec<FieldError> {
    let key = record.get("key").and_then(Value::as_str).unwrap_or_default();
    let area = record.get("area").and_then(Value::as_str);
    if area == Some(IDENTITY_AREA) && !(key.starts_with(IDENTITY_PREFIX) && packaged.contains_key(key)) {
        return vec![FieldError::new(
            "area",
            AREA_RESERVED,
            "Only a key kn-identity's package ships takes the area identity",
        )];
    }
    Vec::new()
}

/// The module of a key in a module's namespace, `module.<id>.<more>` (kn-dev spec p4/08 C13).
pub fn key_module(key: &str) -> Option<&str> {
    let rest = key.strip_prefix(MODULE_PREFIX)?;
    let (id, more) = rest.split_once('.')?;
    (!id.is_empty() && !more.is_empty()).then_some(id)
}

/// The rule problems of a row: a reserved key on a create, and, for a packaged key, a form with
/// a placeholder the package does not have or a row that drops one it has.
///
/// Kn-dev spec p4/08 C13: a key of module `<id>`'s namespace is created only by that module's own
/// package apply (`module`), whose text is the package's. Its placeholders are the module
/// package's: every later write but that module's apply keeps the stored row's (`before`), which
/// only the module's package ever set.
pub fn rule_problems(
    record: &Record,
    before: Option<&Record>,
    module: Option<&str>,
    packaged: &BTreeMap<String, BTreeSet<String>>,
) -> Vec<FieldError> {
    let key = record.get("key").and_then(Value::as_str).unwrap_or_default();
    let created = before.is_none();
    let module_package;
    let expected = match (packaged.get(key), key_module(key)) {
        (Some(expected), _) => Some(expected),
        (None, Some(id)) if module == Some(id) => return Vec::new(),
        (None, Some(_)) => match before {
            Some(stored) => {
                module_package = stored.get("text").map(all_placeholders).unwrap_or_default();
                Some(&module_package)
            }
            None => None,
        },
        (None, None) => None,
    };
    let Some(expected) = expected else {
        if created && !TENANT_PREFIXES.iter().any(|prefix| key.starts_with(prefix)) {
            return vec![FieldError::new(
                "key",
                KEY_RESERVED,
                format!(
                    "A key the package does not ship starts with {}",
                    TENANT_PREFIXES.join(" or ")
                ),
            )];
        }
        return Vec::new();
    };
    let Some(text) = record.get("text") else {
        return Vec::new();
    };
    let forms = forms(text).unwrap_or_default();
    let mut found = BTreeSet::new();
    let mut extra = BTreeSet::new();
    for (_, text) in &forms {
        for name in placeholders(text) {
            if !expected.contains(&name) {
                extra.insert(name.clone());
            }
            found.insert(name);
        }
    }
    let missing: Vec<&String> = expected.difference(&found).collect();
    if missing.is_empty() && extra.is_empty() {
        return Vec::new();
    }
    let list = |names: Vec<&String>| {
        names
            .iter()
            .map(|name| format!("{{{name}}}"))
            .collect::<Vec<_>>()
            .join(", ")
    };
    let mut meta = Map::new();
    meta.insert(
        "placeholders".into(),
        Value::Array(expected.iter().map(|name| Value::String(name.clone())).collect()),
    );
    let mut detail = String::from("A packaged message keeps exactly its placeholders");
    if !missing.is_empty() {
        detail.push_str(&format!("; missing {}", list(missing)));
    }
    if !extra.is_empty() {
        detail.push_str(&format!("; unknown {}", list(extra.iter().collect())));
    }
    vec![FieldError::new("text", PLACEHOLDERS, detail).with_meta(meta)]
}

/// The `ui-messages` validator.
#[derive(Debug, Default)]
pub struct Rules;

impl Rules {
    /// Binds the rules on `ui-messages`.
    pub fn bind(builder: HooksBuilder) -> HooksBuilder {
        builder
            .normalize(UI_MESSAGES, NAME, Arc::new(Self))
            .validator(UI_MESSAGES, NAME, Arc::new(Self))
    }
}

impl NormalizeHook for Rules {
    fn normalize<'a>(
        &'a self,
        context: HookContext<'a>,
        before: Option<&'a Record>,
        body: &'a mut Record,
    ) -> Result<(), WriteError> {
        // Kn-dev spec p5/02 C9: a locale variant of a packaged key takes its packaged row's area,
        // so a variant of identity copy is identity copy too.
        let key = body
            .get("key")
            .or_else(|| before.and_then(|b| b.get("key")))
            .and_then(Value::as_str)
            .map(str::to_owned);
        if let Some(area) = key.and_then(|key| packaged_areas(context.registry).remove(&key)) {
            body.insert("area".into(), Value::String(area));
        }
        Ok(())
    }

    fn reads(&self, _collection: &Collection) -> Vec<StoredRead> {
        // An update that sends no key is judged by its stored key.
        StoredRead::each(&Trigger::AnyUpdate, UI_MESSAGES, &["key"])
    }
}

impl ValidatorHook for Rules {
    fn validate<'a>(
        &'a self,
        context: HookContext<'a>,
        _tx: &'a mut Tx<'_, '_>,
        before: Option<&'a Record>,
        after: &'a Record,
    ) -> BoxFuture<'a, Result<Vec<FieldError>, WriteError>> {
        async move {
            let shape = after.get("text").map(text_problems).unwrap_or_default();
            if !shape.is_empty() {
                return Ok(shape);
            }
            let area = area_problems(after, &packaged_areas(context.registry));
            if !area.is_empty() {
                return Ok(area);
            }
            let module = context.pipeline.apply().and_then(crate::apply::ApplyContext::module);
            Ok(rule_problems(after, before, module, &packaged(context.registry)))
        }
        .boxed()
    }

    fn reads(&self, _collection: &Collection) -> Vec<StoredRead> {
        // An update that sends only `text` is judged against its stored key and area.
        StoredRead::each(&Trigger::AnyUpdate, UI_MESSAGES, &["area", "key", "text"])
    }
}

/// The locales a caller's catalog draws on, most specific first, lower case: the caller's
/// `users.locale`, then its language, then [`FALLBACK_LOCALE`]. `_` reads as `-`.
pub fn locale_chain(locale: Option<&str>) -> Vec<String> {
    let mut chain: Vec<String> = Vec::new();
    if let Some(locale) = locale.map(|l| l.trim().to_ascii_lowercase().replace('_', "-")) {
        let parts: Vec<&str> = locale.split('-').filter(|part| !part.is_empty()).collect();
        for n in (1..=parts.len()).rev() {
            chain.push(parts[..n].join("-"));
        }
    }
    chain.push(FALLBACK_LOCALE.to_owned());
    let mut seen = BTreeSet::new();
    chain.retain(|locale| seen.insert(locale.clone()));
    chain
}

/// One stored row as the catalog reads it.
#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    /// The key.
    pub key: String,
    /// The locale as stored.
    pub locale: String,
    /// The area as stored; anything but exactly `app` reads as setup.
    pub area: String,
    /// The text as stored.
    pub text: Value,
    /// Whether the row is of the caller's message set (kn-dev spec p9/08 R11), not the base
    /// catalog: a key with a set row in the chain takes the set's, whatever the base holds.
    pub set: bool,
}

/// The SQL that keeps a reader's rows to the base catalog and the set `$n` names (kn-dev spec
/// p9/08 R11): every reader of `ui_message` names the set it reads. A `NULL` set reads the base
/// alone.
pub fn set_filter(n: usize) -> String {
    format!("(message_set IS NULL OR message_set = ${n})")
}

/// The effective `ui.messages.set` key (kn-dev spec p9/08 R11).
pub const MESSAGE_SET_KEY: &str = "ui.messages.set";

/// A caller's catalog: the locale chosen (the chain's most specific locale that has a row, else
/// [`FALLBACK_LOCALE`]) and, per key, the text of the most specific locale of `chain`. Rows of a
/// setup area come only with `setup`. A row whose text is malformed is dropped and its key and
/// locale are returned in `dropped`, never its content.
pub struct Catalog {
    /// The locale the catalog is for.
    pub locale: String,
    /// Key → text.
    pub messages: Map<String, Value>,
    /// The `(key, locale)` of each malformed row.
    pub dropped: Vec<(String, String)>,
}

/// Builds the catalog of `rows` for `chain` (see [`Catalog`]).
pub fn catalog(rows: Vec<Row>, chain: &[String], setup: bool) -> Catalog {
    let rank = |locale: &str| {
        let locale = locale.to_ascii_lowercase().replace('_', "-");
        chain.iter().position(|l| *l == locale)
    };
    // A set row outranks every base row of its key (kn-dev spec p9/08 R11), then the locale.
    let mut best: BTreeMap<String, ((bool, usize), Value)> = BTreeMap::new();
    let mut dropped = Vec::new();
    let mut used: Option<usize> = None;
    for row in rows {
        let Some(at) = rank(&row.locale) else {
            continue;
        };
        // Kn-dev spec p5/02 C9: identity copy reaches only kn-identity, never the shell.
        if row.area == IDENTITY_AREA || (row.area != APP_AREA && !setup) {
            continue;
        }
        if forms(&row.text).is_none() {
            dropped.push((row.key, row.locale));
            continue;
        }
        used = Some(used.map_or(at, |u| u.min(at)));
        let order = (!row.set, at);
        match best.get(&row.key) {
            Some((held, _)) if *held <= order => {}
            _ => {
                best.insert(row.key, (order, row.text));
            }
        }
    }
    let locale = used
        .and_then(|at| chain.get(at).cloned())
        .unwrap_or_else(|| FALLBACK_LOCALE.to_owned());
    Catalog {
        locale,
        messages: best.into_iter().map(|(key, (_, text))| (key, text)).collect(),
        dropped,
    }
}

/// The catalog's version: the lowercase hex SHA-256 of the canonical JSON of its messages and
/// locale, so it moves with any copy change and discloses nothing.
pub fn version(catalog: &Catalog) -> String {
    let body = serde_json::json!({ "locale": catalog.locale, "messages": catalog.messages });
    core_model::canonical::sha256_hex(core_model::canonical::to_canonical_string(&body).as_bytes())
}

/// The text a label overlay uses: a string, or a plural map's `other`.
pub fn label_text(text: &Value) -> Option<&str> {
    match text {
        Value::String(text) => Some(text),
        Value::Object(map) => map.get("other")?.as_str(),
        _ => None,
    }
}

/// The overlay key of `field` of the `ui-*` row `natural_key` of `config_type` (design call 9):
/// `label.<type>.<natural key>.<field>`.
pub fn label_key(config_type: &str, natural_key: &str, field: &str) -> String {
    format!("label.{config_type}.{natural_key}.{field}")
}

#[cfg(test)]
mod tests;
