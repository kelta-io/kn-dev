//! The shared email-template save validator (p2/07), bound explicitly until modules can ship validators.

use crate::{
    FieldError, Record, Tx, WriteError,
    hooks::{HookContext, HooksBuilder, StoredRead, Trigger, ValidatorHook},
    store,
};
use core_catalogs::json_schema;
use core_model::Collection;
use futures::{FutureExt as _, future::BoxFuture};
use serde_json::{Map, Value};
use std::{borrow::Cow, collections::BTreeSet, sync::Arc};

pub mod body;
pub mod render;
pub mod samples;

/// The notification module's config collection.
pub const COLLECTION: &str = "message-templates";
/// Maximum compact JSON bytes in the variables schema (before regex/schema compilation).
pub const MAX_VARIABLE_SCHEMA_BYTES: usize = 262_144;
/// The most bytes of one template source, written or made from a body.
pub const MAX_SOURCE_BYTES: usize = 524_288;
/// Maximum variants in one internal response.
pub const MAX_VARIANTS: usize = 3;
/// The tenant's default locale: the first tag of a send without a locale (spec p2/07).
pub const TENANT_LOCALE: &str = "users.locale.default";
/// The notification module's default locale: the last tag of that lookup.
pub const MODULE_LOCALE: &str = "notify.templates.default-locale";

struct ByteCounter {
    size: usize,
    max: usize,
}
impl std::io::Write for ByteCounter {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        if bytes.len() > self.max.saturating_sub(self.size) {
            return Err(std::io::Error::other("template schema byte limit"));
        }
        self.size += bytes.len();
        Ok(bytes.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}
fn schema_size_ok(schema: &Value) -> bool {
    serde_json::to_writer(
        ByteCounter {
            size: 0,
            max: MAX_VARIABLE_SCHEMA_BYTES,
        },
        schema,
    )
    .is_ok()
}

/// Parses the required 1–3 distinct BCP 47 lookup candidates without rewriting stored locales.
pub fn candidates(raw: &str) -> Option<Vec<String>> {
    if raw.len() > 107 {
        return None;
    }
    let mut result = Vec::new();
    for tag in raw.split(',') {
        let mut parts = tag.split('-');
        let language = parts.next()?;
        if tag.len() > 35
            || !(2..=3).contains(&language.len())
            || !language.bytes().all(|byte| byte.is_ascii_lowercase())
            || !parts.all(|part| (2..=8).contains(&part.len()) && part.bytes().all(|byte| byte.is_ascii_alphanumeric()))
        {
            return None;
        }
        let tag = tag.to_ascii_lowercase();
        if result.contains(&tag) {
            return None;
        }
        result.push(tag);
        if result.len() > MAX_VARIANTS {
            return None;
        }
    }
    Some(result)
}

/// The validator binding name.
pub const NAME: &str = "message-template";

/// Template syntax/schema rules shared by API writes and package validation.
#[derive(Clone, Copy, Debug)]
pub struct Rules;
impl Rules {
    /// Binds the notification template validator explicitly.
    pub fn bind(builder: HooksBuilder) -> HooksBuilder {
        builder.validator(COLLECTION, NAME, Arc::new(Self))
    }
}

/// Whether a variables schema declares a secret variable at any depth (`x-kn-secret`).
pub(crate) fn secret(schema: &Value) -> bool {
    schema.get("x-kn-secret") == Some(&Value::Bool(true))
        || schema
            .get("properties")
            .and_then(Value::as_object)
            .is_some_and(|properties| properties.values().any(secret))
        || schema.get("items").is_some_and(secret)
}

/// Checks one fully coerced template without rendering or retaining caller variables.
/// `packaged_keys` permits additional locale variants of a packaged key, while reserving other
/// `user.*` keys for future platform account mail.
pub fn errors(
    record: &Record,
    packaged_keys: &BTreeSet<String>,
    required_secrets: &BTreeSet<String>,
    backtrack_limit: usize,
) -> Vec<FieldError> {
    checked(record, packaged_keys, required_secrets, backtrack_limit).0
}

/// [`errors`], and the sources a `body` made, so a read that sends them does not make them twice.
fn checked(
    record: &Record,
    packaged_keys: &BTreeSet<String>,
    required_secrets: &BTreeSet<String>,
    backtrack_limit: usize,
) -> (Vec<FieldError>, Option<body::Sources>) {
    let mut errors = Vec::new();
    if let Some(key) = record.get("key").and_then(Value::as_str)
        && key.starts_with("user.")
        && !packaged_keys.contains(key)
    {
        errors.push(FieldError::new(
            "key",
            "reserved",
            "The user.* namespace is reserved for packaged account templates",
        ));
    }
    let Some(schema) = record.get("variables") else {
        return (errors, None);
    };
    if !schema_size_ok(schema) {
        errors.push(FieldError::new(
            "variables",
            "maxBytes",
            "Variables schema exceeds 256 KiB compact JSON",
        ));
        return (errors, None);
    }
    for problem in json_schema::check_schema(schema, backtrack_limit) {
        errors.push(FieldError::new("variables", "schema", problem));
    }
    if schema.get("type") != Some(&Value::String("object".into())) {
        errors.push(FieldError::new(
            "variables",
            "type",
            "Template variables must declare type object",
        ));
    }
    let empty = Map::new();
    let properties = schema.get("properties").and_then(Value::as_object).unwrap_or(&empty);
    for name in ["tenant", "recipient"] {
        if properties.contains_key(name)
            || schema
                .get("required")
                .and_then(Value::as_array)
                .is_some_and(|names| names.iter().any(|value| value.as_str() == Some(name)))
        {
            errors.push(FieldError::new(
                "variables",
                "reserved",
                format!("{name} is supplied by the notification service"),
            ));
        }
    }
    let declared: BTreeSet<&str> = properties.keys().map(String::as_str).collect();
    for root in required_secrets {
        if !properties.get(root).is_some_and(secret) {
            errors.push(FieldError::new(
                "variables",
                "secretVariable",
                "Packaged secret variable classifications cannot be removed",
            ));
        }
    }
    let mut secrets: BTreeSet<&str> = properties
        .iter()
        .filter(|(_, schema)| secret(schema))
        .map(|(name, _)| name.as_str())
        .collect();
    secrets.extend(required_secrets.iter().map(String::as_str));
    let sources = designed(record, schema, &mut errors);
    let written = |part: &str| record.get(part).and_then(Value::as_str).map(Cow::Borrowed);
    // Kn-dev spec p8/45 R30: what a body made goes through every check a written source does.
    let parts = [
        ("subject", written("subject")),
        ("html", written("html")),
        ("text", written("text")),
        (BODY, sources.as_ref().map(|made| Cow::Borrowed(made.html.as_str()))),
        (BODY, sources.as_ref().map(|made| Cow::Borrowed(made.text.as_str()))),
    ];
    for (part, source) in parts {
        let Some(source) = source else {
            continue;
        };
        if part != "subject" && source.len() > MAX_SOURCE_BYTES {
            errors.push(FieldError::new(part, "maxBytes", "Template part exceeds 512 KiB"));
            if part == BODY {
                break;
            }
            continue;
        }
        match kn_template::undeclared_variables(&source) {
            Err(kn_template::Error::Syntax { line, message }) => {
                let mut meta = Map::new();
                meta.insert("line".into(), Value::from(line));
                errors.push(
                    FieldError::new(
                        part,
                        "templateSyntax",
                        format!("Template syntax error at line {line}: {message}"),
                    )
                    .with_meta(meta),
                );
            }
            Err(_) => errors.push(FieldError::new(
                part,
                "templateSyntax",
                "Template cannot be compiled within the email template limits",
            )),
            Ok(names) => {
                for name in names {
                    if !declared.contains(name.as_str()) && !matches!(name.as_str(), "tenant" | "recipient") {
                        errors.push(FieldError::new(
                            part,
                            "undeclaredVariable",
                            format!("Variable '{name}' is not declared"),
                        ));
                    } else if part == "subject" && secrets.contains(name.as_str()) {
                        errors.push(FieldError::new(
                            part,
                            "secretVariable",
                            format!("The subject cannot use the secret variable '{name}'"),
                        ));
                    }
                }
            }
        }
    }
    if !errors.is_empty() {
        return (errors, None);
    }
    (errors, sources)
}

/// The member a designed mail is in.
pub const BODY: &str = "body";

/// The sources of a designed mail. A template has a `body` or `html`, and a plain part of its own
/// only beside `html` (kn-dev spec p8/45 R27).
fn designed(record: &Record, variables: &Value, errors: &mut Vec<FieldError>) -> Option<body::Sources> {
    let given = |member: &str| record.get(member).filter(|value| !value.is_null());
    let body = given(BODY);
    if body.is_some() == given("html").is_some() {
        errors.push(FieldError::new(
            BODY,
            "messageSourceRequired",
            "A template has either a body or HTML",
        ));
    }
    let body = body?;
    if given("text").is_some() {
        errors.push(FieldError::new(
            "text",
            "messageTextDerived",
            "The plain part of a template with a body is made from the body",
        ));
    }
    match body::compile(body, variables) {
        Ok(sources) => Some(sources),
        Err(found) => {
            errors.extend(found);
            None
        }
    }
}

/// What a mail is made from: the sources kn-notify is answered, whatever they were written as.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Parts {
    /// The subject's template.
    pub subject: String,
    /// The HTML part's template.
    pub html: String,
    /// The plain part's template; a body always makes one.
    pub text: Option<String>,
}

/// The members of a template an unsaved one has.
pub const DRAFT: [&str; 5] = ["subject", BODY, "html", "text", "variables"];

/// The parts of the unsaved `template` (its [`DRAFT`] members), or what a save would refuse: the
/// field rules, then the template's own (kn-dev spec p8/45 R36). It has no key, so nothing packaged
/// is a floor for it.
///
/// # Errors
/// One per problem, at the member.
pub fn draft(registry: &core_model::SystemCollectionRegistry, template: &Record) -> Result<Parts, Vec<FieldError>> {
    let mut errors = Vec::new();
    let fields = registry.get(COLLECTION);
    for name in DRAFT {
        match fields.and_then(|collection| collection.field(name)) {
            Some(field) => {
                let value = template.get(name).unwrap_or(&Value::Null);
                crate::validate::check_value(field, value, &mut errors);
            }
            None => errors.push(FieldError::new(name, "schema", "Templates are not installed")),
        }
    }
    if !errors.is_empty() {
        return Err(errors);
    }
    let (errors, made) = checked(template, &BTreeSet::new(), &BTreeSet::new(), backtrack_limit(registry));
    if !errors.is_empty() {
        return Err(errors);
    }
    let written = |name: &str| template.get(name).and_then(Value::as_str).map(str::to_owned);
    let (html, text) = match made {
        Some(made) => (made.html, Some(made.text)),
        None => (written("html").unwrap_or_default(), written("text")),
    };
    Ok(Parts {
        subject: written("subject").unwrap_or_default(),
        html,
        text,
    })
}

/// The regex budget of a template's variables.
pub fn backtrack_limit(registry: &core_model::SystemCollectionRegistry) -> usize {
    registry
        .get(COLLECTION)
        .and_then(|collection| collection.field("key"))
        .map_or(core_model::registry::DEFAULT_REGEX_BACKTRACK_LIMIT, |field| {
            field.backtrack_limit()
        })
}

/// The ceiling of one channel part's source (spec p10/13 R9: `notify.channel.part.max-bytes`,
/// default 4096, is read by kn-notify at a send and may not exceed this).
pub const MAX_CHANNEL_PART_BYTES: usize = 16_384;

/// What a channel's catalog row says it renders: the channel key to its part names, from
/// `notification-channels` (spec p10/13 R1).
pub type ChannelCatalog = std::collections::BTreeMap<String, Vec<String>>;

/// Checks the `channels` member of a template (spec p10/13 R9, R10): every channel the catalog
/// lists but `email`, only the parts it lists, each part a template source that parses, names
/// only declared variables, and uses no secret variable. The errors' pointers reach the part.
pub fn channel_errors(record: &Record, catalog: &ChannelCatalog) -> Vec<FieldError> {
    let mut errors = Vec::new();
    let Some(channels) = record.get("channels") else {
        return errors;
    };
    if channels.is_null() {
        return errors;
    }
    let Some(channels) = channels.as_object() else {
        errors.push(FieldError::new("channels", "type", "Channels must be an object"));
        return errors;
    };
    let empty = Map::new();
    let properties = record
        .get("variables")
        .and_then(|schema| schema.get("properties"))
        .and_then(Value::as_object)
        .unwrap_or(&empty);
    let declared: BTreeSet<&str> = properties.keys().map(String::as_str).collect();
    let secrets: BTreeSet<&str> = properties
        .iter()
        .filter(|(_, schema)| secret(schema))
        .map(|(name, _)| name.as_str())
        .collect();
    // By name, so the errors' order never follows the document's member order.
    let ordered: std::collections::BTreeMap<&String, &Value> = channels.iter().collect();
    for (channel, parts) in ordered {
        let at = format!("channels/{channel}");
        let Some(allowed) = catalog.get(channel).filter(|_| channel != "email") else {
            errors.push(FieldError::new(
                &at,
                "unknownChannelPart",
                "The channel is not one a template carries parts for",
            ));
            continue;
        };
        let Some(parts) = parts.as_object() else {
            errors.push(FieldError::new(&at, "type", "A channel's parts are an object"));
            continue;
        };
        for (part, source) in parts {
            let at = format!("channels/{channel}/{part}");
            if !allowed.iter().any(|name| name == part) {
                errors.push(FieldError::new(
                    &at,
                    "unknownChannelPart",
                    "The channel has no such part",
                ));
                continue;
            }
            let Some(source) = source.as_str() else {
                errors.push(FieldError::new(&at, "type", "A part is a template string"));
                continue;
            };
            if source.len() > MAX_CHANNEL_PART_BYTES {
                errors.push(FieldError::new(&at, "maxBytes", "Channel part exceeds 16 KiB"));
                continue;
            }
            match kn_template::undeclared_variables(source) {
                Err(kn_template::Error::Syntax { line, message }) => {
                    let mut meta = Map::new();
                    meta.insert("line".into(), Value::from(line));
                    errors.push(
                        FieldError::new(
                            &at,
                            "templateSyntax",
                            format!("Template syntax error at line {line}: {message}"),
                        )
                        .with_meta(meta),
                    );
                }
                Err(_) => errors.push(FieldError::new(
                    &at,
                    "templateSyntax",
                    "Template cannot be compiled within the template limits",
                )),
                Ok(names) => {
                    for name in names {
                        if !declared.contains(name.as_str()) && !matches!(name.as_str(), "tenant" | "recipient") {
                            errors.push(FieldError::new(
                                &at,
                                "undeclaredVariable",
                                format!("Variable '{name}' is not declared"),
                            ));
                        } else if secrets.contains(name.as_str()) {
                            // R10: an sms, a push, an inbox row and a chat line are stored or
                            // shown outside the mail path.
                            errors.push(FieldError::new(
                                &at,
                                "secretVariable",
                                format!("A channel part cannot use the secret variable '{name}'"),
                            ));
                        }
                    }
                }
            }
        }
    }
    errors
}

/// The `categoryNotMandatory` rule (spec p10/13 R13): a transactional template that names a
/// category names one whose `mandatory` is true. `mandatory` is the set of mandatory category keys
/// and `known` every category key.
pub fn category_errors(record: &Record, mandatory: &BTreeSet<String>) -> Vec<FieldError> {
    let Some(category) = record.get("category").and_then(Value::as_str) else {
        return Vec::new();
    };
    let transactional = record.get("transactional").and_then(Value::as_bool).unwrap_or(true);
    if transactional && !mandatory.contains(category) {
        return vec![FieldError::new(
            "category",
            "categoryNotMandatory",
            "A transactional template needs a mandatory category",
        )];
    }
    Vec::new()
}

/// The packaged template keys, derived from the checked package graph.
pub fn packaged_keys(registry: &core_model::SystemCollectionRegistry) -> BTreeSet<String> {
    registry
        .package()
        .records_of(COLLECTION)
        .into_iter()
        .flat_map(|file| &file.records)
        .filter_map(|record| record.get("key").and_then(Value::as_str).map(str::to_owned))
        .collect()
}

/// Immutable secrecy lower bound for a packaged key, unioned across every packaged locale.
/// This reads only compiled package content, never tenant-overridden schemas.
pub fn packaged_secrets(registry: &core_model::SystemCollectionRegistry, key: &str) -> BTreeSet<String> {
    let mut result = BTreeSet::new();
    if let Some(file) = registry.package().records_of(COLLECTION) {
        for row in file
            .records
            .iter()
            .filter(|row| row.get("key").and_then(Value::as_str) == Some(key))
        {
            if let Some(properties) = row
                .get("variables")
                .and_then(|schema| schema.get("properties"))
                .and_then(Value::as_object)
            {
                result.extend(
                    properties
                        .iter()
                        .filter(|(_, schema)| secret(schema))
                        .map(|(name, _)| name.clone()),
                );
            }
        }
    }
    result
}

/// Checks case-insensitive variant identity in the embedded package graph.
pub fn locale_problems(registry: &core_model::SystemCollectionRegistry) -> Vec<String> {
    let mut seen = BTreeSet::new();
    let mut problems = Vec::new();
    if let Some(file) = registry.package().records_of(COLLECTION) {
        for record in &file.records {
            let (Some(key), Some(locale)) = (
                record.get("key").and_then(Value::as_str),
                record.get("locale").and_then(Value::as_str),
            ) else {
                continue;
            };
            if !seen.insert((key, locale.to_ascii_lowercase())) {
                problems.push(format!(
                    "message-templates {key}: locale {locale} is duplicated ignoring case"
                ));
            }
        }
    }
    problems
}

/// Reads fresh template variants and their committed metadata version in the caller's tenant.
/// The explicit predicates are required even when RLS is disabled in repository tests.
pub async fn read(
    tx: &mut kn_db::TenantTx<'_>,
    key: &str,
    locales: &[String],
    registry: &core_model::SystemCollectionRegistry,
) -> Result<Option<Value>, WriteError> {
    let locales = candidates(&locales.join(",")).ok_or_else(|| {
        WriteError::Internal("Template lookup requires one to three distinct locale candidates".into())
    })?;
    type Row = (
        String,
        String,
        Option<String>,
        Option<String>,
        Option<String>,
        String,
        Option<i64>,
        bool,
        Option<String>,
        Option<String>,
    );
    let rows: Vec<Row> = sqlx::query_as(
        "SELECT m.locale, m.subject, m.body::text, m.html, m.text, m.variables::text, \
          (SELECT max(v.version_number)::bigint FROM record_version v \
           JOIN collection c ON c.tenant_id = v.tenant_id AND c.id = v.collection_id \
           WHERE v.tenant_id = $1 AND v.record_id = m.id AND c.name = 'message-templates'), \
          m.transactional, m.channels::text, m.category \
         FROM message_template m WHERE m.tenant_id = $1 AND m.key = $2 AND lower(m.locale) = ANY($3::text[]) \
         ORDER BY lower(m.locale), m.locale, m.id LIMIT 4",
    )
    .bind(tx.tenant().as_uuid())
    .bind(key)
    .bind(locales)
    .fetch_all(tx.conn())
    .await?;
    if rows.is_empty() {
        return Ok(None);
    }
    if rows.len() > MAX_VARIANTS {
        return Err(WriteError::Internal("Ambiguous template locale candidates".into()));
    }
    let keys = packaged_keys(registry);
    let required_secrets = packaged_secrets(registry, key);
    let limit = backtrack_limit(registry);
    let mut variants = Vec::with_capacity(rows.len());
    for (locale, subject, designed, html, text, variables, version, transactional, channels, category) in rows {
        let version = version
            .filter(|version| *version >= 1)
            .ok_or_else(|| WriteError::Internal("Message template has no committed metadata version".into()))?;
        let too_long = |source: &Option<String>| source.as_ref().is_some_and(|source| source.len() > MAX_SOURCE_BYTES);
        if too_long(&html) || too_long(&text) || variables.len() > MAX_VARIABLE_SCHEMA_BYTES * 2 {
            return Err(WriteError::Internal("Template source exceeds transport bounds".into()));
        }
        let variables: Value = serde_json::from_str(&variables)
            .map_err(|_| WriteError::Internal("Message template variables are corrupt".into()))?;
        if !schema_size_ok(&variables) {
            return Err(WriteError::Internal("Template schema exceeds transport bounds".into()));
        }
        let designed: Option<Value> = designed
            .map(|body| serde_json::from_str(&body))
            .transpose()
            .map_err(|_| WriteError::Internal("Message template body is corrupt".into()))?;
        let record: Record =
            serde_json::json!({"key":key,"variables":variables,"subject":subject,"body":designed,"html":html,"text":text})
                .as_object()
                .cloned()
                .unwrap_or_default();
        let (found, made) = checked(&record, &keys, &required_secrets, limit);
        if !found.is_empty() {
            return Err(WriteError::Unavailable {
                code: "SERVICE_UNAVAILABLE",
                detail: "Template configuration is unavailable".into(),
                retry_after_secs: 1,
            });
        }
        // Kn-dev spec p8/45 R30: a body is made into its sources at every read, so what is sent is
        // what this release makes of it, and kn-notify's answer has one shape.
        let (html, text) = match made {
            Some(made) => (Some(made.html), Some(made.text)),
            None => (html, text),
        };
        // Kn-dev spec p5/13 C2: a variant with `transactional: false` renders bulk mail.
        // Kn-dev spec p10/13 R9, R13: the channel parts and the category ride with the variant.
        let channels: Value = match channels {
            Some(channels) => serde_json::from_str(&channels)
                .map_err(|_| WriteError::Internal("Message template channels are corrupt".into()))?,
            None => Value::Object(Map::new()),
        };
        variants.push(serde_json::json!({"locale":locale,"subject":subject,"html":html,"text":text,"variables":variables,"version":version,"transactional":transactional,"channels":channels,"category":category}));
    }
    Ok(Some(serde_json::json!({"key":key,"variants":variants})))
}

impl ValidatorHook for Rules {
    fn validate<'a>(
        &'a self,
        context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        _before: Option<&'a Record>,
        after: &'a Record,
    ) -> BoxFuture<'a, Result<Vec<FieldError>, WriteError>> {
        async move {
            let limit = context
                .collection
                .field("key")
                .map_or(core_model::registry::DEFAULT_REGEX_BACKTRACK_LIMIT, |field| {
                    field.backtrack_limit()
                });
            let key = after.get("key").and_then(Value::as_str).unwrap_or_default();
            let mut found = errors(
                after,
                &packaged_keys(context.registry),
                &packaged_secrets(context.registry, key),
                limit,
            );
            // Kn-dev spec p10/13 R9, R10, R13: the channel parts and the category.
            if after.get("channels").is_some_and(|channels| !channels.is_null()) {
                let mut catalog = ChannelCatalog::new();
                if let Some(channels) = context.registry.get("notification-channels") {
                    for row in store::list(tx, channels).await? {
                        if let Some(name) = row.get("key").and_then(Value::as_str) {
                            let parts = row
                                .get("parts")
                                .and_then(Value::as_array)
                                .map(|parts| parts.iter().filter_map(Value::as_str).map(str::to_owned).collect())
                                .unwrap_or_default();
                            catalog.insert(name.to_owned(), parts);
                        }
                    }
                }
                found.extend(channel_errors(after, &catalog));
            }
            if after.get("category").is_some_and(|category| !category.is_null()) {
                let mut mandatory = BTreeSet::new();
                if let Some(categories) = context.registry.get("notification-categories") {
                    for row in store::list(tx, categories).await? {
                        if row.get("mandatory").and_then(Value::as_bool) == Some(true)
                            && let Some(name) = row.get("key").and_then(Value::as_str)
                        {
                            mandatory.insert(name.to_owned());
                        }
                    }
                }
                found.extend(category_errors(after, &mandatory));
            }
            Ok(found)
        }
        .boxed()
    }

    fn reads(&self, _collection: &Collection) -> Vec<StoredRead> {
        // An update checks the merged row, and an error names what it found in a stored part.
        StoredRead::each(
            &Trigger::AnyUpdate,
            COLLECTION,
            &[
                "key",
                "variables",
                "subject",
                "body",
                "html",
                "text",
                "channels",
                "category",
                "transactional",
            ],
        )
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use serde_json::json;
    fn template() -> Record {
        json!({"key":"invoice.ready", "subject":"{{ tenant.name }} invoice", "html":"<p>Hello {{ firstName|default('there') }}</p>{{ actionUrl }}", "variables":{"type":"object","properties":{"firstName":{"type":"string"},"actionUrl":{"type":"string","x-kn-secret":true}},"required":["actionUrl"]}}).as_object().unwrap().clone()
    }
    fn codes(record: &Record) -> Vec<(Option<String>, Option<String>)> {
        errors(
            record,
            &BTreeSet::from(["user.invite".into()]),
            &BTreeSet::new(),
            1_000_000,
        )
        .into_iter()
        .map(|error| (error.field, error.code))
        .collect()
    }
    /// Kn-dev spec p10/13 R9, R10: the channel parts of a template, each at its own pointer.
    #[test]
    fn unknown_channel_part() {
        let catalog: ChannelCatalog = [
            ("sms".to_owned(), vec!["text".to_owned()]),
            ("push".to_owned(), vec!["title".to_owned(), "body".to_owned()]),
            ("email".to_owned(), vec!["subject".to_owned()]),
        ]
        .into();
        let mut record = template();
        record.insert(
            "channels".into(),
            json!({"sms": {"text": "Hi {{ firstName }}"}, "push": {"title": "T", "body": "B", "route": "x"}, "fax": {"text": "x"}, "email": {"subject": "x"}}),
        );
        let found = channel_errors(&record, &catalog)
            .into_iter()
            .map(|e| (e.field.unwrap(), e.code.unwrap()))
            .collect::<Vec<_>>();
        assert_eq!(
            found,
            [
                ("channels/email".to_owned(), "unknownChannelPart".to_owned()),
                ("channels/fax".to_owned(), "unknownChannelPart".to_owned()),
                ("channels/push/route".to_owned(), "unknownChannelPart".to_owned()),
            ]
        );
    }

    /// Kn-dev spec p10/13 R10: a channel part parses, names declared variables only, and never a
    /// secret one.
    #[test]
    fn a_channel_part_with_a_secret_variable_is_refused() {
        let catalog: ChannelCatalog = [("sms".to_owned(), vec!["text".to_owned()])].into();
        let mut record = template();
        record.insert(
            "channels".into(),
            json!({"sms": {"text": "Code {{ actionUrl }} {{ nope }} {{ tenant.name }}"}}),
        );
        let found = channel_errors(&record, &catalog)
            .into_iter()
            .map(|e| (e.field.unwrap(), e.code.unwrap()))
            .collect::<Vec<_>>();
        assert_eq!(
            found,
            [
                ("channels/sms/text".to_owned(), "secretVariable".to_owned()),
                ("channels/sms/text".to_owned(), "undeclaredVariable".to_owned()),
            ]
        );
        record.insert("channels".into(), json!({"sms": {"text": "{% if %}"}}));
        assert_eq!(
            channel_errors(&record, &catalog)[0].code.as_deref(),
            Some("templateSyntax")
        );
    }

    /// Kn-dev spec p10/13 R13: a transactional template that names a category names a mandatory one.
    #[test]
    fn a_transactional_template_needs_a_mandatory_category() {
        let mandatory: BTreeSet<String> = ["security".to_owned()].into();
        let mut record = template();
        assert!(category_errors(&record, &mandatory).is_empty(), "no category: derived");
        record.insert("category".into(), json!("activity"));
        assert_eq!(
            category_errors(&record, &mandatory)[0].code.as_deref(),
            Some("categoryNotMandatory")
        );
        record.insert("transactional".into(), json!(false));
        assert!(
            category_errors(&record, &mandatory).is_empty(),
            "bulk mail may be optional"
        );
        record.insert("transactional".into(), json!(true));
        record.insert("category".into(), json!("security"));
        assert!(category_errors(&record, &mandatory).is_empty());
    }

    /// Kn-dev spec p5/13 C2: `transactional` is a required boolean whose default is `true`, so a
    /// template written without it (every packaged one) stays transactional; the column's default
    /// is the same (migration 0094), and the internal read answers it per variant
    /// (`authz_it::message_templates`).
    #[test]
    fn transactional_defaults_true() {
        let registry = crate::testing::registry_with(&[], Vec::new());
        let field = registry.get(COLLECTION).unwrap().field("transactional").unwrap();
        assert_eq!(field.spec.type_key, "BOOLEAN");
        assert!(field.required);
        assert_eq!(field.spec.default, Some(json!(true)));
        assert!(!field.spec.system_maintained);
    }

    #[test]
    fn candidate_lookup_is_required_deduplicated_and_bounded() {
        assert_eq!(
            candidates("en-US,en,de"),
            Some(vec!["en-us".into(), "en".into(), "de".into()])
        );
        for invalid in ["", "en,en", "en-US,en-us", "en,de,fr,es", "en-x", "EN-us", "en_US"] {
            assert!(candidates(invalid).is_none());
        }
        let mut row = template();
        row.get_mut("variables").unwrap()["description"] = json!("x".repeat(MAX_VARIABLE_SCHEMA_BYTES));
        assert_eq!(codes(&row), vec![(Some("variables".into()), Some("maxBytes".into()))]);
    }

    #[test]
    fn packaged_secret_floor_survives_schema_downgrade_and_subject_edits() {
        let mut row = template();
        row.get_mut("variables").unwrap()["properties"]["actionUrl"]["x-kn-secret"] = json!(false);
        row.insert("subject".into(), json!("{{ actionUrl }}"));
        let errors = errors(&row, &BTreeSet::new(), &BTreeSet::from(["actionUrl".into()]), 1_000_000);
        assert!(errors.iter().any(
            |error| error.field.as_deref() == Some("variables") && error.code.as_deref() == Some("secretVariable")
        ));
        assert!(
            errors
                .iter()
                .any(|error| error.field.as_deref() == Some("subject")
                    && error.code.as_deref() == Some("secretVariable"))
        );
    }

    #[test]
    fn optional_names_and_reserved_context_compile_without_rendering() {
        assert!(codes(&template()).is_empty());
        let mut row = template();
        row.insert("key".into(), json!("user.invite"));
        assert!(codes(&row).is_empty());
        row.insert("key".into(), json!("user.custom"));
        assert_eq!(codes(&row), vec![(Some("key".into()), Some("reserved".into()))]);
    }
    #[test]
    fn parser_errors_and_undeclared_names_are_part_specific() {
        let mut row = template();
        row.insert("text".into(), json!("{{ missing }}"));
        assert_eq!(
            codes(&row),
            vec![(Some("text".into()), Some("undeclaredVariable".into()))]
        );
        row.insert("text".into(), json!("{% if %}"));
        assert_eq!(codes(&row), vec![(Some("text".into()), Some("templateSyntax".into()))]);
    }
    #[test]
    fn secret_subjects_and_reserved_variable_declarations_are_refused() {
        let mut row = template();
        row.insert("subject".into(), json!("{{ actionUrl }}"));
        assert_eq!(
            codes(&row),
            vec![(Some("subject".into()), Some("secretVariable".into()))]
        );
        let mut row = template();
        row.get_mut("variables").unwrap()["properties"]["recipient"] = json!({"type":"object"});
        assert!(codes(&row).contains(&(Some("variables".into()), Some("reserved".into()))));
        let mut row = template();
        row.get_mut("variables").unwrap()["properties"]["nested"] =
            json!({"type":"object","properties":{"token":{"type":"string","x-kn-secret":true}}});
        row.insert("subject".into(), json!("{{ nested.token }}"));
        assert!(codes(&row).contains(&(Some("subject".into()), Some("secretVariable".into()))));
    }
}
