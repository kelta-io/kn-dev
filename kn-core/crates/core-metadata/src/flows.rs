//! The rules of `flows` and `flow-tools` (spec p3/02): a flow is checked completely on save.
//!
//! The field checks answer `400` at their pointer, like every config type (spec p2/08): the
//! trigger's shape, `trigger.type` naming a `trigger-types` row (`reference`), `trigger.config`
//! against that type's `configSchema` (its constraint codes), `inputSchema` only when the type's
//! `inputSchemaAllowed` (`inputSchemaNotAllowed`), `layout` against `flow-layout.v1` (spec p3/13
//! C5, C10), the schemas, and, on activation,
//! the run-as user's email naming a user of the tenant (`reference`) and, on activation, an active
//! one when the trigger type needs it (`required`, `runAsInactive`, C7), and the declared
//! `signals` (spec p3/08 C7: names, members and payload schemas). Only when every field passes is
//! `definition` checked by core-flows against the tenant's tools, the declared signals, the
//! `flows.definition.*` limits and `flows.wait.max-seconds`: each problem one `422` error with
//! its `FLOW_*` code at its member (C3), and an active flow that names a tool no engine runs yet is
//! `422 FLOW_NOT_RUNNABLE`. A definition that passes has its literal message templates checked
//! (kn-dev spec p3/10 C7, C8, [`core_flows::templates`]) against the `message-templates` variants
//! of each key it names and the variant the tenant's default locale chooses.
//!
//! `flow-tools` rows of kind `core` and `port` come from packages; a tenant writes only subflow
//! tools (kind `flow`, C11), keyed `tenant.…`, naming a flow with an `inputSchema`. The reference
//! guards check that the named flow exists and refuse its delete while a tool names it. A row's
//! `owner` fits its kind (kn-dev spec p3/10 C2): `core` on a core tool, `module:<id>` on a port,
//! none on a subflow tool.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, LazyLock};

use core_catalogs::json_schema;
use core_flows::templates::{self, Template, Variant};
use core_flows::{Context, Limits, Problem, Tool};
use core_model::Collection;
use futures::FutureExt as _;
use futures::future::BoxFuture;
use kn_settings::Settings;
use serde_json::{Value, json};

use crate::actor::Actor;
use crate::error::{FieldError, WriteError};
use crate::hooks::{DeleteGuard, HookContext, HooksBuilder, StoredRead, Trigger, ValidatorHook};
use crate::message_templates;
use crate::store::{self, Record, Tx};

/// The flows collection.
pub const FLOWS: &str = "flows";
/// The tools catalog.
pub const FLOW_TOOLS: &str = "flow-tools";
/// The trigger types catalog.
pub const TRIGGER_TYPES: &str = "trigger-types";

/// The hook name of the `flows` rules in the binding snapshot.
pub const NAME: &str = "flow-rules";
/// The hook name of the `flow-tools` rules in the binding snapshot.
pub const TOOL_NAME: &str = "flow-tool-rules";

/// An active flow's run-as user is not an `ACTIVE` user of the tenant (C7).
pub const RUN_AS_INACTIVE: &str = "runAsInactive";
/// A tenant tool key outside `tenant.` (C11).
pub const TOOL_KEY_RESERVED: &str = "toolKeyReserved";
/// A subflow tool that sets its own schemas (C11).
pub const TOOL_SCHEMA_FROM_FLOW: &str = "toolSchemaFromFlow";
/// A subflow tool's flow without an `inputSchema`, or a flow write that removes it (C11, C13).
pub const FLOW_INPUT_SCHEMA_MISSING: &str = "flowInputSchemaMissing";

/// A flow that sets `inputSchema` while its trigger type supplies the input (spec p3/13 C10, D6).
pub const INPUT_SCHEMA_NOT_ALLOWED: &str = "inputSchemaNotAllowed";
/// A trigger config names a catalog row that is not `triggerable`, or a platform entry (spec
/// p3/09 C3).
pub const EVENT_NOT_TRIGGERABLE: &str = "eventNotTriggerable";

/// The annotation of a trigger config member that names a catalog row (spec p2/08).
const REF: &str = "x-kn-ref";

/// A tool `owner` that does not fit its `kind` (kn-dev spec p3/10 C2).
pub const TOOL_OWNER_INVALID: &str = "toolOwnerInvalid";
/// The `owner` of a `core` tool.
pub const CORE_OWNER: &str = "core";
/// The prefix of a port tool's `owner`, `module:<id>`: the module whose flow tool port runs it.
pub const MODULE_OWNER_PREFIX: &str = "module:";

/// The prefix of every tenant-created tool key.
pub const TENANT_TOOL_PREFIX: &str = "tenant.";

/// The kind of a tenant subflow tool.
const SUBFLOW: &str = "flow";
/// A subflow tool's attribute naming its flow.
const FLOW: &str = "flow";

static TRIGGER_SCHEMA: LazyLock<Value> = LazyLock::new(|| {
    core_model::protocol::schema(&format!(
        "{}flows/flow-trigger.v1.schema.json",
        core_model::protocol::PROTOCOL_BASE
    ))
    .map(|schema| schema.document.clone())
    .unwrap_or(Value::Bool(true))
});

static LAYOUT_SCHEMA: LazyLock<Value> = LazyLock::new(|| {
    core_model::protocol::schema(&format!(
        "{}flows/flow-layout.v1.schema.json",
        core_model::protocol::PROTOCOL_BASE
    ))
    .map(|schema| schema.document.clone())
    .unwrap_or(Value::Bool(true))
});

/// The profiles of every assignment `user` holds, at any node and in any status (kn-dev spec p9/06
/// R15: `runAs` may act through any of them, so its writer must cover each).
///
/// # Errors
/// A database error.
pub async fn assignment_profiles(tx: &mut Tx<'_, '_>, user: uuid::Uuid) -> Result<Vec<uuid::Uuid>, WriteError> {
    const SQL: &str =
        "SELECT DISTINCT profile_id FROM org_assignment WHERE tenant_id = $1 AND user_id = $2 ORDER BY profile_id";
    let tenant = tenant_of(tx)?.as_uuid();
    let query = sqlx::query_scalar::<_, uuid::Uuid>(SQL).bind(tenant).bind(user);
    let found = match tx {
        Tx::Tenant(t) => query.fetch_all(t.conn()).await,
        Tx::PlatformFor(t, _) | Tx::Platform(t) => query.fetch_all(t.conn()).await,
    };
    found.map_err(|e| WriteError::Internal(format!("runAs assignment profiles: {e}")))
}

/// The profile of assignment `id` (kn-dev spec p9/06 R5: a retry is compared with the profile of
/// the run's stored assignment). `None` when it no longer exists.
///
/// # Errors
/// A database error.
pub async fn assignment_profile(tx: &mut Tx<'_, '_>, id: uuid::Uuid) -> Result<Option<uuid::Uuid>, WriteError> {
    const SQL: &str = "SELECT profile_id FROM org_assignment WHERE tenant_id = $1 AND id = $2";
    let tenant = tenant_of(tx)?.as_uuid();
    let query = sqlx::query_scalar::<_, uuid::Uuid>(SQL).bind(tenant).bind(id);
    let found = match tx {
        Tx::Tenant(t) => query.fetch_optional(t.conn()).await,
        Tx::PlatformFor(t, _) | Tx::Platform(t) => query.fetch_optional(t.conn()).await,
    };
    found.map_err(|e| WriteError::Internal(format!("run assignment profile: {e}")))
}

/// Whether `email` names an active user with a live assignment at the tenant's root (kn-dev spec
/// p9/06 R16, R21): an `ACTIVE` assignment at the root node (whose id is the tenant's), an `ACTIVE`
/// user, and no access cutoff in the past.
///
/// # Errors
/// A database error.
pub async fn has_root_assignment(tx: &mut Tx<'_, '_>, email: &str) -> Result<bool, WriteError> {
    const SQL: &str = "SELECT EXISTS (SELECT 1 FROM org_assignment a \
           JOIN platform_user u ON u.tenant_id = a.tenant_id AND u.id = a.user_id \
           JOIN org_node n ON n.tenant_id = a.tenant_id AND n.id = a.org_node_id \
           WHERE a.tenant_id = $1 AND a.org_node_id = $1 AND lower(u.email) = lower($2) \
             AND a.status = 'ACTIVE' AND u.status = 'ACTIVE' AND n.status <> 'SUSPENDED' \
             AND (a.access_cutoff_at IS NULL OR a.access_cutoff_at > now()))";
    let tenant = tenant_of(tx)?.as_uuid();
    let query = sqlx::query_scalar::<_, bool>(SQL).bind(tenant).bind(email);
    let found = match tx {
        Tx::Tenant(t) => query.fetch_one(t.conn()).await,
        Tx::PlatformFor(t, _) | Tx::Platform(t) => query.fetch_one(t.conn()).await,
    };
    found.map_err(|e| WriteError::Internal(format!("runAs root assignment: {e}")))
}

/// Kn-dev spec p9/06 R16: `runAt: root` is for a record, event or schedule flow, and needs a
/// `runAs` with a live root assignment.
async fn run_at_problems(tx: &mut Tx<'_, '_>, trigger: &Value, after: &Record) -> Result<Vec<FieldError>, WriteError> {
    if text(after, "runAt") != Some("root") {
        return Ok(Vec::new());
    }
    let kind = trigger.get("type").and_then(Value::as_str);
    if matches!(kind, None | Some("manual" | "webhook")) {
        return Ok(vec![FieldError::new(
            "runAt",
            NOT_APPLICABLE,
            "A launch runs at the caller's binding and a webhook run at the root: runAt is for a record, event or schedule flow",
        )]);
    }
    Ok(match text(after, "runAs") {
        None => vec![FieldError::new(
            "runAs",
            RUN_AS_REQUIRED,
            "A flow that runs at the root acts as its run-as user",
        )],
        Some(email) if !has_root_assignment(tx, email).await? => vec![FieldError::new(
            "runAs",
            RUN_AS_NOT_AT_ROOT,
            "The run-as user holds no live assignment at the root",
        )],
        Some(_) => Vec::new(),
    })
}

/// `runAt` on a trigger that does not take it (kn-dev spec p9/06 R16).
pub const NOT_APPLICABLE: &str = "notApplicable";
/// A root run without `runAs` (R16).
pub const RUN_AS_REQUIRED: &str = "runAsRequired";
/// A `runAs` without a live root assignment where a root run needs one (R16, R21).
pub const RUN_AS_NOT_AT_ROOT: &str = "runAsNotAtRoot";

fn text<'a>(row: &'a Record, field: &str) -> Option<&'a str> {
    row.get(field).and_then(Value::as_str).filter(|value| !value.is_empty())
}

fn present(row: &Record, field: &str) -> bool {
    row.get(field).is_some_and(|value| !value.is_null())
}

/// The live regex backtrack limit (spec p1/03 Q16), read through the patterned key field.
fn backtrack_limit(collection: &Collection, field: &str) -> usize {
    collection
        .field(field)
        .map_or(core_model::registry::DEFAULT_REGEX_BACKTRACK_LIMIT, |field| {
            field.backtrack_limit()
        })
}

/// C10, D6 (spec p3/13): a flow sets `inputSchema` only when its trigger type's
/// `inputSchemaAllowed` is true; a type that supplies `$.input` itself (record, event) refuses it.
fn input_schema_not_allowed(trigger_type: Option<&Record>, after: &Record) -> Option<FieldError> {
    let allowed = trigger_type?.get("inputSchemaAllowed").and_then(Value::as_bool) == Some(true);
    (!allowed && present(after, "inputSchema")).then(|| {
        FieldError::new(
            "inputSchema",
            INPUT_SCHEMA_NOT_ALLOWED,
            "A flow of this trigger type takes its input from the trigger, so it has no input schema",
        )
    })
}

fn tenant_of(tx: &Tx<'_, '_>) -> Result<kn_db::TenantId, WriteError> {
    tx.tenant()
        .ok_or_else(|| WriteError::Internal("a flow write needs a tenant".into()))
}

fn collection<'r>(context: &HookContext<'r>, name: &str) -> Result<&'r Collection, WriteError> {
    context
        .registry
        .get(name)
        .ok_or_else(|| WriteError::Internal(format!("the registry has no {name}")))
}

/// The one row of `collection` whose natural key `field` is `key`.
async fn by_key(
    tx: &mut Tx<'_, '_>,
    collection: &Collection,
    field: &str,
    key: &str,
) -> Result<Option<Record>, WriteError> {
    Ok(store::find_by(tx, collection, field, &json!(key))
        .await?
        .into_iter()
        .next())
}

/// `value` against `schema`: each violation at `field` plus its path, with its constraint code.
fn violations(field: &str, schema: &Value, value: &Value, backtrack_limit: usize) -> Vec<FieldError> {
    json_schema::validate(schema, value, backtrack_limit)
        .into_iter()
        .map(|violation| FieldError::new(&format!("{field}{}", violation.path), violation.code, violation.message))
        .collect()
}

/// A JSON Schema attribute that is not a schema of spec p1/04's subset: one `format` error each.
fn schema_problems(row: &Record, field: &str, backtrack_limit: usize) -> Vec<FieldError> {
    match row.get(field) {
        Some(schema) if !schema.is_null() => json_schema::check_schema(schema, backtrack_limit)
            .into_iter()
            .map(|problem| FieldError::new(field, "format", problem))
            .collect(),
        _ => Vec::new(),
    }
}

/// The most signals a flow declares (kn-protocol `flow-signals.v1`).
const MAX_SIGNALS: usize = 50;

/// `signals` (spec p3/08 C7): an object of signal names, each `{description?, payloadSchema?}`
/// with a payload schema of spec p1/04's subset. Answers the problems and the declared names.
fn signal_problems(row: &Record, backtrack_limit: usize) -> (Vec<FieldError>, BTreeSet<String>) {
    let mut errors = Vec::new();
    let mut names = BTreeSet::new();
    let signals = match row.get("signals") {
        None | Some(Value::Null) => return (errors, names),
        Some(Value::Object(signals)) => signals,
        Some(_) => {
            errors.push(FieldError::new(
                "signals",
                "type",
                "signals is an object of signal names",
            ));
            return (errors, names);
        }
    };
    if signals.len() > MAX_SIGNALS {
        errors.push(FieldError::new(
            "signals",
            "maxItems",
            format!("A flow declares at most {MAX_SIGNALS} signals"),
        ));
    }
    for (name, declaration) in signals {
        let at = format!("signals/{}", name.replace('~', "~0").replace('/', "~1"));
        if !core_flows::is_signal_name(name) {
            errors.push(FieldError::new(
                &at,
                "pattern",
                "A signal name is a lower-case letter, then letters, digits or -",
            ));
            continue;
        }
        names.insert(name.clone());
        let Some(declaration) = declaration.as_object() else {
            errors.push(FieldError::new(&at, "type", "A signal declaration is an object"));
            continue;
        };
        for (member, value) in declaration {
            match member.as_str() {
                "description" => match value.as_str() {
                    Some(text) if text.chars().count() <= 1000 => {}
                    Some(_) => errors.push(FieldError::new(
                        &format!("{at}/description"),
                        "maxLength",
                        "A description is at most 1000 characters",
                    )),
                    None => errors.push(FieldError::new(
                        &format!("{at}/description"),
                        "type",
                        "A description is a string",
                    )),
                },
                "payloadSchema" => errors.extend(
                    json_schema::check_schema(value, backtrack_limit)
                        .into_iter()
                        .map(|problem| FieldError::new(&format!("{at}/payloadSchema"), "format", problem)),
                ),
                other => errors.push(FieldError::new(
                    &format!("{at}/{}", other.replace('~', "~0").replace('/', "~1")),
                    "additionalProperties",
                    format!("'{other}' is not a member of a signal declaration"),
                )),
            }
        }
    }
    (errors, names)
}

/// `definition`'s problems as the write's refusal, each at its member.
fn refusal(problems: Vec<Problem>) -> WriteError {
    WriteError::View {
        status: 422,
        errors: problems
            .into_iter()
            .map(|problem| FieldError {
                field: Some(format!("definition{}", problem.pointer)),
                code: Some(problem.code.to_owned()),
                message: problem.message,
                meta: problem.meta,
            })
            .collect(),
    }
}

/// The rows a trigger config's top-level members name through `x-kn-ref` (spec p3/09 C3): a row
/// that carries `triggerable` must be triggerable and not a platform entry, else
/// `eventNotTriggerable`, at the member. A value that names no row is the reference guard's
/// `reference`: the config takes its references from the type's `configSchema` through
/// `x-kn-schema-from` (kn-dev spec p3/07 C2).
async fn referenced(
    context: &HookContext<'_>,
    tx: &mut Tx<'_, '_>,
    schema: &Value,
    config: &Value,
) -> Result<Vec<FieldError>, WriteError> {
    let mut errors = Vec::new();
    let Some(members) = schema.get("properties").and_then(Value::as_object) else {
        return Ok(errors);
    };
    for (member, member_schema) in members {
        let (Some(target), Some(value)) = (member_schema.get(REF), config.get(member).and_then(Value::as_str)) else {
            continue;
        };
        let (Some(name), Some(by)) = (
            target.get("type").and_then(Value::as_str),
            target.get("by").and_then(Value::as_str),
        ) else {
            continue;
        };
        let field = format!("trigger/config/{member}");
        // Only a catalog whose rows say whether they start flows; the guards test the rest.
        let Some(catalog) = context
            .registry
            .get(name)
            .filter(|c| c.field("triggerable").is_some() && c.field(by).is_some())
        else {
            continue;
        };
        match by_key(tx, catalog, by, value).await? {
            None => {}
            Some(row)
                if row.get("triggerable").is_some()
                    && (row.get("triggerable").and_then(Value::as_bool) != Some(true)
                        || text(&row, "scope") == Some("platform")) =>
            {
                errors.push(FieldError::new(
                    &field,
                    EVENT_NOT_TRIGGERABLE,
                    format!("{name} '{value}' does not start flows"),
                ));
            }
            Some(_) => {}
        }
    }
    Ok(errors)
}

/// The normalize hook that sorts a `manual` trigger's `launchers.profiles` (kn-dev spec p8/19 R3).
pub const LAUNCHERS_SORTED: &str = "launchers-sorted";

/// Kn-dev spec p8/19 R3: `launchers.profiles` is a set, stored sorted.
#[derive(Debug)]
struct LaunchersSorted;

impl crate::hooks::NormalizeHook for LaunchersSorted {
    fn normalize<'a>(
        &'a self,
        _context: HookContext<'a>,
        _before: Option<&'a Record>,
        body: &'a mut Record,
    ) -> Result<(), WriteError> {
        crate::record_triggers::sort_launchers(body);
        Ok(())
    }

    fn reads(&self, _collection: &Collection) -> Vec<StoredRead> {
        // It rewrites the value sent and reads nothing stored.
        Vec::new()
    }
}

/// The rules of `flows`, bound before the reference guards.
pub struct Rules(Settings);

impl std::fmt::Debug for Rules {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Rules").finish_non_exhaustive()
    }
}

impl Rules {
    /// Binds the rules on `flows` and `flow-tools`.
    pub fn bind(builder: HooksBuilder, settings: &Settings) -> HooksBuilder {
        let tools = Arc::new(ToolRules);
        builder
            .normalize(FLOWS, LAUNCHERS_SORTED, Arc::new(LaunchersSorted))
            .validator(FLOWS, NAME, Arc::new(Self(settings.clone())))
            .validator(FLOW_TOOLS, TOOL_NAME, tools.clone())
            .delete_guard(FLOW_TOOLS, TOOL_NAME, tools)
    }

    /// `apis.call.max-timeout-seconds` in the tenant's context (kn-dev spec p6/10 C8).
    async fn api_max_timeout(&self, tx: &Tx<'_, '_>) -> Result<u64, WriteError> {
        let view = self
            .0
            .tenant(tenant_of(tx)?)
            .await
            .map_err(|e| WriteError::Internal(e.to_string()))?;
        Ok(view.u64_or(crate::apis::MAX_TIMEOUT, crate::apis::DEFAULT_MAX_TIMEOUT))
    }

    /// The `flows.definition.*` limits in the tenant's context (C12).
    async fn limits(&self, tx: &Tx<'_, '_>) -> Result<Limits, WriteError> {
        let view = self
            .0
            .tenant(tenant_of(tx)?)
            .await
            .map_err(|e| WriteError::Internal(e.to_string()))?;
        let seeded = Limits::default();
        Ok(Limits {
            max_states: view.u64_or(core_flows::MAX_STATES, seeded.max_states),
            max_bytes: view.u64_or(core_flows::MAX_BYTES, seeded.max_bytes),
            max_depth: view.u64_or(core_flows::MAX_DEPTH, seeded.max_depth),
            max_retry: view.u64_or(core_flows::MAX_RETRY, seeded.max_retry),
            max_wait_seconds: view.u64_or(core_flows::MAX_WAIT_SECONDS, seeded.max_wait_seconds),
        })
    }

    /// The field checks; the trigger type row when `trigger.type` names one, and the declared
    /// signal names.
    async fn fields(
        &self,
        context: &HookContext<'_>,
        tx: &mut Tx<'_, '_>,
        before: Option<&Record>,
        after: &Record,
    ) -> Result<(Vec<FieldError>, Option<Record>, BTreeSet<String>), WriteError> {
        let limit = backtrack_limit(context.collection, "name");
        let mut errors = Vec::new();
        let trigger = after.get("trigger").cloned().unwrap_or(Value::Null);
        let shape = violations("trigger", &TRIGGER_SCHEMA, &trigger, limit);
        let mut trigger_type = None;
        if shape.is_empty()
            && let Some(key) = trigger.get("type").and_then(Value::as_str)
        {
            trigger_type = by_key(tx, collection(context, TRIGGER_TYPES)?, "key", key).await?;
            match &trigger_type {
                None => errors.push(FieldError::new(
                    "trigger/type",
                    crate::guards::references::REFERENCE,
                    format!("{TRIGGER_TYPES} '{key}' does not exist"),
                )),
                Some(row) => {
                    let config = trigger.get("config").cloned().unwrap_or_else(|| json!({}));
                    let schema = row.get("configSchema").cloned().unwrap_or(Value::Bool(true));
                    let config_errors = violations("trigger/config", &schema, &config, limit);
                    if config_errors.is_empty() {
                        errors.extend(referenced(context, tx, &schema, &config).await?);
                        // Kn-dev spec p3/07 C2.
                        if let Some(record) = crate::record_triggers::RecordTrigger::of(&trigger) {
                            errors.extend(crate::record_triggers::checks(context, tx, &self.0, &record).await?);
                        }
                        // Kn-dev spec p3/12 C8.
                        errors.extend(crate::record_triggers::manual_checks(context, tx, &trigger).await?);
                    }
                    errors.extend(config_errors);
                }
            }
        }
        errors.extend(shape);
        errors.extend(input_schema_not_allowed(trigger_type.as_ref(), after));
        // Spec p3/13 C5: the designer's positions are kn-protocol flow-layout.v1.
        if let Some(layout) = after.get("layout").filter(|layout| !layout.is_null()) {
            errors.extend(violations("layout", &LAYOUT_SCHEMA, layout, limit));
        }
        errors.extend(schema_problems(after, "inputSchema", limit));
        errors.extend(schema_problems(after, "outputSchema", limit));
        let (signal_errors, signals) = signal_problems(after, limit);
        errors.extend(signal_errors);
        // C11, C13: a subflow tool's parameters are its flow's input schema.
        if let (Some(before), false) = (before, present(after, "inputSchema"))
            && present(before, "inputSchema")
            && let Some(name) = text(after, "name")
            && !store::find_by(tx, collection(context, FLOW_TOOLS)?, FLOW, &json!(name))
                .await?
                .is_empty()
        {
            errors.push(FieldError::new(
                "inputSchema",
                FLOW_INPUT_SCHEMA_MISSING,
                "A subflow tool names this flow, so it needs an input schema",
            ));
        }
        // C7: `runAs` names a user of the tenant by email, and activation needs an active one
        // when the trigger type asks for it.
        let active = after.get("active").and_then(Value::as_bool) == Some(true);
        let requires = trigger_type
            .as_ref()
            .and_then(|row| row.get("requiresRunAs"))
            .and_then(Value::as_bool)
            == Some(true);
        match text(after, "runAs") {
            None if active && requires => errors.push(FieldError::new(
                "runAs",
                "required",
                "An active flow of this trigger type needs a run-as user",
            )),
            None => {}
            Some(email) => {
                let users = collection(context, "users")?;
                let user = store::find_by(tx, users, "email", &Value::String(email.to_owned()))
                    .await?
                    .into_iter()
                    .next();
                match user {
                    None => errors.push(FieldError::new(
                        "runAs",
                        crate::guards::references::REFERENCE,
                        "The run-as user is not a user of the tenant",
                    )),
                    Some(user) if active && requires && text(&user, "status") != Some("ACTIVE") => {
                        errors.push(FieldError::new(
                            "runAs",
                            RUN_AS_INACTIVE,
                            "The run-as user is not an active user of the tenant",
                        ));
                    }
                    Some(_) => {}
                }
            }
        }
        errors.extend(run_at_problems(tx, &trigger, after).await?);
        Ok((errors, trigger_type, signals))
    }

    /// Kn-dev spec p10/12 R9: a literal prompt of an `llm.complete` task names a version that
    /// exists and is not retired, read in the save's transaction. The selected version can
    /// require the task to name a review (p10/12 R28).
    async fn prompts(
        context: &HookContext<'_>,
        tx: &mut Tx<'_, '_>,
        definition: &Value,
    ) -> Result<Vec<Problem>, WriteError> {
        const PROCESSES: &str = "approval-processes";
        if let Some(processes) = context.registry.get(PROCESSES) {
            for (pointer, process) in crate::llm::literal_reviews(definition) {
                let may_read = !matches!(context.actor, Actor::User { .. })
                    || context
                        .admissions
                        .is_some_and(|admission| admission.can_read_fields(PROCESSES, &["name", "collection"]));
                let valid = may_read
                    && store::find_by(tx, processes, "name", &json!(process))
                        .await?
                        .iter()
                        .any(|row| text(row, "collection") == Some("llm-calls"));
                if !valid {
                    return Err(WriteError::field(FieldError::new(
                        &format!("definition{pointer}"),
                        crate::guards::references::REFERENCE,
                        "The review process must name llm-calls",
                    )));
                }
            }
        }
        let literal = crate::llm::literal_prompts(definition);
        let Some(catalog) = context.registry.get(crate::llm::PROMPTS) else {
            return Ok(Vec::new());
        };
        let mut problems = Vec::new();
        for prompt in literal {
            let rows = store::find_by(tx, catalog, "name", &json!(prompt.name)).await?;
            let usable = rows
                .iter()
                .filter(|row| {
                    text(row, "status") != Some("RETIRED")
                        && prompt.version.map_or_else(
                            || text(row, "status") == Some("PUBLISHED"),
                            |version| row.get("version").and_then(Value::as_i64) == Some(version),
                        )
                })
                .max_by_key(|row| row.get("version").and_then(Value::as_i64));
            if let Some(row) = usable {
                if !prompt.has_review && row.get("reviewRequired").and_then(Value::as_bool) == Some(true) {
                    problems.push(Problem {
                        code: core_flows::FLOW_DEFINITION_INVALID,
                        pointer: prompt.pointer,
                        message: format!("Prompt '{}' requires human review", prompt.name),
                        meta: [("reason".to_owned(), json!("reviewRequired"))].into_iter().collect(),
                    });
                }
            } else {
                problems.push(Problem {
                    code: "promptUnknown",
                    pointer: prompt.pointer,
                    message: format!("No usable prompt version '{}' exists", prompt.name),
                    meta: serde_json::Map::new(),
                });
            }
        }
        Ok(problems)
    }

    /// Kn-dev spec p3/10 C7, C8: the problems of `definition`'s literal templates, read in the
    /// save's transaction. A tenant without `message-templates` has no template to check.
    async fn templates(
        &self,
        context: &HookContext<'_>,
        tx: &mut Tx<'_, '_>,
        definition: &Value,
        tools: &BTreeMap<String, Tool>,
    ) -> Result<Vec<Problem>, WriteError> {
        let keys = templates::literal_keys(definition, tools);
        let Some(catalog) = context.registry.get(message_templates::COLLECTION) else {
            return Ok(Vec::new());
        };
        if keys.is_empty() {
            return Ok(Vec::new());
        }
        let mut found = BTreeMap::new();
        for key in keys {
            let variants: Vec<Variant> = store::find_by(tx, catalog, "key", &json!(key))
                .await?
                .iter()
                .map(|row| Variant {
                    locale: text(row, "locale").unwrap_or_default().to_owned(),
                    variables: row.get("variables").filter(|schema| !schema.is_null()).cloned(),
                })
                .collect();
            let secret = variants
                .iter()
                .any(|variant| variant.variables.as_ref().is_some_and(message_templates::secret));
            found.insert(key, Template { variants, secret });
        }
        let view = self
            .0
            .tenant(tenant_of(tx)?)
            .await
            .map_err(|e| WriteError::Internal(e.to_string()))?;
        let order = templates::lookup_order(
            &view.get_or(message_templates::TENANT_LOCALE, String::new()),
            &view.get_or(message_templates::MODULE_LOCALE, String::new()),
        );
        Ok(templates::problems(definition, tools, &found, &order))
    }

    /// The tools `definition` names that exist, a subflow tool with its flow's input schema.
    async fn tools(
        context: &HookContext<'_>,
        tx: &mut Tx<'_, '_>,
        definition: &Value,
        api_max_timeout: u64,
    ) -> Result<BTreeMap<String, Tool>, WriteError> {
        let catalog = collection(context, FLOW_TOOLS)?;
        let flows = collection(context, FLOWS)?;
        let mut tools = BTreeMap::new();
        for key in core_flows::tool_keys(definition) {
            let Some(row) = by_key(tx, catalog, "key", &key).await? else {
                continue;
            };
            let kind = text(&row, "kind").unwrap_or_default().to_owned();
            let input_schema = if kind == SUBFLOW {
                match text(&row, FLOW) {
                    Some(name) => by_key(tx, flows, "name", name)
                        .await?
                        .and_then(|flow| flow.get("inputSchema").cloned()),
                    None => None,
                }
            } else {
                row.get("inputSchema").cloned()
            }
            .filter(|schema| !schema.is_null());
            let trigger_types = row
                .get("triggerTypes")
                .and_then(Value::as_array)
                .map(|keys| keys.iter().filter_map(Value::as_str).map(str::to_owned).collect())
                .unwrap_or_default();
            tools.insert(
                key,
                Tool {
                    kind,
                    input_schema,
                    trigger_types,
                    max_timeout_seconds: tool_max_timeout(&row, api_max_timeout),
                },
            );
        }
        Ok(tools)
    }
}

/// The largest task `timeoutSeconds` the tool `row` allows: its `maxTimeoutSeconds`, or for an
/// `api-operation` row, whose `maxTimeoutSeconds` is empty, `apis.call.max-timeout-seconds`
/// (`api_max`; kn-dev spec p6/10 C8, amending spec p3/02 C3).
pub fn tool_max_timeout(row: &Record, api_max: u64) -> Option<u64> {
    if text(row, "kind") == Some(crate::apis::TOOL_KIND) {
        Some(api_max)
    } else {
        row.get("maxTimeoutSeconds").and_then(Value::as_u64)
    }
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
            let (errors, trigger_type, signals) = self.fields(&context, tx, before, after).await?;
            if !errors.is_empty() {
                return Ok(errors);
            }
            let null = Value::Null;
            let definition = after.get("definition").unwrap_or(&null);
            let mut flow = Context::new(trigger_type.as_ref().and_then(|row| text(row, "key")));
            flow.limits = self.limits(tx).await?;
            flow.signals = signals;
            let api_max = self.api_max_timeout(tx).await?;
            flow.tools = Self::tools(&context, tx, definition, api_max).await?;
            let mut problems = core_flows::validate(definition, &flow);
            if problems.is_empty() {
                problems = self.templates(&context, tx, definition, &flow.tools).await?;
            }
            if problems.is_empty() {
                problems = Self::prompts(&context, tx, definition).await?;
            }
            if problems.is_empty() && after.get("active").and_then(Value::as_bool) == Some(true) {
                problems = core_flows::not_runnable(definition, &flow);
            }
            if problems.is_empty() {
                Ok(Vec::new())
            } else {
                Err(refusal(problems))
            }
        }
        .boxed()
    }

    fn reads(&self, _collection: &Collection) -> Vec<StoredRead> {
        // `after` holds the stored row on an update that does not send every field; a save reads
        // its trigger type, the tools it names, their flows, the run-as user and the subflow
        // tools that name it.
        [Trigger::AnyCreate, Trigger::AnyUpdate]
            .iter()
            .flat_map(|trigger| {
                let mut reads = StoredRead::each(
                    trigger,
                    FLOWS,
                    &[
                        "name",
                        "active",
                        "trigger",
                        "inputSchema",
                        "outputSchema",
                        "signals",
                        "definition",
                        "runAs",
                        "layout",
                    ],
                );
                reads.extend(StoredRead::each(
                    trigger,
                    TRIGGER_TYPES,
                    &["key", "configSchema", "requiresRunAs", "inputSchemaAllowed"],
                ));
                // A trigger config's `x-kn-ref` rows (spec p3/09 C3): Phase 3's is `event-types`.
                reads.extend(StoredRead::each(
                    trigger,
                    "event-types",
                    &["name", "triggerable", "scope"],
                ));
                // A record trigger's collection, its flow access and its fields (spec p3/07 C2).
                reads.extend(StoredRead::each(trigger, "collections", &["name", "flowAccess"]));
                reads.extend(StoredRead::each(
                    trigger,
                    "fields",
                    &["collectionId", "name", "fieldType", "encrypted", "formula"],
                ));
                reads.extend(StoredRead::each(
                    trigger,
                    FLOW_TOOLS,
                    &[
                        "key",
                        "kind",
                        "inputSchema",
                        "triggerTypes",
                        "maxTimeoutSeconds",
                        "flow",
                    ],
                ));
                reads.extend(StoredRead::each(trigger, "users", &["email", "status"]));
                reads.extend(StoredRead::each(
                    trigger,
                    message_templates::COLLECTION,
                    &["key", "locale", "variables"],
                ));
                reads.extend(StoredRead::each(
                    trigger,
                    crate::llm::PROMPTS,
                    &["name", "version", "status", "reviewRequired"],
                ));
                reads
            })
            .collect()
    }
}

/// The rules of `flow-tools`: packages write `core` and `port` tools, a tenant its subflow tools.
#[derive(Debug, Default)]
pub struct ToolRules;

/// Whether `actor` may write a tool of `kind`: a package writer any but a derived one, everyone
/// else subflow tools.
fn may_write(context: &HookContext<'_>, kind: Option<&str>) -> bool {
    !is_derived(kind) && (matches!(context.actor, crate::actor::Actor::Platform(_)) || kind == Some(SUBFLOW))
}

/// Whether `kind` is a derived row's: an `api-operation` (spec p6/10 C3) or a `connector-operation`
/// (spec p10/16 R25).
pub fn is_derived(kind: Option<&str>) -> bool {
    matches!(kind, Some(crate::apis::TOOL_KIND | crate::connectors::TOOL_KIND))
}

/// Kn-dev spec p6/10 C3: a derived `api-operation` row changes only through its `apis` item's
/// write (`API_TOOLS`), and goes with the item's delete (its cascade runs as `DEFINITIONS`). Every
/// other writer, every apply included, is `403 derivedRow`.
fn derived_problem(context: &HookContext<'_>, kind: Option<&str>, delete: bool) -> Option<WriteError> {
    use crate::actor::{Actor, PlatformWriter};
    if !is_derived(kind) {
        return None;
    }
    let deriving = *context.actor == Actor::Platform(PlatformWriter::API_TOOLS);
    let cascading = delete && *context.actor == crate::definitions::DEFINITIONS;
    (!deriving && !cascading).then(|| WriteError::Refused {
        code: crate::apis::DERIVED_ROW,
        detail: "An api tool is derived from its API's operation; change the API instead".to_owned(),
    })
}

/// C2: `owner` against `kind`: `core` on a core tool, `module:<id>` on a port and on a module
/// action (kn-dev spec p4/04 C1), none on a subflow tool. A reserved kind is not checked: no engine
/// runs it.
fn owner_problem(kind: Option<&str>, owner: Option<&str>) -> Option<FieldError> {
    let (fits, rule) = match kind {
        Some("core") => (owner == Some(CORE_OWNER), "A core tool's owner is core"),
        Some("port") => (
            owner
                .and_then(|owner| owner.strip_prefix(MODULE_OWNER_PREFIX))
                .is_some_and(|module| !module.is_empty()),
            "A port tool's owner is module:<id>, the module that runs it",
        ),
        Some(SUBFLOW) => (owner.is_none(), "A subflow tool has no owner"),
        // Kn-dev spec p6/10 C3: core runs every api tool.
        Some(crate::apis::TOOL_KIND | crate::connectors::TOOL_KIND) => {
            (owner == Some(CORE_OWNER), "A derived tool's owner is core")
        }
        // Kn-dev spec p4/04 C1: a module action's row is owned by its module.
        Some("module") => (
            owner
                .and_then(|owner| owner.strip_prefix(MODULE_OWNER_PREFIX))
                .is_some_and(|module| !module.is_empty()),
            "A module tool's owner is module:<id>, the module whose action it is",
        ),
        _ => (true, ""),
    };
    (!fits).then(|| FieldError::new("owner", TOOL_OWNER_INVALID, rule))
}

/// Kn-dev spec p6/10 C3: `api.` keys are the derived rows'; no package or tenant row takes one
/// (`toolKeyReserved`), so no key collides.
pub fn derived_key_problem(kind: Option<&str>, creating: bool, key: &str) -> Option<FieldError> {
    let api = kind != Some(crate::apis::TOOL_KIND) && key.starts_with(crate::apis::TOOL_PREFIX);
    let connector = kind != Some(crate::connectors::TOOL_KIND) && key.starts_with(crate::connectors::TOOL_PREFIX);
    (creating && (api || connector)).then(|| {
        FieldError::new(
            "key",
            TOOL_KEY_RESERVED,
            format!(
                "Tool keys starting '{}' or '{}' are derived from APIs and connectors",
                crate::apis::TOOL_PREFIX,
                crate::connectors::TOOL_PREFIX
            ),
        )
    })
}

fn packaged_only() -> WriteError {
    WriteError::Forbidden("Only packages write core, port and module tools".to_owned())
}

impl ValidatorHook for ToolRules {
    fn validate<'a>(
        &'a self,
        context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        before: Option<&'a Record>,
        after: &'a Record,
    ) -> BoxFuture<'a, Result<Vec<FieldError>, WriteError>> {
        async move {
            let kind = text(after, "kind");
            let stored = before.and_then(|row| text(row, "kind"));
            if let Some(refused) =
                derived_problem(&context, kind, false).or_else(|| derived_problem(&context, stored, false))
            {
                return Err(refused);
            }
            let derived = is_derived(kind);
            if !derived
                && (!may_write(&context, kind) || before.is_some_and(|row| !may_write(&context, text(row, "kind"))))
            {
                return Err(packaged_only());
            }
            let limit = backtrack_limit(context.collection, "key");
            let mut errors: Vec<FieldError> = owner_problem(kind, text(after, "owner")).into_iter().collect();
            let key = text(after, "key").unwrap_or_default();
            errors.extend(derived_key_problem(kind, before.is_none(), key));
            let connector_row = kind == Some(crate::connectors::TOOL_KIND);
            for field in [
                crate::apis::TOOL_API,
                crate::connectors::TOOL_CONNECTOR,
                crate::apis::TOOL_OPERATION,
            ] {
                let wanted = match field {
                    crate::apis::TOOL_API => kind == Some(crate::apis::TOOL_KIND),
                    crate::connectors::TOOL_CONNECTOR => connector_row,
                    _ => derived,
                };
                match (wanted, present(after, field)) {
                    (true, false) => errors.push(FieldError::new(
                        field,
                        "required",
                        "A derived tool names its API or connector and its operation",
                    )),
                    (false, true) => errors.push(FieldError::new(
                        field,
                        "reserved",
                        "Only a derived tool names an API or connector and its operation",
                    )),
                    _ => {}
                }
            }
            if kind != Some(SUBFLOW) {
                for field in ["inputSchema", "outputSchema"] {
                    if !present(after, field) {
                        errors.push(FieldError::new(field, "required", "A tool declares its schemas"));
                    }
                    errors.extend(schema_problems(after, field, limit));
                }
                if present(after, FLOW) {
                    errors.push(FieldError::new(FLOW, "reserved", "Only a subflow tool names a flow"));
                }
                return Ok(errors);
            }
            if before.is_none() && context.actor.is_api_caller() && !key.starts_with(TENANT_TOOL_PREFIX) {
                errors.push(FieldError::new(
                    "key",
                    TOOL_KEY_RESERVED,
                    format!("A tenant's tool key starts with '{TENANT_TOOL_PREFIX}'"),
                ));
            }
            for field in ["inputSchema", "outputSchema"] {
                if present(after, field) {
                    errors.push(FieldError::new(
                        field,
                        TOOL_SCHEMA_FROM_FLOW,
                        "A subflow tool's schemas are its flow's",
                    ));
                }
            }
            match text(after, FLOW) {
                None => errors.push(FieldError::new(FLOW, "required", "A subflow tool names its flow")),
                Some(name) => {
                    // A flow that does not exist is the reference guard's.
                    let flow = by_key(tx, collection(&context, FLOWS)?, "name", name).await?;
                    if flow.is_some_and(|flow| !present(&flow, "inputSchema")) {
                        errors.push(FieldError::new(
                            FLOW,
                            FLOW_INPUT_SCHEMA_MISSING,
                            format!("Flow '{name}' has no input schema"),
                        ));
                    }
                }
            }
            Ok(errors)
        }
        .boxed()
    }

    fn reads(&self, _collection: &Collection) -> Vec<StoredRead> {
        // `after` holds the stored row on an update that does not send every field; a subflow
        // tool reads its flow's input schema.
        [Trigger::AnyCreate, Trigger::AnyUpdate]
            .iter()
            .flat_map(|trigger| {
                let mut reads = StoredRead::each(
                    trigger,
                    FLOW_TOOLS,
                    &[
                        "key",
                        "kind",
                        "owner",
                        "inputSchema",
                        "outputSchema",
                        "flow",
                        "api",
                        "connector",
                        "operation",
                    ],
                );
                reads.extend(StoredRead::each(trigger, FLOWS, &["name", "inputSchema"]));
                reads
            })
            .collect()
    }
}

impl DeleteGuard for ToolRules {
    fn check<'a>(
        &'a self,
        context: HookContext<'a>,
        _tx: &'a mut Tx<'_, '_>,
        record: &'a Record,
        _confirmed: bool,
    ) -> BoxFuture<'a, Result<(), WriteError>> {
        async move {
            let kind = text(record, "kind");
            if let Some(refused) = derived_problem(&context, kind, true) {
                Err(refused)
            } else if is_derived(kind) || may_write(&context, kind) {
                Ok(())
            } else {
                Err(packaged_only())
            }
        }
        .boxed()
    }

    fn reads(&self, _collection: &Collection) -> Vec<StoredRead> {
        StoredRead::each(&Trigger::Delete, FLOW_TOOLS, &["kind"])
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn record(value: Value) -> Record {
        match value {
            Value::Object(map) => map,
            _ => unreachable!("a test record is an object"),
        }
    }

    /// Kn-dev spec p6/10 C8: an api tool's task timeout is bounded by the current
    /// `apis.call.max-timeout-seconds`; every other tool by its own `maxTimeoutSeconds`.
    #[test]
    fn api_rows_read_the_timeout_chain() {
        let api = record(json!({"kind": "api-operation", "maxTimeoutSeconds": null}));
        assert_eq!(tool_max_timeout(&api, 120), Some(120));
        assert_eq!(tool_max_timeout(&api, 30), Some(30));
        let core = record(json!({"kind": "core", "maxTimeoutSeconds": 60}));
        assert_eq!(tool_max_timeout(&core, 120), Some(60));
        assert_eq!(tool_max_timeout(&record(json!({"kind": "core"})), 120), None);
        let tool = Tool {
            kind: "api-operation".into(),
            input_schema: None,
            trigger_types: Vec::new(),
            max_timeout_seconds: tool_max_timeout(&api, 30),
        };
        let mut context = Context::new(None);
        context.tools.insert("api.a.b".into(), tool);
        let definition = json!({"startAt": "A", "states": {"A": {"type": "task", "tool": "api.a.b", "timeoutSeconds": 31, "end": true}}});
        let problems = core_flows::validate(&definition, &context);
        assert!(
            problems.iter().any(|p| p.pointer.ends_with("/timeoutSeconds")),
            "{problems:?}"
        );
    }

    #[test]
    fn input_schema_allowed_is_read_from_the_trigger_type() {
        let schema = record(json!({"inputSchema": {"type": "object"}}));
        let none = record(json!({"inputSchema": null}));
        let allowed = record(json!({"key": "manual", "inputSchemaAllowed": true}));
        let refused = record(json!({"key": "record", "inputSchemaAllowed": false}));
        let unstated = record(json!({"key": "record"}));
        assert!(input_schema_not_allowed(Some(&allowed), &schema).is_none());
        let error = input_schema_not_allowed(Some(&refused), &schema).expect("refused");
        assert_eq!(error.code.as_deref(), Some(INPUT_SCHEMA_NOT_ALLOWED));
        assert_eq!(error.field.as_deref(), Some("inputSchema"));
        assert!(input_schema_not_allowed(Some(&unstated), &schema).is_some());
        assert!(input_schema_not_allowed(Some(&refused), &none).is_none());
        // An unknown trigger type is the reference error's to report.
        assert!(input_schema_not_allowed(None, &schema).is_none());
    }

    #[test]
    fn owner_is_required_with_port_and_refused_otherwise() {
        assert!(owner_problem(Some("core"), Some("core")).is_none());
        assert!(owner_problem(Some("port"), Some("module:kn-notify")).is_none());
        assert!(owner_problem(Some("flow"), None).is_none());
        assert!(owner_problem(Some("module"), Some("module:acc-example")).is_none());
        for (kind, owner) in [
            ("core", None),
            ("core", Some("module:kn-notify")),
            ("port", None),
            ("port", Some("core")),
            ("port", Some("module:")),
            ("flow", Some("core")),
            ("flow", Some("module:kn-notify")),
            ("module", None),
            ("module", Some("core")),
            ("module", Some("module:")),
        ] {
            let error = owner_problem(Some(kind), owner).unwrap_or_else(|| panic!("{kind} {owner:?}"));
            assert_eq!(error.code.as_deref(), Some(TOOL_OWNER_INVALID));
            assert_eq!(error.field.as_deref(), Some("owner"));
        }
    }
}
