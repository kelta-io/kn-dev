//! Auto-number fields (spec p2/27): the next formatted number of a per-tenant, per-field counter.
//!
//! A counter row, not a sequence: `auto_number_counter` is written in the record's transaction, so
//! a rollback gives the number back, number order is commit order, and the row lock holds from
//! stage 9 to commit. Stage 9 runs after validators, rules and quota, so a refused write takes no
//! number and holds no lock while it validates.

use std::sync::Arc;

use core_model::{AutoNumberSpec, Collection};
use futures::{FutureExt as _, future::BoxFuture};
use kn_outbox::PendingReceipt;
use kn_settings::Settings;
use serde_json::{Value, json};
use uuid::Uuid;

use crate::definitions::{text, uuid};
use crate::hooks::{DeleteEffect, EffectHook, HookContext, HooksBuilder, NormalizeHook, StoredRead, ValidatorHook};
use crate::pipeline::Request;
use crate::store::{Record, Tx, on_conn};
use crate::{FieldError, WriteError};

const NAME: &str = "auto-number";
const FIELDS: &str = "fields";
const ENTRY: &str = "AUTO_NUMBER";
/// `400`: the scope value of a number series is missing or empty (kn-dev spec p10/04 R25).
pub const SERIES_SCOPE_REQUIRED: &str = "seriesScopeRequired";
/// `409`: a record that holds a gapless number is not deleted (kn-dev spec p10/04 R27).
pub const NUMBER_RETAINED: &str = "NUMBER_RETAINED";

/// `400 AUTO_NUMBER_INVALID` at `autoNumber`.
fn invalid(reason: &str) -> FieldError {
    FieldError::new("autoNumber", "AUTO_NUMBER_INVALID", "Invalid auto-number definition")
        .with_meta(serde_json::Map::from_iter([("reason".to_owned(), json!(reason))]))
}

fn spec_of(record: &Record) -> Result<Option<AutoNumberSpec>, Box<FieldError>> {
    let spec: Option<AutoNumberSpec> = record
        .get("autoNumber")
        .filter(|value| !value.is_null())
        .map(|value| serde_json::from_value(value.clone()))
        .transpose()
        .map_err(|_| Box::new(invalid("The definition does not fit auto-number.v1")))?;
    if let Some(spec) = &spec {
        if !(1..=10).contains(&spec.padding) {
            return Err(Box::new(invalid("padding is from 1 to 10")));
        }
        if spec.start_value < 0 {
            return Err(Box::new(invalid("startValue is at least 0")));
        }
        if spec.prefix.as_ref().is_some_and(|prefix| prefix.chars().count() > 60) {
            return Err(Box::new(invalid("prefix is at most 60 characters")));
        }
        if spec
            .scope
            .as_ref()
            .is_some_and(|s| s.field.is_some() == s.node.is_some() || s.node == Some(false))
        {
            return Err(Box::new(invalid("scope names one of field or node: true")));
        }
    }
    Ok(spec)
}

/// Whether the `field` row has a scoped series (kn-dev spec p10/04 R25): its number repeats across
/// scope values, so the entry's field-wide `unique` does not apply to it.
pub(crate) fn scoped(record: &Record) -> bool {
    attribute(record).is_some_and(|spec| spec.scope.is_some())
}

/// The attribute of a `field` row, for a prospective definition.
pub(crate) fn attribute(record: &Record) -> Option<AutoNumberSpec> {
    spec_of(record).ok().flatten()
}

/// `409`: a scoped series is at its cap of counter rows (kn-dev spec p10/04 R30).
pub const SERIES_SCOPES_EXCEEDED: &str = "SERIES_SCOPES_EXCEEDED";
/// `409`: a platform write supplied a number of a gapless series that is not past its counter
/// (kn-dev spec p10/04 R27d).
pub const NUMBER_NOT_NEXT: &str = "NUMBER_NOT_NEXT";
/// `records.auto-number.max-scopes-per-field` (R30).
pub const MAX_SCOPES: &str = "records.auto-number.max-scopes-per-field";
/// The seeded cap when no settings are wired (a test pipeline).
const DEFAULT_MAX_SCOPES: u64 = 10_000;

fn conflict(code: &'static str, detail: &str, field: &str) -> WriteError {
    WriteError::Conflict {
        code,
        detail: detail.to_owned(),
        meta: serde_json::Map::from_iter([("field".to_owned(), json!(field))]),
    }
}

/// Stage 9: a number for each auto-number field that is due one, in field-id order. On create a
/// field with no `assignWhen` is due one unless the platform supplied its own (the Phase 7
/// converter; an API caller's stopped at stage 4). A field with `assignWhen` is due one on the
/// first write, create or update, after which the formula is true and the field is still null
/// (kn-dev spec p10/04 R26); an assigned number is never cleared or reassigned. `before` is the
/// stored row of an update, `body` the attributes written.
pub async fn assign(
    tx: &mut Tx<'_, '_>,
    request: &Request<'_>,
    settings: Option<&Settings>,
    collection: &Collection,
    before: Option<&Record>,
    body: &mut Record,
) -> Result<(), WriteError> {
    if collection.fields.iter().all(|field| field.spec.auto_number.is_none()) {
        return Ok(());
    }
    // An update assigns only the series that wait for a condition.
    if before.is_some()
        && collection.fields.iter().all(|field| {
            field
                .spec
                .auto_number
                .as_ref()
                .is_none_or(|spec| spec.assign_when.is_none())
        })
    {
        return Ok(());
    }
    let tenant = tx
        .tenant()
        .ok_or_else(|| WriteError::Internal("an auto-number needs a tenant".into()))?
        .as_uuid();
    let query = sqlx::query_as::<_, (Uuid, String)>(
        "SELECT f.id, f.name FROM field f JOIN collection c ON c.tenant_id = f.tenant_id AND c.id = f.collection_id \
         WHERE f.tenant_id = $1 AND c.name = $2 AND f.auto_number IS NOT NULL ORDER BY f.id",
    )
    .bind(tenant)
    .bind(collection.name());
    let rows: Vec<(Uuid, String)> = on_conn!(tx, |conn| query.fetch_all(conn).await)?;
    for (id, name) in rows {
        let Some(spec) = collection
            .field(&name)
            .and_then(|field| field.spec.auto_number.as_ref())
        else {
            continue;
        };
        if before.is_some() && spec.assign_when.is_none() {
            continue;
        }
        let mut merged = before.cloned().unwrap_or_default();
        merged.extend(body.iter().map(|(k, v)| (k.clone(), v.clone())));
        let held = |value: Option<&Value>| value.is_some_and(|value| !value.is_null());
        if !request.actor.is_api_caller() && held(body.get(&name)) {
            // A platform write supplies its own number; a gapless series takes it only past its
            // counter, and moves the counter to it (R27d).
            if spec.gapless {
                let scope_key = scope_key(spec, &merged, &name)?;
                let supplied = body
                    .get(&name)
                    .and_then(Value::as_str)
                    .and_then(|text| text.strip_prefix(spec.prefix.as_deref().unwrap_or_default()))
                    .and_then(|digits| digits.parse::<i64>().ok());
                let moved = match supplied {
                    Some(number) => {
                        let query = sqlx::query_scalar::<_, i64>(
                            "INSERT INTO auto_number_counter (tenant_id, field_id, scope_key, last_value) \
                             VALUES ($1, $2, $3, $4) ON CONFLICT (tenant_id, field_id, scope_key) \
                             DO UPDATE SET last_value = EXCLUDED.last_value \
                             WHERE auto_number_counter.last_value < EXCLUDED.last_value RETURNING last_value",
                        )
                        .bind(tenant)
                        .bind(id)
                        .bind(scope_key)
                        .bind(number);
                        on_conn!(tx, |conn| query.fetch_optional(conn).await)?
                    }
                    None => None,
                };
                if moved.is_none() {
                    return Err(conflict(
                        NUMBER_NOT_NEXT,
                        "A supplied number of a gapless series must be past its counter",
                        &name,
                    ));
                }
            }
            continue;
        }
        if let Some(expression) = &spec.assign_when {
            // R26: never reassigned, and due only when the condition holds on the written record.
            if held(merged.get(&name)) {
                continue;
            }
            let settings = settings
                .ok_or_else(|| WriteError::Internal("an assignWhen series needs the pipeline's settings".into()))?;
            let due =
                crate::rules::evaluate_conditions(settings, tx.tenant(), collection, &merged, &[expression.as_str()])
                    .await?;
            if due.first().copied().flatten() != Some(true) {
                continue;
            }
        }
        let scope_key = scope_key(spec, &merged, &name)?;
        // R28: one statement. A scope's first number inserts `startValue`; the next takes the row
        // lock and adds one, so a rolled-back write returns its number and none is skipped. A
        // field-wide series has its counter from its creation: a missing one is a defect, never
        // restarted (p2/27).
        let number: i64 = if spec.scope.is_some() {
            // R30: a new scope value past the cap is refused (a free-text scope is a design error).
            let max = match settings {
                Some(settings) => match tx.tenant() {
                    Some(tenant) => match settings.tenant(tenant).await {
                        Ok(view) => view.u64_or(MAX_SCOPES, DEFAULT_MAX_SCOPES),
                        Err(_) => DEFAULT_MAX_SCOPES,
                    },
                    None => DEFAULT_MAX_SCOPES,
                },
                None => DEFAULT_MAX_SCOPES,
            };
            let query = sqlx::query_as::<_, (i64, bool)>(
                "SELECT count(*), COALESCE(bool_or(scope_key = $3), false) FROM auto_number_counter \
                 WHERE tenant_id = $1 AND field_id = $2",
            )
            .bind(tenant)
            .bind(id)
            .bind(&scope_key);
            let (rows, present) = on_conn!(tx, |conn| query.fetch_one(conn).await)?;
            if !present && u64::try_from(rows).unwrap_or(0) >= max {
                return Err(conflict(
                    SERIES_SCOPES_EXCEEDED,
                    "The series has as many scope values as it may: a scope field holds a bounded set of values",
                    &name,
                ));
            }
            let query = sqlx::query_scalar::<_, i64>(
                "INSERT INTO auto_number_counter (tenant_id, field_id, scope_key, last_value) \
                 VALUES ($1, $2, $3, $4) ON CONFLICT (tenant_id, field_id, scope_key) \
                 DO UPDATE SET last_value = auto_number_counter.last_value + 1 RETURNING last_value",
            )
            .bind(tenant)
            .bind(id)
            .bind(scope_key)
            .bind(spec.start_value);
            on_conn!(tx, |conn| query.fetch_one(conn).await)?
        } else {
            let query = sqlx::query_scalar::<_, i64>(
                "UPDATE auto_number_counter SET last_value = last_value + 1 \
                 WHERE tenant_id = $1 AND field_id = $2 AND scope_key = '' RETURNING last_value",
            )
            .bind(tenant)
            .bind(id);
            let number: Option<i64> = on_conn!(tx, |conn| query.fetch_optional(conn).await)?;
            number.ok_or_else(|| WriteError::Internal(format!("field {id} has no auto-number counter")))?
        };
        body.insert(name, Value::String(spec.format(number)));
    }
    Ok(())
}

/// The counter row's scope key (kn-dev spec p10/04 R25): `''` for a field-wide series, else the
/// scope field's value as text (a record id in lower case) or the record's org node. A scope value
/// is never empty: its absence is `400 seriesScopeRequired` at the scope field.
fn scope_key(spec: &AutoNumberSpec, body: &Record, field: &str) -> Result<String, WriteError> {
    let Some(scope) = &spec.scope else {
        return Ok(String::new());
    };
    let (name, value) = match &scope.field {
        Some(name) => (name.as_str(), body.get(name)),
        None => (
            core_model::tree::ORG_NODE_FIELD,
            body.get(core_model::tree::ORG_NODE_FIELD),
        ),
    };
    match value {
        Some(Value::String(text)) if !text.is_empty() => Ok(text.to_lowercase()),
        _ => Err(WriteError::field(
            FieldError::new(
                name,
                SERIES_SCOPE_REQUIRED,
                format!("The series of '{field}' needs a value of '{name}'"),
            )
            .with_meta(serde_json::Map::from_iter([("field".to_owned(), json!(field))])),
        )),
    }
}

/// The save rules of an auto-number field and its counter's life.
struct Rules;

/// Installs the rules on `fields`.
pub fn bind(builder: HooksBuilder) -> HooksBuilder {
    let rules = Arc::new(Rules);
    builder
        .normalize(FIELDS, NAME, rules.clone())
        .validator(FIELDS, NAME, rules.clone())
        .effect(FIELDS, NAME, rules.clone())
        .delete_effect(FIELDS, NAME, rules)
}

impl NormalizeHook for Rules {
    fn normalize(
        &self,
        _context: HookContext<'_>,
        _before: Option<&Record>,
        body: &mut Record,
    ) -> Result<(), WriteError> {
        // Ahead of the attribute's schema, so the answer is the slice's own code.
        spec_of(body).map_err(|error| WriteError::field(*error))?;
        Ok(())
    }

    fn reads(&self, _collection: &Collection) -> Vec<StoredRead> {
        // Parses the sent definition only.
        Vec::new()
    }
}

impl ValidatorHook for Rules {
    fn validate<'a>(
        &'a self,
        _context: HookContext<'a>,
        _tx: &'a mut Tx<'_, '_>,
        before: Option<&'a Record>,
        after: &'a Record,
    ) -> BoxFuture<'a, Result<Vec<FieldError>, WriteError>> {
        async move { Ok(problem(before, after).into_iter().collect()) }.boxed()
    }

    fn reads(&self, _collection: &Collection) -> Vec<StoredRead> {
        // Reads the merged row's own definition, which the caller wrote.
        Vec::new()
    }
}

impl EffectHook for Rules {
    fn after_write<'a>(
        &'a self,
        _context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        previous: Option<&'a Record>,
        stored: &'a Record,
    ) -> BoxFuture<'a, Result<Vec<PendingReceipt>, WriteError>> {
        async move {
            if previous.is_none()
                && let (Some(spec), Some(id), Some(tenant)) = (attribute(stored), uuid(stored, "id"), tx.tenant())
            {
                // A scoped series creates its counter rows at their first number (R28).
                if spec.scope.is_some() {
                    return Ok(Vec::new());
                }
                let query = sqlx::query(
                    "INSERT INTO auto_number_counter (tenant_id, field_id, scope_key, last_value) VALUES ($1, $2, '', $3)",
                )
                .bind(tenant.as_uuid())
                .bind(id)
                .bind(spec.start_value - 1);
                on_conn!(tx, |conn| query.execute(conn).await)?;
            }
            Ok(Vec::new())
        }
        .boxed()
    }
}

impl DeleteEffect for Rules {
    fn after_delete<'a>(
        &'a self,
        _context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        deleted: &'a Record,
    ) -> BoxFuture<'a, Result<(), WriteError>> {
        async move {
            if attribute(deleted).is_some()
                && let (Some(id), Some(tenant)) = (uuid(deleted, "id"), tx.tenant())
            {
                let query = sqlx::query("DELETE FROM auto_number_counter WHERE tenant_id = $1 AND field_id = $2")
                    .bind(tenant.as_uuid())
                    .bind(id);
                on_conn!(tx, |conn| query.execute(conn).await)?;
            }
            Ok(())
        }
        .boxed()
    }
}

/// The auto-number check of one `fields` write (kn-dev spec p8/17 C3: the save's hook and the
/// plan share it).
pub(crate) fn problem(before: Option<&Record>, after: &Record) -> Option<FieldError> {
    let entry = text(after, "fieldType") == Some(ENTRY);
    match spec_of(after) {
        Err(error) => Some(*error),
        Ok(None) if entry => Some(invalid("An auto-number field needs an autoNumber definition")),
        Ok(Some(_)) if !entry => Some(invalid("Only an auto-number field takes an autoNumber definition")),
        Ok(Some(spec)) => before.and_then(attribute).and_then(|old| {
            if old.start_value != spec.start_value {
                Some(invalid("startValue is immutable"))
            } else if old.scope != spec.scope {
                // R25, R27: moving a series' scope would put a numbered document in two.
                Some(invalid("scope is immutable"))
            } else {
                None
            }
        }),
        Ok(None) => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec(prefix: Option<&str>, padding: u8) -> AutoNumberSpec {
        AutoNumberSpec {
            prefix: prefix.map(str::to_owned),
            padding,
            start_value: 1,
            scope: None,
            assign_when: None,
            gapless: false,
        }
    }

    #[test]
    fn a_wider_number_keeps_its_digits() {
        assert_eq!(spec(Some("INV-"), 4).format(7), "INV-0007");
        assert_eq!(spec(Some("INV-"), 2).format(12345), "INV-12345");
        assert_eq!(spec(None, 6).format(1), "000001");
    }

    #[test]
    fn defaults_come_from_the_spec() {
        let parsed: AutoNumberSpec = serde_json::from_str("{}").unwrap();
        assert_eq!((parsed.padding, parsed.start_value), (6, 1));
    }
}
