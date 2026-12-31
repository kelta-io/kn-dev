//! The rules of `llm-models` and `llm-prompts` (kn-dev spec p10/12 R1, R2, R4-R8). A security
//! path (`.github/security-paths.yaml`): a model is a place tenant data can go.
//!
//! `llm-model-rules` checks a model's base URL (normalized, on an approved host, `egressHostNotApproved`),
//! its credential (bound to the same base URL, `credentialBindingMismatch`), its protocol (a row
//! of the `llm-protocols` catalog) and its numbers. `llm-prompt-rules` fills a version
//! (`max + 1` under the name's advisory lock), checks the template and the system text, keeps a
//! published version immutable (`immutable`) and refuses to publish a prompt whose output schema
//! or default model is wrong. A published or retired version cannot be deleted (`409 IN_USE`).

use std::sync::Arc;

use core_llm::cost::Price;
use core_llm::template::{self, Problem, Template};
use core_model::Collection;
use futures::FutureExt as _;
use futures::future::BoxFuture;
use serde_json::{Map, Value, json};

use crate::actor::Actor;
use crate::apis::{CREDENTIAL_BINDING_MISMATCH, EGRESS_HOST_NOT_APPROVED, host_port, normalize_base_url};
use crate::error::{FieldError, WriteError};
use crate::guards::references::IN_USE;
use crate::hooks::{
    DefaultsHook, DeleteGuard, EffectHook, HookContext, HooksBuilder, NormalizeHook, StoredRead, Trigger, ValidatorHook,
};
use crate::store::{Record, Tx, on_conn};

/// The model collection.
pub const MODELS: &str = "llm-models";
/// The prompt collection.
pub const PROMPTS: &str = "llm-prompts";
/// The model hook's name in the binding snapshot.
pub const MODEL_RULES: &str = "llm-model-rules";
/// The names of the prompts the platform ships start so; only its package writes them (kn-dev spec
/// p11/03 R14).
pub const PACKAGED_PREFIX: &str = "core-";
/// The setting that names the model of the report assistant (kn-dev spec p11/03 R15).
pub const REPORTS_MODEL: &str = "reports.ai.model";
/// The prompt hook's name in the binding snapshot.
pub const PROMPT_RULES: &str = "llm-prompt-rules";
/// A literal prompt a flow's task names (R9): its pointer, name and optional version.
#[derive(Debug, PartialEq, Eq)]
pub struct LiteralPrompt {
    /// The JSON pointer of the task's `parameters/prompt`.
    pub pointer: String,
    /// The prompt's name.
    pub name: String,
    /// The pinned version, if any.
    pub version: Option<i64>,
    /// Whether the task provides a review configuration.
    pub has_review: bool,
}

fn tasks<'a>(value: &'a Value, at: &str, out: &mut Vec<(String, &'a Value)>) {
    match value {
        Value::Object(map) => {
            if map.get("tool").and_then(Value::as_str) == Some("llm.complete")
                && let Some(parameters) = map.get("parameters")
            {
                out.push((format!("{at}/parameters"), parameters));
            }
            for (key, child) in map {
                tasks(
                    child,
                    &format!("{at}/{}", key.replace('~', "~0").replace('/', "~1")),
                    out,
                );
            }
        }
        Value::Array(items) => {
            for (i, child) in items.iter().enumerate() {
                tasks(child, &format!("{at}/{i}"), out);
            }
        }
        _ => {}
    }
}

/// The `llm.complete` tasks of `definition` whose `parameters.prompt` is a literal
/// `{name, version?}` (a path expression is not checked at save).
#[must_use]
pub fn literal_prompts(definition: &Value) -> Vec<LiteralPrompt> {
    let mut found = Vec::new();
    tasks(definition, "", &mut found);
    found
        .into_iter()
        .filter_map(|(at, parameters)| {
            let prompt = parameters.get("prompt")?.as_object()?;
            let name = prompt.get("name")?.as_str()?;
            Some(LiteralPrompt {
                pointer: format!("{at}/prompt"),
                name: name.to_owned(),
                version: prompt.get("version").and_then(Value::as_i64),
                has_review: parameters.get("review").is_some_and(Value::is_object),
            })
        })
        .collect()
}

/// Review process names paired with each task's JSON pointer, including tasks with dynamic prompts.
pub(crate) fn literal_reviews(definition: &Value) -> Vec<(String, &str)> {
    let mut found = Vec::new();
    tasks(definition, "", &mut found);
    found
        .into_iter()
        .filter_map(|(at, params)| {
            let review = params.get("review")?;
            Some((
                format!("{at}/review/process"),
                review.get("process").and_then(Value::as_str).unwrap_or_default(),
            ))
        })
        .collect()
}

/// The attributes that decide where a model's call goes and which credential goes with it (R15).
pub const DESTINATION: [&str; 4] = ["baseUrl", "credential", "protocol", "model"];

/// Whether a write of a model opens a destination or a credential: a create, or an update whose
/// `after` differs from `stored` in a [`DESTINATION`] attribute (a PAT needs the tenant's consent).
#[must_use]
pub fn opens_destination(
    creating: bool,
    stored: Option<&Map<String, Value>>,
    after: Option<&Map<String, Value>>,
) -> bool {
    if creating {
        return true;
    }
    let (Some(stored), Some(after)) = (stored, after) else {
        return false;
    };
    DESTINATION
        .iter()
        .any(|a| after.contains_key(*a) && stored.get(*a) != after.get(*a))
}

/// The hook name of `llm-model.changed` (R21).
pub const MODEL_AUDIT: &str = "llm-model-audit";
/// The attributes whose change is an `updated` model.
const MODEL_ATTRIBUTES: [&str; 9] = [
    "protocol",
    "baseUrl",
    "model",
    "credential",
    "defaults",
    "limits",
    "pricing",
    "timeoutSeconds",
    "active",
];
/// The credential types a model accepts (R1, `flows.llm`).
pub const CREDENTIAL_TYPES: [&str; 2] = ["api-key", "bearer-token"];

/// `400`: the template is not the grammar.
pub const TEMPLATE_INVALID: &str = "templateInvalid";
/// `400`: the template names an undeclared variable.
pub const TEMPLATE_UNKNOWN_VARIABLE: &str = "templateUnknownVariable";
/// `400`: the system text holds a variable.
pub const SYSTEM_NOT_TEMPLATED: &str = "systemNotTemplated";
/// `400`: a published version's attribute changed.
pub const IMMUTABLE: &str = "immutable";

const BACKTRACK: usize = 10_000;
/// The attributes a published version freezes (everything but `status`).
const FROZEN: [&str; 9] = [
    "description",
    "system",
    "user",
    "variables",
    "outputSchema",
    "model",
    "parameters",
    "reviewRequired",
    "changeNote",
];

fn text<'a>(record: &'a Record, key: &str) -> Option<&'a str> {
    record.get(key).and_then(Value::as_str)
}

/// The prompt's declared variable names: the `properties` of its `variables` schema.
#[must_use]
pub fn declared(record: &Record) -> Vec<String> {
    record
        .get("variables")
        .and_then(|v| v.get("properties"))
        .and_then(Value::as_object)
        .map(|p| p.keys().cloned().collect())
        .unwrap_or_default()
}

/// The template and system problems of `record` (R6, R7), as field errors.
#[must_use]
pub fn template_problems(record: &Record) -> Vec<FieldError> {
    let mut errors = Vec::new();
    if let Some(system) = text(record, "system")
        && template::check_system(system).is_err()
    {
        errors.push(FieldError::new(
            "system",
            SYSTEM_NOT_TEMPLATED,
            "The system text takes no variable: put run data in the user message",
        ));
    }
    if let Some(user) = text(record, "user") {
        let names = declared(record);
        let refs: Vec<&str> = names.iter().map(String::as_str).collect();
        match Template::parse(user, &refs) {
            Ok(_) => {}
            Err(Problem::Invalid { line, column }) => errors.push(FieldError::new(
                "user",
                TEMPLATE_INVALID,
                format!("The template is not valid at line {line}, column {column}"),
            )),
            Err(Problem::UnknownVariable { name, line, column }) => errors.push(FieldError::new(
                "user",
                TEMPLATE_UNKNOWN_VARIABLE,
                format!("`{name}` is not a declared variable (line {line}, column {column})"),
            )),
            Err(Problem::SystemTemplated) => {}
        }
    }
    errors
}

/// What publishing needs of the record itself (R8): an output schema in the platform's subset
/// with `type: object` at the root.
#[must_use]
pub fn publish_problems(record: &Record) -> Vec<FieldError> {
    let Some(schema) = record.get("outputSchema").filter(|s| !s.is_null()) else {
        return vec![FieldError::new(
            "outputSchema",
            "required",
            "A published prompt needs an output schema",
        )];
    };
    let mut errors: Vec<FieldError> = core_catalogs::json_schema::check_schema(schema, BACKTRACK)
        .into_iter()
        .map(|p| FieldError::new("outputSchema", "schema", p))
        .collect();
    if schema.get("type").and_then(Value::as_str) != Some("object") {
        errors.push(FieldError::new(
            "outputSchema/type",
            "type",
            "The output schema is an object at the root",
        ));
    }
    errors
}

/// R8: the prompt's rendered size, each variable at its schema's `maxLength`, above `max` bytes.
#[must_use]
pub fn size_problem(record: &Record, max: u64) -> Option<FieldError> {
    let user = text(record, "user").unwrap_or_default();
    let mut size = u64::try_from(text(record, "system").unwrap_or_default().len() + user.len()).unwrap_or(u64::MAX);
    if let Some(properties) = record
        .get("variables")
        .and_then(|v| v.get("properties"))
        .and_then(Value::as_object)
    {
        for (name, schema) in properties {
            let longest = schema.get("maxLength").and_then(Value::as_u64).unwrap_or(0);
            let uses = u64::try_from(user.matches(&format!("{{{{{name}")).count()).unwrap_or(0);
            size = size.saturating_add(longest.saturating_mul(uses));
        }
    }
    (size > max).then(|| {
        FieldError::new(
            "user",
            "promptTooLarge",
            format!("The rendered prompt can reach {size} bytes; the limit is {max}"),
        )
    })
}

/// The attribute a published or retired version may not change, when `after` differs from
/// `before` in one (R5). `status` may go `PUBLISHED` to `RETIRED` only.
#[must_use]
pub fn immutable_problems(before: &Record, after: &Record) -> Vec<FieldError> {
    let was = text(before, "status").unwrap_or("DRAFT");
    if was == "DRAFT" {
        return Vec::new();
    }
    let mut errors: Vec<FieldError> = FROZEN
        .iter()
        .filter(|k| before.get(**k).unwrap_or(&Value::Null) != after.get(**k).unwrap_or(&Value::Null))
        .map(|k| FieldError::new(k, IMMUTABLE, "A published version never changes: write a new version"))
        .collect();
    let now = text(after, "status").unwrap_or(was);
    if now != was && !(was == "PUBLISHED" && now == "RETIRED") {
        errors.push(FieldError::new(
            "status",
            IMMUTABLE,
            "A published version can only be retired",
        ));
    }
    errors
}

/// Whether `name` is a packaged prompt's.
fn is_packaged(name: Option<&str>) -> bool {
    name.is_some_and(|name| name.starts_with(PACKAGED_PREFIX))
}

/// Kn-dev spec p11/03 R14: a workspace reads the platform's prompts and changes none, not even to
/// retire one: each was scored as it is. `None` for the package's own writes.
#[must_use]
pub fn packaged_problem(actor: &Actor, name: Option<&str>) -> Option<FieldError> {
    let package = [Actor::MIGRATE, Actor::PACKAGE_INSTALL].contains(actor);
    (is_packaged(name) && !package).then(|| {
        FieldError::new(
            "name",
            IMMUTABLE,
            "Prompts whose name starts with \"core-\" come with the platform and cannot be written. Use another name",
        )
    })
}

/// The rules.
pub struct Rules {
    settings: kn_settings::Settings,
}

impl std::fmt::Debug for Rules {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Rules").finish_non_exhaustive()
    }
}

impl Rules {
    /// Binds the model and prompt rules.
    pub fn bind(builder: HooksBuilder, settings: &kn_settings::Settings) -> HooksBuilder {
        let rules = Arc::new(Self {
            settings: settings.clone(),
        });
        builder
            .normalize(MODELS, MODEL_RULES, rules.clone())
            .validator(MODELS, MODEL_RULES, rules.clone())
            .defaults(PROMPTS, PROMPT_RULES, rules.clone())
            .validator(PROMPTS, PROMPT_RULES, rules.clone())
            .delete_guard(PROMPTS, PROMPT_RULES, rules)
            .effect(MODELS, MODEL_AUDIT, Arc::new(ModelAudit))
            .delete_guard(MODELS, MODEL_AUDIT, Arc::new(ModelAudit))
    }
}

/// A model's number problems (R1).
#[must_use]
pub fn model_number_problems(record: &Record) -> Vec<FieldError> {
    let mut errors = Vec::new();
    if let Some(t) = record
        .get("defaults")
        .and_then(|d| d.get("temperature"))
        .and_then(Value::as_f64)
        && !(0.0..=2.0).contains(&t)
    {
        errors.push(FieldError::new(
            "defaults/temperature",
            "maxValue",
            "Temperature is 0 to 2",
        ));
    }
    if let Some(p) = record.get("pricing").filter(|p| !p.is_null()) {
        let a = p.get("inputPerMillionTokens").and_then(Value::as_str);
        let b = p.get("outputPerMillionTokens").and_then(Value::as_str);
        if !matches!((a, b), (Some(a), Some(b)) if Price::parse(a, b).is_some()) {
            errors.push(FieldError::new(
                "pricing",
                "format",
                "Both prices are non-negative decimal strings",
            ));
        }
        let currency = p.get("currency").and_then(Value::as_str).unwrap_or("");
        if currency.len() != 3 || !currency.chars().all(|c| c.is_ascii_uppercase()) {
            errors.push(FieldError::new("pricing/currency", "pattern", "An ISO 4217 code"));
        }
    }
    errors
}

impl NormalizeHook for Rules {
    fn normalize<'a>(
        &'a self,
        _context: HookContext<'a>,
        _before: Option<&'a Record>,
        body: &'a mut Record,
    ) -> Result<(), WriteError> {
        if let Some(base) = body.get("baseUrl").and_then(Value::as_str)
            && let Some(normalized) = normalize_base_url(base)
        {
            body.insert("baseUrl".to_owned(), Value::String(normalized));
        }
        Ok(())
    }

    fn reads(&self, _collection: &Collection) -> Vec<StoredRead> {
        Vec::new()
    }
}

async fn exists(tx: &mut Tx<'_, '_>, sql: &'static str, key: &str) -> Result<bool, WriteError> {
    let Some(tenant) = tx.tenant() else {
        return Ok(false);
    };
    let key = key.to_owned();
    let found: Option<i32> = on_conn!(tx, |conn| {
        sqlx::query_scalar(sql)
            .bind(tenant.as_uuid())
            .bind(&key)
            .fetch_optional(conn)
            .await?
    });
    Ok(found.is_some())
}

impl ValidatorHook for Rules {
    fn validate<'a>(
        &'a self,
        context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        before: Option<&'a Record>,
        after: &'a Record,
    ) -> BoxFuture<'a, Result<Vec<FieldError>, WriteError>> {
        async move {
            if context.collection.name() == PROMPTS {
                let mut errors = template_problems(after);
                if let Some(before) = before {
                    errors.extend(immutable_problems(before, after));
                }
                errors.extend(packaged_problem(context.actor, text(after, "name")));
                let publishing = text(after, "status") == Some("PUBLISHED")
                    && before.is_none_or(|b| text(b, "status") == Some("DRAFT"));
                if publishing {
                    errors.extend(publish_problems(after));
                    // R8: the rendered size with every variable at its maximum.
                    if let Some(tenant) = tx.tenant()
                        && let Ok(view) = self.settings.tenant(tenant).await
                    {
                        let max: u64 = view.u64_or("llm.max-input-bytes", 262_144);
                        errors.extend(size_problem(after, max));
                    }
                    if let Some(model) = text(after, "model")
                        && !exists(
                            tx,
                            "SELECT 1 FROM llm_model WHERE tenant_id = $1 AND name = $2 AND active",
                            model,
                        )
                        .await?
                    {
                        errors.push(FieldError::new(
                            "model",
                            "reference",
                            "The default model is missing or inactive",
                        ));
                    }
                }
                return Ok(errors);
            }
            let mut errors = model_number_problems(after);
            let base = text(after, "baseUrl").and_then(normalize_base_url);
            if text(after, "baseUrl").is_some() && base.is_none() {
                errors.push(FieldError::new(
                    "baseUrl",
                    "pattern",
                    "An absolute https URL without userinfo, query or fragment",
                ));
            }
            if let Some(protocol) = text(after, "protocol")
                && !exists(
                    tx,
                    "SELECT 1 FROM llm_protocol WHERE tenant_id = $1 AND key = $2",
                    protocol,
                )
                .await?
            {
                errors.push(FieldError::new(
                    "protocol",
                    "reference",
                    "Not a protocol of the catalog",
                ));
            }
            if let Some(base) = &base {
                if let Some((host, port)) = host_port(base) {
                    let Some(tenant) = tx.tenant() else {
                        return Ok(errors);
                    };
                    let h = host.clone();
                    let found: Option<i32> = on_conn!(tx, |conn| {
                        sqlx::query_scalar("SELECT 1 FROM egress_host WHERE tenant_id = $1 AND host = $2 AND port = $3")
                            .bind(tenant.as_uuid())
                            .bind(&h)
                            .bind(i32::from(port))
                            .fetch_optional(conn)
                            .await?
                    });
                    if found.is_none() {
                        errors.push(FieldError::new(
                            "baseUrl",
                            EGRESS_HOST_NOT_APPROVED,
                            format!("{host}:{port} is not an approved host"),
                        ));
                    }
                }
                if let Some(name) = text(after, "credential")
                    && let Some(tenant) = tx.tenant()
                {
                    let n = name.to_owned();
                    let found: Option<(String, Option<Value>)> = on_conn!(tx, |conn| {
                        sqlx::query_as(
                            "SELECT credential_type, properties FROM credential WHERE tenant_id = $1 AND name = $2",
                        )
                        .bind(tenant.as_uuid())
                        .bind(&n)
                        .fetch_optional(conn)
                        .await?
                    });
                    // A missing credential or one of another type is the reference guard's.
                    if let Some((kind, props)) = found
                        && CREDENTIAL_TYPES.contains(&kind.as_str())
                    {
                        let bound = props
                            .as_ref()
                            .and_then(|p| p.get("baseUrl"))
                            .and_then(Value::as_str)
                            .and_then(normalize_base_url);
                        if bound.as_deref() != Some(base.as_str()) {
                            errors.push(FieldError::new(
                                "credential",
                                CREDENTIAL_BINDING_MISMATCH,
                                "The credential is bound to another base URL",
                            ));
                        }
                    }
                }
            }
            Ok(errors)
        }
        .boxed()
    }

    fn reads(&self, collection: &Collection) -> Vec<StoredRead> {
        if collection.name() == PROMPTS {
            StoredRead::each(
                &Trigger::AnyUpdate,
                PROMPTS,
                &[
                    "name",
                    "status",
                    "system",
                    "user",
                    "variables",
                    "outputSchema",
                    "model",
                    "parameters",
                    "reviewRequired",
                    "description",
                    "changeNote",
                ],
            )
        } else {
            StoredRead::each(
                &Trigger::AnyUpdate,
                MODELS,
                &["baseUrl", "credential", "protocol", "defaults", "pricing"],
            )
        }
    }
}

impl DefaultsHook for Rules {
    fn fill<'a>(
        &'a self,
        _context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        record: &'a mut Record,
    ) -> BoxFuture<'a, Result<(), WriteError>> {
        async move {
            if record.get("version").is_some_and(|v| !v.is_null()) {
                return Ok(());
            }
            let (Some(tenant), Some(name)) = (tx.tenant(), text(record, "name").map(str::to_owned)) else {
                return Ok(());
            };
            // R4: max + 1 of the name under the name's advisory lock.
            let lock = format!("llm-prompt:{}:{name}", tenant.as_uuid());
            on_conn!(tx, |conn| {
                sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1, 0))")
                    .bind(&lock)
                    .execute(conn)
                    .await?;
            });
            let highest: Option<i32> = on_conn!(tx, |conn| {
                sqlx::query_scalar("SELECT max(version) FROM llm_prompt WHERE tenant_id = $1 AND name = $2")
                    .bind(tenant.as_uuid())
                    .bind(&name)
                    .fetch_one(conn)
                    .await?
            });
            let next = highest.unwrap_or(0) + 1;
            record.insert("version".to_owned(), json!(next));
            Ok(())
        }
        .boxed()
    }

    fn reads(&self, _collection: &Collection) -> Vec<StoredRead> {
        Vec::new()
    }
}

impl DeleteGuard for Rules {
    fn check<'a>(
        &'a self,
        context: HookContext<'a>,
        _tx: &'a mut Tx<'_, '_>,
        record: &'a Record,
        _confirmed: bool,
    ) -> BoxFuture<'a, Result<(), WriteError>> {
        async move {
            // R5: only a draft is deleted; a packaged prompt never, by a workspace.
            if text(record, "status").is_some_and(|s| s != "DRAFT")
                || packaged_problem(context.actor, text(record, "name")).is_some()
            {
                return Err(WriteError::Conflict {
                    code: IN_USE,
                    detail: "A published version is never deleted".to_owned(),
                    meta: Map::new(),
                });
            }
            Ok(())
        }
        .boxed()
    }

    fn reads(&self, _collection: &Collection) -> Vec<StoredRead> {
        vec![
            StoredRead::new(Trigger::Delete, PROMPTS, "status"),
            StoredRead::new(Trigger::Delete, PROMPTS, "name"),
        ]
    }
}

#[cfg(test)]
mod size_tests {
    use super::*;

    #[test]
    fn a_variable_at_its_maximum_counts() {
        let r: Record = serde_json::from_value(json!({"user": "Say {{name}} and {{name}}",
            "variables": {"properties": {"name": {"type": "string", "maxLength": 100}}}}))
        .unwrap();
        assert!(size_problem(&r, 300).is_none());
        assert_eq!(size_problem(&r, 200).unwrap().code.as_deref(), Some("promptTooLarge"));
    }
}

#[cfg(test)]
mod literal_tests {
    use super::*;

    #[test]
    fn literal_prompts_are_found_by_pointer() {
        let d = json!({"startAt": "A", "states": {
            "A": {"type": "task", "tool": "llm.complete", "parameters": {"prompt": {"name": "p", "version": 2}}},
            "B": {"type": "task", "tool": "llm.complete", "parameters": {"prompt": "$.x"}}}});
        assert_eq!(
            literal_prompts(&d),
            vec![LiteralPrompt {
                pointer: "/states/A/parameters/prompt".into(),
                name: "p".into(),
                version: Some(2),
                has_review: false,
            }]
        );
    }
}

#[cfg(test)]
#[allow(clippy::items_after_test_module)]
mod tests {
    use super::*;

    fn rec(v: Value) -> Record {
        v.as_object().unwrap().clone()
    }

    #[test]
    fn templates_and_system_text() {
        let ok = rec(json!({"system": "static", "user": "Hi {{name}}", "variables": {"properties": {"name": {}}}}));
        assert!(template_problems(&ok).is_empty());
        let bad = rec(json!({"system": "a {{x}}", "user": "{{y}}", "variables": {"properties": {"name": {}}}}));
        let codes: Vec<_> = template_problems(&bad)
            .into_iter()
            .map(|e| e.code().to_owned())
            .collect();
        assert_eq!(codes, [SYSTEM_NOT_TEMPLATED, TEMPLATE_UNKNOWN_VARIABLE]);
        let broken = rec(json!({"user": "{{#if x}}", "variables": {"properties": {"x": {}}}}));
        assert_eq!(template_problems(&broken)[0].code(), TEMPLATE_INVALID);
    }

    /// Kn-dev spec p11/03 R14: only the platform's package writes the names it keeps.
    #[test]
    fn a_packaged_prompt_is_the_packages_own() {
        let user = Actor::User {
            tenant_id: kn_db::TenantId::generate(),
            user_id: uuid::Uuid::nil(),
            via: None,
            credential: None,
        };
        assert_eq!(
            packaged_problem(&user, Some("core-report-draft")).unwrap().code(),
            IMMUTABLE
        );
        for (actor, name) in [
            (user, Some("reminders")),
            (user, None),
            (Actor::MIGRATE, Some("core-report-draft")),
            (Actor::PACKAGE_INSTALL, Some("core-report-draft")),
        ] {
            assert!(packaged_problem(&actor, name).is_none());
        }
    }

    /// R11a, R14: each packaged prompt is one a workspace could publish, asks for no temperature
    /// (some models refuse the member) and for enough output.
    #[test]
    fn packaged_prompts_set_no_temperature() {
        let text = include_str!("../../../metadata/system/records/llm-prompts.json");
        let package: Value = serde_json::from_str(text).unwrap();
        let prompts = package["records"].as_array().unwrap();
        assert_eq!(prompts.len(), 3);
        for prompt in prompts {
            let prompt = rec(prompt.clone());
            let name = prompt["name"].as_str().unwrap();
            assert!(name.starts_with(PACKAGED_PREFIX), "{name}");
            assert_eq!(prompt["parameters"], json!({"maxOutputTokens": 16_000}), "{name}");
            assert!(template_problems(&prompt).is_empty(), "{name}");
            assert!(publish_problems(&prompt).is_empty(), "{name}");
            assert!(size_problem(&prompt, 262_144).is_none(), "{name}");
            assert!(prompt["system"].as_str().unwrap().len() <= 20_000, "{name}");
        }
    }

    #[test]
    fn a_published_version_is_immutable() {
        let before = rec(json!({"status": "PUBLISHED", "user": "a"}));
        assert!(immutable_problems(&before, &rec(json!({"status": "RETIRED", "user": "a"}))).is_empty());
        assert_eq!(
            immutable_problems(&before, &rec(json!({"status": "PUBLISHED", "user": "b"})))[0].code(),
            IMMUTABLE
        );
        assert_eq!(
            immutable_problems(&before, &rec(json!({"status": "DRAFT", "user": "a"})))[0].code(),
            IMMUTABLE
        );
        assert!(
            immutable_problems(
                &rec(json!({"status": "DRAFT", "user": "a"})),
                &rec(json!({"status": "PUBLISHED", "user": "b"}))
            )
            .is_empty()
        );
    }

    #[test]
    fn publishing_needs_an_object_schema() {
        assert_eq!(publish_problems(&rec(json!({}))).len(), 1);
        assert!(publish_problems(&rec(json!({"outputSchema": {"type": "object"}}))).is_empty());
        assert!(!publish_problems(&rec(json!({"outputSchema": {"type": "string"}}))).is_empty());
    }

    #[test]
    fn model_numbers() {
        assert!(model_number_problems(&rec(json!({"defaults": {"temperature": 2}, "pricing": {"inputPerMillionTokens": "3", "outputPerMillionTokens": "15", "currency": "USD"}}))).is_empty());
        assert!(!model_number_problems(&rec(json!({"defaults": {"temperature": 3}}))).is_empty());
        assert!(
            !model_number_problems(&rec(
                json!({"pricing": {"inputPerMillionTokens": "x", "outputPerMillionTokens": "1", "currency": "usd"}})
            ))
            .is_empty()
        );
    }
}

/// `llm-model.changed` (kn-dev spec p10/12 R21): the model's name and how it changed, in the
/// write's own transaction. No attribute value, no credential name.
struct ModelAudit;

async fn model_changed(
    context: &HookContext<'_>,
    tx: &mut Tx<'_, '_>,
    record: &Record,
    change: &str,
) -> Result<kn_outbox::PendingReceipt, WriteError> {
    let id = record.get("id").and_then(Value::as_str).unwrap_or_default().to_owned();
    let name = record.get("name").and_then(Value::as_str).map(str::to_owned);
    let queue = crate::audit::queue(context)?;
    let event = crate::audit::builder(
        "llm-model.changed",
        context.actor,
        context.correlation_id,
        context.client,
    )
    .target(Some(kn_audit::Target::new("llm-model", id, name.clone())))
    .details(&json!({"model": name.unwrap_or_default(), "change": change}))
    .build()
    .map_err(crate::audit::refused)?;
    crate::audit::record(queue, tx, event).await
}

impl EffectHook for ModelAudit {
    fn after_write<'a>(
        &'a self,
        context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        previous: Option<&'a Record>,
        stored: &'a Record,
    ) -> BoxFuture<'a, Result<Vec<kn_outbox::PendingReceipt>, WriteError>> {
        async move {
            let change = match previous {
                None => "created",
                Some(previous) if MODEL_ATTRIBUTES.iter().any(|a| previous.get(*a) != stored.get(*a)) => "updated",
                Some(_) => return Ok(Vec::new()),
            };
            Ok(vec![model_changed(&context, tx, stored, change).await?])
        }
        .boxed()
    }
}

impl DeleteGuard for ModelAudit {
    fn check<'a>(
        &'a self,
        _context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        record: &'a Record,
        _confirmed: bool,
    ) -> BoxFuture<'a, Result<(), WriteError>> {
        async move {
            let (Some(tenant), Some(name)) = (tx.tenant(), text(record, "name")) else {
                return Ok(());
            };
            // Kn-dev spec p11/03 R15. `setting_value` holds the tenant's own values only.
            let named: bool = on_conn!(tx, |conn| {
                sqlx::query_scalar(
                    "SELECT EXISTS (SELECT 1 FROM setting_value WHERE tenant_id = $1 AND key = $2 AND value = $3)",
                )
                .bind(tenant.as_uuid())
                .bind(REPORTS_MODEL)
                .bind(json!(name))
                .fetch_one(conn)
                .await?
            });
            if !named {
                return Ok(());
            }
            Err(WriteError::Conflict {
                code: IN_USE,
                detail: "Reports use this model: choose another in `reports.ai.model` first".to_owned(),
                meta: Map::from_iter([("setting".to_owned(), json!(REPORTS_MODEL))]),
            })
        }
        .boxed()
    }

    fn reads(&self, _collection: &Collection) -> Vec<crate::hooks::StoredRead> {
        vec![StoredRead::new(Trigger::Delete, MODELS, "name")]
    }

    fn prepare<'a>(
        &'a self,
        context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        record: &'a Record,
    ) -> BoxFuture<'a, Result<Vec<kn_outbox::PendingReceipt>, WriteError>> {
        async move { Ok(vec![model_changed(&context, tx, record, "deleted").await?]) }.boxed()
    }
}
