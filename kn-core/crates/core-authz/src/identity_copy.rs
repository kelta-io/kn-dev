//! Who may write identity copy (kn-dev spec p5/02 → Who may write identity copy, C14): a
//! `ui-messages` row of area `identity` (kn-identity's tenant pages), any locale variant of a key
//! kn-identity's package ships, and a `label.auth-methods.*` row (a sign-in method's label) is
//! created, updated and deleted only with `MANAGE_USERS`, the `auth-methods` write permission. The
//! copy sits next to the password field, so who may write it is who may decide how users sign in.
//! `CUSTOMIZE_APPLICATION` alone answers `403 FORBIDDEN`. A PAT applying a plan is checked against
//! its pinned permissions (spec p2/31 R37); a platform writer (a package load, a reset) is not
//! checked.

use std::sync::Arc;

use core_metadata::hooks::{Access, AccessHook, HookContext, HooksBuilder, StoredRead, Trigger};
use core_metadata::store::{Record, Tx};
use core_metadata::ui_messages::{self, UI_MESSAGES};
use core_metadata::{Actor, WriteError};
use core_model::Collection;
use futures::FutureExt as _;
use futures::future::BoxFuture;
use serde_json::Value;

use crate::runtime::TenantAuthorization;

/// The hook name in the binding snapshot.
pub const NAME: &str = "identity-copy-permission";

/// The permission identity copy needs.
pub const MANAGE_USERS: &str = "MANAGE_USERS";

/// The check on `ui-messages`.
#[derive(Debug)]
pub struct IdentityCopy(Arc<TenantAuthorization>);

impl IdentityCopy {
    /// Binds the check on `ui-messages`.
    pub fn bind(builder: HooksBuilder, authorization: &Arc<TenantAuthorization>) -> HooksBuilder {
        builder.access(UI_MESSAGES, NAME, Arc::new(Self(authorization.clone())))
    }
}

fn text<'r>(record: Option<&'r Record>, field: &str) -> Option<&'r str> {
    record.and_then(|r| r.get(field)).and_then(Value::as_str)
}

impl AccessHook for IdentityCopy {
    fn check<'a>(
        &'a self,
        context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        _access: Access,
        stored: Option<&'a Record>,
        body: Option<&'a Record>,
    ) -> BoxFuture<'a, Result<(), WriteError>> {
        async move {
            let Actor::User { user_id, .. } = context.actor else {
                return Ok(());
            };
            let key = text(body, "key").or_else(|| text(stored, "key")).unwrap_or_default();
            let areas = [text(stored, "area"), text(body, "area")];
            let packaged = ui_messages::packaged_areas(context.registry);
            if !ui_messages::is_identity_copy(key, &areas, &packaged) {
                return Ok(());
            }
            let held = crate::trigger_permission::permissions(&self.0, context, tx, *user_id).await?;
            if held.contains(MANAGE_USERS) {
                Ok(())
            } else {
                Err(WriteError::Forbidden(
                    "Insufficient permissions: identity copy needs MANAGE_USERS".into(),
                ))
            }
        }
        .boxed()
    }

    fn reads(&self, _collection: &Collection) -> Vec<StoredRead> {
        // The stored key and area decide an update or a delete; the writer's profile is read.
        [Trigger::AnyUpdate, Trigger::Delete]
            .iter()
            .flat_map(|trigger| {
                let mut reads = StoredRead::each(trigger, UI_MESSAGES, &["area", "key"]);
                reads.extend(StoredRead::each(trigger, "users", &["profileId"]));
                reads
            })
            .chain(StoredRead::each(&Trigger::AnyCreate, "users", &["profileId"]))
            .collect()
    }
}
