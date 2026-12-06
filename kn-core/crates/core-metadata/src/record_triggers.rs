//! Record triggers (kn-dev spec p3/07): the `record` trigger type's config, its save checks (C2)
//! and its condition (C4).
//!
//! A record flow's `trigger.config` is `{collection, changeTypes, fields?, condition?}`, checked
//! against the type's `configSchema` first; its `collection` and `fields` are references the
//! generic guards test through `x-kn-schema-from` (`400 reference`, `409 IN_USE`). The checks
//! here are the rest of C2: a collection whose flow access is `none` (`noFlowAccess`), `fields`
//! without `UPDATED` (`fieldsNeedUpdate`), and a `condition` that is no BOOLEAN formula over the
//! collection or reads an encrypted field, directly or through a formula (`FORMULA_INVALID`, with
//! the diagnostic `PROTECTED_FIELD`: a record event holds no protected value).
//!
//! The consumer evaluates the same condition with [`Condition`] over an event's stored values: a
//! `null` or a runtime error is no match.

use std::collections::BTreeSet;

use core_formula::{CompiledFormula, Diagnostic, Environment, Limits};
use core_model::Collection;
use serde::Deserialize;
use serde_json::Value;

use crate::error::{FieldError, WriteError};
use crate::formulas::CollectionFormulas;
use crate::hooks::HookContext;
use crate::rules;
use crate::store::{Record, Tx};

/// The trigger type of a record flow.
pub const TRIGGER_TYPE: &str = "record";

/// The trigger type of a launched flow, which may declare its collection (kn-dev spec p3/12 C8).
pub const MANUAL: &str = "manual";

/// A record flow's collection whose flow access is `none` (C2).
pub const NO_FLOW_ACCESS: &str = "noFlowAccess";

/// A record flow's `fields` without `UPDATED` among its change types (C2).
pub const FIELDS_NEED_UPDATE: &str = "fieldsNeedUpdate";

/// The change type an update has, the only one `fields` applies to.
pub const UPDATED: &str = "UPDATED";

/// A record flow's `trigger.config`, once its `configSchema` passed.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RecordTrigger {
    /// The collection, by name.
    pub collection: String,
    /// `CREATED`, `UPDATED`, `DELETED`.
    pub change_types: BTreeSet<String>,
    /// The fields an update must touch, when listed.
    #[serde(default)]
    pub fields: Vec<String>,
    /// A BOOLEAN formula over the collection.
    #[serde(default)]
    pub condition: Option<String>,
}

impl RecordTrigger {
    /// The config of `trigger` (a flow's `trigger` attribute) when it is a record trigger.
    pub fn of(trigger: &Value) -> Option<Self> {
        (trigger.get("type").and_then(Value::as_str) == Some(TRIGGER_TYPE))
            .then(|| serde_json::from_value(trigger.get("config")?.clone()).ok())
            .flatten()
    }

    /// Whether a change of `change` that touched `changed` matches the change types and the
    /// fields (C4); the condition is [`Condition::holds`].
    pub fn admits(&self, change: &str, changed: &BTreeSet<String>) -> bool {
        self.change_types.contains(change)
            && (change != UPDATED || self.fields.is_empty() || self.fields.iter().any(|f| changed.contains(f)))
    }
}

/// The diagnostic of a condition that reads an encrypted field.
fn protected() -> Diagnostic {
    Diagnostic {
        code: "PROTECTED_FIELD".to_owned(),
        message: "A record trigger's condition cannot read a protected field".to_owned(),
        position: None,
    }
}

/// `expression` as a BOOLEAN formula over `collection` (whose formulas `formulas` holds), or its
/// diagnostic: one that does not check (spec p2/16), or `PROTECTED_FIELD` when it reads an
/// encrypted field directly or through a formula (spec p2/21 R7).
pub fn compile(
    collection: &Collection,
    formulas: &CollectionFormulas,
    expression: &str,
    limits: Limits,
) -> Result<CompiledFormula, Diagnostic> {
    let program = rules::compile(formulas, expression, limits)?;
    let reads_protected = formulas
        .closure(&program)
        .iter()
        .any(|name| collection.field(name).is_some_and(|f| f.spec.encrypted));
    if reads_protected { Err(protected()) } else { Ok(program) }
}

/// The fields of `collection` a record trigger's `fields` and `condition` name (kn-dev spec p3/12
/// C6): its `fields`, and every field its condition reads, directly or through a formula (spec
/// p2/16). `None` when the condition no longer compiles against the collection, which a reader
/// of the run's facts is never told it may see.
pub fn reads(collection: &Collection, trigger: &RecordTrigger) -> Option<BTreeSet<String>> {
    let mut names: BTreeSet<String> = trigger.fields.iter().cloned().collect();
    if let Some(expression) = &trigger.condition {
        let formulas = CollectionFormulas::compile(collection, rules::stored_limits()).ok()?;
        let program = rules::compile(&formulas, expression, rules::stored_limits()).ok()?;
        names.extend(formulas.closure(&program));
    }
    Some(names)
}

/// A record trigger's compiled condition (C4).
pub struct Condition {
    formulas: CollectionFormulas,
    root: String,
}

impl std::fmt::Debug for Condition {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Condition")
            .field("root", &self.root)
            .finish_non_exhaustive()
    }
}

impl Condition {
    /// `expression` over `collection`, as the save check accepted it.
    ///
    /// # Errors
    /// The diagnostic of a condition that no longer checks against the collection.
    pub fn compile(collection: &Collection, expression: &str, limits: Limits) -> Result<Self, Diagnostic> {
        let formulas = CollectionFormulas::compile(collection, rules::stored_limits()).map_err(|_| Diagnostic {
            code: "FORMULA_INVALID".to_owned(),
            message: "a stored formula of the collection does not compile".to_owned(),
            position: None,
        })?;
        let program = compile(collection, &formulas, expression, limits)?;
        let mut root = "_kn_trigger".to_owned();
        while formulas.schema().contains_key(&root) {
            root.push('_');
        }
        Ok(Self {
            formulas: formulas.with_roots(vec![(root.clone(), program)]),
            root,
        })
    }

    /// Whether the condition is `true` over `record`, the whole stored record, whoever wrote it
    /// (D3): `false`, `null` and a runtime error are no match.
    pub fn holds(&self, record: &Record, environment: &Environment, limits: Limits) -> bool {
        let requested = BTreeSet::from([self.root.clone()]);
        let results = self
            .formulas
            .evaluate(record, Some(&requested), |_| true, environment, limits);
        results.values.get(&self.root) == Some(&Value::Bool(true))
    }
}

/// The environment and limits a condition of `tenant` evaluates under (C4): the tenant's formula
/// settings, at this moment.
///
/// # Errors
/// The settings could not be read, or name an invalid time zone.
pub async fn evaluation(
    settings: &kn_settings::Settings,
    tenant: kn_db::TenantId,
) -> Result<(Environment, Limits), WriteError> {
    let options = crate::formulas::FormulaOptions::resolve(settings, Some(tenant)).await?;
    let environment = Environment::new(&jiff::Timestamp::now().to_string(), &options.time_zone)
        .map_err(|_| WriteError::Internal("invalid formula request environment".to_owned()))?;
    Ok((environment, options.limits))
}

/// The save checks of C2 beyond the config schema and the references, at
/// `/data/attributes/trigger/config/…`, for `trigger`'s config once its schema passed. A
/// collection the tenant lacks answers nothing here: the reference guard refuses it.
pub(crate) async fn checks(
    context: &HookContext<'_>,
    tx: &mut Tx<'_, '_>,
    settings: &kn_settings::Settings,
    config: &RecordTrigger,
) -> Result<Vec<FieldError>, WriteError> {
    let mut errors = Vec::new();
    if !config.fields.is_empty() && !config.change_types.contains(UPDATED) {
        errors.push(FieldError::new(
            "trigger/config/fields",
            FIELDS_NEED_UPDATE,
            "Only an update changes fields: add UPDATED to changeTypes, or list no fields",
        ));
    }
    let Some(collection) = resolved(context, tx, &config.collection).await? else {
        return Ok(errors);
    };
    if let Some(error) = no_flow_access(&collection, &config.collection) {
        errors.push(error);
        return Ok(errors);
    }
    if let Some(expression) = &config.condition {
        let options = crate::formulas::FormulaOptions::resolve(settings, tx.tenant()).await?;
        let formulas = CollectionFormulas::compile(&collection, rules::stored_limits())
            .map_err(|_| WriteError::Internal("a stored formula does not compile".to_owned()))?;
        if let Err(diagnostic) = compile(&collection, &formulas, expression, options.limits) {
            errors.push(rules::invalid(
                "trigger/config/condition",
                "The trigger's condition is invalid",
                &[diagnostic],
            ));
        }
    }
    Ok(errors)
}

/// The save check of a `manual` trigger that declares its collection (kn-dev spec p3/12 C8): a
/// launch puts the named record in the run state, so a collection whose flow access is `none` is
/// refused as a record trigger's is (`noFlowAccess`). A collection the tenant lacks answers
/// nothing here: the reference guard refuses it. A trigger that opens the flow to `launchers`
/// names its collection (kn-dev spec p8/19 R2): a member launch is always about a record.
pub(crate) async fn manual_checks(
    context: &HookContext<'_>,
    tx: &mut Tx<'_, '_>,
    trigger: &Value,
) -> Result<Vec<FieldError>, WriteError> {
    if trigger.get("type").and_then(Value::as_str) != Some(MANUAL) {
        return Ok(Vec::new());
    }
    if let Some(missing) = launchers_need_collection(trigger) {
        return Ok(vec![missing]);
    }
    let Some(name) = trigger.pointer("/config/collection").and_then(Value::as_str) else {
        return Ok(Vec::new());
    };
    let Some(collection) = resolved(context, tx, name).await? else {
        return Ok(Vec::new());
    };
    Ok(no_flow_access(&collection, name).into_iter().collect())
}

/// The `manual` trigger config's member that opens a flow to members (kn-dev spec p8/19 R1).
pub const LAUNCHERS: &str = "launchers";

/// Kn-dev spec p8/19 R2: `400 required` at `trigger/config/collection` for a `manual` trigger whose
/// config holds `launchers` but no `collection`.
fn launchers_need_collection(trigger: &Value) -> Option<FieldError> {
    let config = trigger.get("config")?;
    (config.get(LAUNCHERS).is_some_and(|l| !l.is_null()) && config.get("collection").is_none_or(Value::is_null)).then(
        || {
            FieldError::new(
                "trigger/config/collection",
                "required",
                "A flow that names launchers names the collection whose records they launch it on",
            )
        },
    )
}

/// Kn-dev spec p8/19 R3: a `manual` trigger's `launchers.profiles` is a set, stored sorted, so a
/// reordering is no change (as `mfa.profiles`, spec p5/05). Values that are not all strings are
/// left for the schema to refuse.
pub fn sort_launchers(body: &mut Record) {
    let Some(trigger) = body.get_mut("trigger") else {
        return;
    };
    if trigger.get("type").and_then(Value::as_str) != Some(MANUAL) {
        return;
    }
    if let Some(profiles) = trigger
        .pointer_mut("/config/launchers/profiles")
        .and_then(Value::as_array_mut)
        && profiles.iter().all(Value::is_string)
    {
        profiles.sort_by(|a, b| a.as_str().cmp(&b.as_str()));
    }
}

/// `noFlowAccess` at `trigger/config/collection` when flows may not read `collection` (C2).
fn no_flow_access(collection: &Collection, name: &str) -> Option<FieldError> {
    (collection.spec.flow_access == core_model::FlowAccess::None).then(|| {
        FieldError::new(
            "trigger/config/collection",
            NO_FLOW_ACCESS,
            format!("Flows may not read {name}"),
        )
    })
}

/// The collection `name` of the transaction's tenant: a system collection of the registry, else
/// an active user collection.
async fn resolved(
    context: &HookContext<'_>,
    tx: &mut Tx<'_, '_>,
    name: &str,
) -> Result<Option<Collection>, WriteError> {
    if let Some(collection) = context.registry.get(name) {
        return Ok(Some(collection.clone()));
    }
    let Tx::Tenant(tenant) = tx else {
        return Ok(None);
    };
    let Some(mut user) = core_storage::definition::load_by_name(tenant, name, false).await? else {
        return Ok(None);
    };
    let catalog = crate::fields::tenant_catalog(context.registry, tx).await?;
    user.field_types = catalog.entries().cloned().collect();
    Ok(user.resolve(context.registry).ok())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn trigger(config: Value) -> RecordTrigger {
        RecordTrigger::of(&json!({"type": "record", "config": config})).unwrap_or_else(|| panic!("a record trigger"))
    }

    /// Kn-dev spec p8/19 R2: launchers need the trigger's collection.
    #[test]
    fn launchers_need_a_collection() {
        let missing =
            launchers_need_collection(&json!({"type": "manual", "config": {"launchers": {"profiles": ["Sales Rep"]}}}))
                .unwrap_or_else(|| panic!("refused"));
        assert_eq!(missing.field.as_deref(), Some("trigger/config/collection"));
        assert_eq!(missing.code.as_deref(), Some("required"));
        let null = json!({"type": "manual", "config": {"collection": null, "launchers": {"profiles": ["A"]}}});
        assert!(launchers_need_collection(&null).is_some());
        for fine in [
            json!({"type": "manual", "config": {"collection": "quotes", "launchers": {"profiles": ["A"]}}}),
            json!({"type": "manual", "config": {}}),
            json!({"type": "manual"}),
            json!({"type": "manual", "config": {"launchers": null}}),
        ] {
            assert!(launchers_need_collection(&fine).is_none(), "{fine}");
        }
    }

    /// Kn-dev spec p8/19 R3: `launchers.profiles` is stored sorted; other triggers stay as sent.
    #[test]
    fn launchers_profiles_are_sorted() {
        let mut body = Record::new();
        body.insert(
            "trigger".into(),
            json!({"type": "manual", "config": {"collection": "quotes", "launchers": {"profiles": ["Sales Rep", "Account Manager"]}}}),
        );
        sort_launchers(&mut body);
        assert_eq!(
            body["trigger"].pointer("/config/launchers/profiles"),
            Some(&json!(["Account Manager", "Sales Rep"]))
        );
        let mut mixed = Record::new();
        mixed.insert(
            "trigger".into(),
            json!({"type": "manual", "config": {"launchers": {"profiles": ["b", 1, "a"]}}}),
        );
        sort_launchers(&mut mixed);
        assert_eq!(
            mixed["trigger"].pointer("/config/launchers/profiles"),
            Some(&json!(["b", 1, "a"]))
        );
        let mut other = Record::new();
        other.insert(
            "trigger".into(),
            json!({"type": "record", "config": {"launchers": {"profiles": ["b", "a"]}}}),
        );
        sort_launchers(&mut other);
        assert_eq!(
            other["trigger"].pointer("/config/launchers/profiles"),
            Some(&json!(["b", "a"]))
        );
    }

    #[test]
    fn only_a_record_trigger_has_a_record_config() {
        assert!(RecordTrigger::of(&json!({"type": "event", "config": {"event": "pat.created"}})).is_none());
        assert!(RecordTrigger::of(&json!({"type": "record", "config": {"changeTypes": ["CREATED"]}})).is_none());
        let config = trigger(json!({"collection": "invoices", "changeTypes": ["CREATED"]}));
        assert_eq!(config.collection, "invoices");
        assert!(config.fields.is_empty() && config.condition.is_none());
    }

    /// C4: the change types always apply; `fields` only to an update.
    #[test]
    fn fields_apply_to_updates_only() {
        let config = trigger(json!({"collection": "c", "changeTypes": ["CREATED", "UPDATED"], "fields": ["status"]}));
        let none = BTreeSet::new();
        let status = BTreeSet::from(["status".to_owned()]);
        let other = BTreeSet::from(["amount".to_owned()]);
        assert!(config.admits("CREATED", &none), "a create matches whatever it set");
        assert!(config.admits("UPDATED", &status));
        assert!(!config.admits("UPDATED", &other), "an update of no listed field");
        assert!(!config.admits("DELETED", &status), "not a change type of the flow");
        let all = trigger(json!({"collection": "c", "changeTypes": ["UPDATED"]}));
        assert!(all.admits("UPDATED", &other), "no fields: every update");
    }
}
