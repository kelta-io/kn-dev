//! `writableBy` on `collections` is package-only (kn-dev spec p4/12 C32). A collection a module's
//! package creates may set `writableBy: module`; then only that module's install principals write
//! its records (core-authz clamps every other grant to read). A tenant cannot set the attribute,
//! and a tenant edit cannot change or clear it: only the package apply of a module does.
//!
//! `writableBy: modules` (kn-dev spec p4/13 C2) belongs to core's own package, on a system
//! collection's definition (`CollectionSpec::writable_by`), and never to a `collections` row: a row
//! that holds it is refused, whoever writes it, module package apply included.

use std::sync::Arc;

use core_model::Collection;
use futures::FutureExt as _;
use futures::future::BoxFuture;
use serde_json::Value;

use crate::error::{FieldError, WriteError};
use crate::hooks::{HookContext, HooksBuilder, StoredRead, ValidatorHook};
use crate::store::{Record, Tx};

/// `400`: `writableBy` was set, changed or cleared outside a module's package apply.
pub const WRITABLE_BY_IMMUTABLE: &str = "WRITABLE_BY_IMMUTABLE";
/// The attribute.
pub const WRITABLE_BY: &str = "writableBy";
/// Its value for a module's own collection.
pub const MODULE: &str = "module";
/// Its value for a core-package collection every module's principals may write (spec p4/13 C2).
pub const MODULES: &str = "modules";

const NAME: &str = "writable-by";
const COLLECTIONS: &str = "collections";

/// Binds the hook of this module.
pub fn bind(builder: HooksBuilder) -> HooksBuilder {
    builder.validator(COLLECTIONS, NAME, Arc::new(WritableByRules))
}

#[derive(Debug)]
struct WritableByRules;

fn value(record: Option<&Record>) -> Option<&str> {
    record?.get(WRITABLE_BY).and_then(Value::as_str)
}

/// The rule: outside a module's package apply (`module_apply` false), the attribute stays what
/// it was, and a new collection has none.
pub fn check(module_apply: bool, before: Option<&Record>, after: &Record) -> Vec<FieldError> {
    // `modules` is never a stored collection's: a user collection only ever has `module`.
    if value(Some(after)) == Some(MODULES) {
        return vec![FieldError::new(
            WRITABLE_BY,
            WRITABLE_BY_IMMUTABLE,
            "Only core's own package declares a collection writable by modules",
        )];
    }
    if module_apply || value(before) == value(Some(after)) {
        return Vec::new();
    }
    vec![FieldError::new(
        WRITABLE_BY,
        WRITABLE_BY_IMMUTABLE,
        "Only a module's package sets who may write a collection's records",
    )]
}

impl ValidatorHook for WritableByRules {
    fn validate<'a>(
        &'a self,
        context: HookContext<'a>,
        _tx: &'a mut Tx<'_, '_>,
        before: Option<&'a Record>,
        after: &'a Record,
    ) -> BoxFuture<'a, Result<Vec<FieldError>, WriteError>> {
        let module_apply = context.pipeline.apply().and_then(|apply| apply.module()).is_some();
        async move { Ok(check(module_apply, before, after)) }.boxed()
    }

    fn reads(&self, _collection: &Collection) -> Vec<StoredRead> {
        // It judges the row written alone.
        Vec::new()
    }
}
