//! R5 (kn-dev spec p10/06): an output collection's rows are a calculation's results. Any write to
//! one that is not a calculation run's result row (`Request::calculation`: the chunk's
//! `calculation_call`, as the run's owner) is `403 derivedRow`, whoever the caller is and
//! whatever they hold. A collection no kind names as an output is untouched.

use core_metadata::WriteError;
use core_metadata::apis::DERIVED_ROW;
use core_metadata::hooks::{Access, AccessHook, HookContext, StoredRead};
use core_metadata::store::{Record, Tx};
use core_model::{Collection, Origin};
use futures::future::BoxFuture;

use super::store;

/// The hook bound to every collection.
pub(crate) struct OutputGuard;

/// Its name in the hook table.
pub(crate) const NAME: &str = "calculation-output";

impl AccessHook for OutputGuard {
    fn check<'a>(
        &'a self,
        context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        _: Access,
        _: Option<&'a Record>,
        _: Option<&'a Record>,
    ) -> BoxFuture<'a, Result<(), WriteError>> {
        Box::pin(async move {
            // Only a tenant's own transaction writes a user collection's rows; a platform
            // transaction (a package install) writes content, never a calculation's rows.
            let Tx::Tenant(tx) = tx else {
                return Ok(());
            };
            if context.calculation || context.collection.origin != Origin::User {
                return Ok(());
            }
            if store::is_output(tx, context.collection.name()).await? {
                return Err(WriteError::Refused {
                    code: DERIVED_ROW,
                    detail: "A calculation's result row changes only through its run".to_owned(),
                });
            }
            Ok(())
        })
    }

    fn reads(&self, _: &Collection) -> Vec<StoredRead> {
        Vec::new()
    }
}
