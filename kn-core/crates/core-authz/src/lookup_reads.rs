//! A lookup's reads under its author's read scope (kn-dev spec p10/05 R11; a security path: it
//! answers what an author may learn about collections and fields).
//!
//! A formula that calls `LOOKUP` or `LOOKUPREQUIRED` is saved only when its writer can read the
//! table and the result field, as `GET /api/{table}/{id}` would show them: otherwise the save is
//! `400 FORMULA_INVALID` with a `LOOKUP_NOT_READABLE` diagnostic, answered like an unknown table
//! so a field the writer may not read is not confirmed. Packages and the other platform writers
//! are trusted, as everywhere else. The table and field names are the text literals the engine
//! extracts ([`core_formula::Engine::extract_host_refs`]); the same check runs on every write path
//! because it is a validator of the type, plan applies and bundle applies included.

use std::sync::Arc;

use core_formula::{Diagnostic, Engine, HostRef};
use core_metadata::hooks::{HookContext, HooksBuilder, StoredRead, Trigger, ValidatorHook};
use core_metadata::store::{Record, Tx};
use core_metadata::{FieldError, WriteError};
use core_model::Collection;
use futures::FutureExt as _;
use futures::future::BoxFuture;
use serde_json::{Value, json};

use crate::access::{Action, Visibility};
use crate::compiler::Subject;
use crate::runtime::TenantAuthorization;

/// The hook name in the binding snapshot.
pub const NAME: &str = "lookup-reads";

/// The diagnostic code.
pub const LOOKUP_NOT_READABLE: &str = "LOOKUP_NOT_READABLE";

/// The expressions of `record` and the attribute each is saved at.
fn expressions<'a>(collection: &str, record: &'a Record) -> Vec<(&'static str, &'a str)> {
    let mut out = Vec::new();
    if collection == "fields" {
        if let Some(expression) = record
            .get("formula")
            .and_then(|f| f.get("expression"))
            .and_then(Value::as_str)
        {
            out.push(("formula", expression));
        }
        if let Some(expression) = record
            .get("derive")
            .and_then(|f| f.get("expression"))
            .and_then(Value::as_str)
        {
            out.push(("derive", expression));
        }
    } else if let Some(expression) = record.get("errorConditionFormula").and_then(Value::as_str) {
        out.push(("errorConditionFormula", expression));
    }
    out
}

fn converging() -> WriteError {
    WriteError::Unavailable {
        code: "DATABASE_BUSY",
        detail: "Authorization is converging; retry shortly".into(),
        retry_after_secs: 1,
    }
}

/// The hook.
pub struct LookupReads(Arc<TenantAuthorization>);

impl std::fmt::Debug for LookupReads {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LookupReads").finish_non_exhaustive()
    }
}

impl LookupReads {
    /// Binds the hook on the types whose saved expressions can call `LOOKUP`.
    pub fn bind(builder: HooksBuilder, authorization: &Arc<TenantAuthorization>) -> HooksBuilder {
        let hook = Arc::new(Self(authorization.clone()));
        builder
            .validator("fields", NAME, hook.clone())
            .validator("validation-rules", NAME, hook)
    }
}

impl ValidatorHook for LookupReads {
    fn validate<'a>(
        &'a self,
        context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        before: Option<&'a Record>,
        after: &'a Record,
    ) -> BoxFuture<'a, Result<Vec<FieldError>, WriteError>> {
        async move {
            let kind = context.collection.name();
            let old: Vec<&str> = before
                .map(|b| expressions(kind, b).into_iter().map(|(_, e)| e).collect())
                .unwrap_or_default();
            let changed: Vec<(&str, &str)> = expressions(kind, after)
                .into_iter()
                .filter(|(_, expression)| !old.contains(expression))
                .collect();
            if changed.is_empty() {
                return Ok(Vec::new());
            }
            let Tx::Tenant(tenant_tx) = tx else {
                return Ok(Vec::new());
            };
            let Some((principal, stamp)) = crate::records::writer_of(&context, tenant_tx).await? else {
                return Ok(Vec::new());
            };
            let tenant = principal.tenant_id;
            let subject = Subject::User(&principal);
            let engine = Engine::default();
            let limits = core_formula::Limits {
                max_expression_bytes: 1_048_576,
                ..core_formula::Limits::default()
            };
            let mut errors = Vec::new();
            for (attribute, expression) in changed {
                let Ok(refs) = engine.extract_host_refs(expression, limits) else {
                    continue;
                };
                let mut diagnostics = Vec::new();
                for reference in refs {
                    let HostRef::Lookup { table, field, .. } = reference else {
                        continue;
                    };
                    // An unknown table is the formula validator's, not this check's.
                    let Some(target) = self
                        .0
                        .target_decision(tenant, subject, stamp, &table)
                        .ok_or_else(converging)?
                    else {
                        continue;
                    };
                    let decided = self
                        .0
                        .subject_decision(tenant, subject, stamp, &target.collection, Action::Read)
                        .ok_or_else(converging)?;
                    if !decided.read || decided.access.visibility(&field) == Visibility::Hidden {
                        diagnostics.push(Diagnostic {
                            code: LOOKUP_NOT_READABLE.to_owned(),
                            message: format!(
                                "Lookup of '{table}.{field}' needs a table and a field the author can read"
                            ),
                            position: None,
                        });
                    }
                }
                if !diagnostics.is_empty() {
                    let mut error = FieldError::new(attribute, "FORMULA_INVALID", "Formula definition is invalid");
                    error = error.with_meta(serde_json::Map::from_iter([(
                        "diagnostics".to_owned(),
                        json!(diagnostics),
                    )]));
                    errors.push(error);
                }
            }
            Ok(errors)
        }
        .boxed()
    }

    fn reads(&self, collection: &Collection) -> Vec<StoredRead> {
        // `before` holds the stored expression, so an unchanged one asks nothing.
        match collection.name() {
            "fields" => StoredRead::each(&Trigger::AnyUpdate, "fields", &["formula", "derive"]),
            _ => StoredRead::each(&Trigger::AnyUpdate, "validation-rules", &["errorConditionFormula"]),
        }
    }
}
