//! Acting as another user needs a superset of their rights (kn-dev spec p3/06 C17 (c); p3/02 C7,
//! p3/01 C16). A row whose `runAs` names a user other than the writer starts runs that act with
//! that user's permissions, so every write that leaves such a `runAs` (a create, a change of
//! `runAs`, an activation, any other edit) needs the writer's profile to give every system
//! permission, object grant and field grant the target's profile gives in the tenant's compiled
//! bundle (spec p2/14). The same profile always passes; record-level access (ownership, sharing)
//! is not compared. Otherwise the write is `400 runAsNotPermitted` at `runAs`.
//!
//! Bound by `kn_core::wiring` on each config type with a `runAs` (a user's email). A PAT applying
//! a plan is an `Actor::User`, so it is checked as its user. A package write (`Actor::Platform`)
//! and a platform administrator are not tenant profiles and are not compared.
//!
//! [`RetryCovered`] applies the same comparison to a flow-run retry (kn-dev spec p3/03 C13): the
//! new run acts as the original run's actor, so a caller who is not that actor needs a superset
//! of their grants, else `403 RUN_AS_NOT_PERMITTED`.

use std::sync::Arc;

use core_metadata::hooks::{HookContext, HooksBuilder, StoredRead, Trigger, ValidatorHook};
use core_metadata::store::{self, Record, Tx};
use core_metadata::{Actor, FieldError, WriteError};
use core_model::Collection;
use futures::FutureExt as _;
use futures::future::BoxFuture;
use kn_db::TenantId;
use serde_json::Value;
use uuid::Uuid;

use crate::access::Action;
use crate::compiler::{Input, ProfileInput, grants_action};
use crate::runtime::TenantAuthorization;

/// The hook name in the binding snapshot.
pub const NAME: &str = "run-as-covered";

/// `400`: the writer's grants do not include the run-as user's.
pub const RUN_AS_NOT_PERMITTED: &str = "runAsNotPermitted";

/// The attribute that names the user, by email.
const RUN_AS: &str = "runAs";

/// The retry check's hook name in the binding snapshot.
pub const RETRY_NAME: &str = "retry-actor-covered";

/// `403`: a retry of another user's run by a caller without their grants (spec p3/03 C13).
pub const RETRY_NOT_PERMITTED: &str = "RUN_AS_NOT_PERMITTED";

/// The `flow-runs` collection.
const FLOW_RUNS: &str = "flow-runs";

/// The check of spec p3/06 C17 (c) on the collections it is bound to.
#[derive(Debug)]
pub struct RunAsCovered(Arc<TenantAuthorization>);

impl RunAsCovered {
    /// Binds the check on each of `collections`.
    pub fn bind(builder: HooksBuilder, authorization: &Arc<TenantAuthorization>, collections: &[&str]) -> HooksBuilder {
        let hook = Arc::new(Self(authorization.clone()));
        collections.iter().fold(builder, |builder, collection| {
            builder.validator(collection, NAME, hook.clone())
        })
    }
}

/// Whether `writer` gives every grant `target` gives in `input`: its system permissions, every
/// collection action it allows (an object grant, or a permission that grants the action, as the
/// bundle compiles them), and each field at least as visible.
pub fn covers(input: &Input, writer: &ProfileInput, target: &ProfileInput) -> bool {
    let allows =
        |profile: &ProfileInput, collection, action| grants_action(profile, &input.catalog, collection, action, false);
    let objects = input.collections.iter().all(|collection| {
        Action::ALL
            .into_iter()
            .all(|action| !allows(target, collection, action) || allows(writer, collection, action))
    });
    // A field outside both sets is visible, so only the writer's restricted fields can fall short.
    let fields = writer
        .hidden_fields
        .iter()
        .chain(&writer.read_only_fields)
        .all(|field| visibility(writer, field) >= visibility(target, field));
    target.permissions.is_subset(&writer.permissions) && objects && fields
}

/// A field's visibility for `profile`, ordered: hidden, read only, visible.
fn visibility(profile: &ProfileInput, field: &Uuid) -> u8 {
    if profile.hidden_fields.contains(field) {
        0
    } else if profile.read_only_fields.contains(field) {
        1
    } else {
        2
    }
}

/// The `profileId` of a `users` row.
fn profile_of(user: &Record) -> Option<Uuid> {
    user.get("profileId")
        .and_then(Value::as_str)
        .and_then(|id| Uuid::parse_str(id).ok())
}

/// Whether the user `writer` holds every grant of the `users` row `target`: the same profile
/// always does; otherwise [`covers`] compares the two in the tenant's compiled bundle.
pub async fn holds(
    authorization: &TenantAuthorization,
    context: HookContext<'_>,
    tx: &mut Tx<'_, '_>,
    tenant: TenantId,
    writer: Uuid,
    target: &Record,
) -> Result<bool, WriteError> {
    holds_profiles(authorization, context, tx, tenant, writer, &[profile_of(target)]).await
}

/// Whether the user `writer` holds every grant of each of `targets`' profiles (kn-dev spec p9/06
/// R5, R15): a profile equal to the writer's always does; every other is compared with
/// [`covers`] in the tenant's compiled bundle. A `None` target is the empty profile.
pub async fn holds_profiles(
    authorization: &TenantAuthorization,
    context: HookContext<'_>,
    tx: &mut Tx<'_, '_>,
    tenant: TenantId,
    writer: Uuid,
    targets: &[Option<Uuid>],
) -> Result<bool, WriteError> {
    let users = context
        .registry
        .get("users")
        .ok_or_else(|| WriteError::Internal("the registry has no users".into()))?;
    let writer = store::find(tx, users, writer, false).await?;
    let writer_profile = writer.as_ref().and_then(profile_of);
    let others: Vec<Option<Uuid>> = targets
        .iter()
        .copied()
        .filter(|target| writer_profile.is_none() || *target != writer_profile)
        .collect();
    if others.is_empty() {
        return Ok(true);
    }
    authorization
        .with_input(tenant, |input| {
            let profile = |id: Option<Uuid>| id.and_then(|id| input.profiles.get(&id)).cloned().unwrap_or_default();
            let writer = profile(writer_profile);
            others.iter().all(|target| covers(input, &writer, &profile(*target)))
        })
        .ok_or_else(|| WriteError::Unavailable {
            code: "DATABASE_BUSY",
            detail: "Authorization is converging; retry shortly".into(),
            retry_after_secs: 1,
        })
}

impl ValidatorHook for RunAsCovered {
    fn validate<'a>(
        &'a self,
        context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        _before: Option<&'a Record>,
        after: &'a Record,
    ) -> BoxFuture<'a, Result<Vec<FieldError>, WriteError>> {
        async move {
            let Some(email) = after.get(RUN_AS).and_then(Value::as_str) else {
                return Ok(Vec::new());
            };
            let Actor::User { tenant_id, user_id, .. } = context.actor else {
                return Ok(Vec::new());
            };
            let users = context
                .registry
                .get("users")
                .ok_or_else(|| WriteError::Internal("the registry has no users".into()))?;
            let Some(target) = store::find_by(tx, users, "email", &Value::String(email.to_owned()))
                .await?
                .into_iter()
                .next()
            else {
                // A user that does not exist is the row's own `reference` check.
                return Ok(Vec::new());
            };
            if target.get("id").and_then(Value::as_str) == Some(user_id.to_string().as_str()) {
                return Ok(Vec::new());
            }
            // Kn-dev spec p9/06 R15: `runAs` may act through any assignment its user holds, so the
            // writer covers each one's profile, the root's included.
            let mut profiles: Vec<Option<Uuid>> = vec![profile_of(&target)];
            if let Some(id) = target
                .get("id")
                .and_then(Value::as_str)
                .and_then(|id| Uuid::parse_str(id).ok())
            {
                profiles.extend(
                    core_metadata::flows::assignment_profiles(tx, id)
                        .await?
                        .into_iter()
                        .map(Some),
                );
            }
            profiles.sort();
            profiles.dedup();
            let covered = holds_profiles(&self.0, context, tx, *tenant_id, *user_id, &profiles).await?;
            Ok(if covered {
                Vec::new()
            } else {
                vec![FieldError::new(
                    RUN_AS,
                    RUN_AS_NOT_PERMITTED,
                    "Your profile does not give every permission the run-as user's profile gives",
                )]
            })
        }
        .boxed()
    }

    fn reads(&self, collection: &Collection) -> Vec<StoredRead> {
        // `after` holds the stored `runAs` on an edit that does not send it; the target and the
        // writer are read for their profiles.
        [Trigger::AnyCreate, Trigger::AnyUpdate]
            .iter()
            .flat_map(|trigger| {
                let mut reads = StoredRead::each(trigger, collection.name(), &[RUN_AS]);
                reads.extend(StoredRead::each(trigger, "users", &["email", "profileId"]));
                reads
            })
            .collect()
    }
}

/// The check of spec p3/03 C13 on `flow-runs`: a retry whose run acts as another user (the
/// `actor` the retry copied from the original run) needs the caller to hold that user's grants.
/// A launch acts as its caller and is not compared.
#[derive(Debug)]
pub struct RetryCovered(Arc<TenantAuthorization>);

impl RetryCovered {
    /// Binds the check on `flow-runs`.
    pub fn bind(builder: HooksBuilder, authorization: &Arc<TenantAuthorization>) -> HooksBuilder {
        builder.validator(FLOW_RUNS, RETRY_NAME, Arc::new(Self(authorization.clone())))
    }
}

impl ValidatorHook for RetryCovered {
    fn validate<'a>(
        &'a self,
        context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        before: Option<&'a Record>,
        after: &'a Record,
    ) -> BoxFuture<'a, Result<Vec<FieldError>, WriteError>> {
        async move {
            let retry = before.is_none() && after.get("retryOf").is_some_and(|r| !r.is_null());
            let Actor::User { tenant_id, user_id, .. } = context.actor else {
                return Ok(Vec::new());
            };
            let actor = after
                .get("actor")
                .and_then(Value::as_str)
                .and_then(|id| Uuid::parse_str(id).ok());
            let Some(actor) = actor.filter(|actor| retry && actor != user_id) else {
                return Ok(Vec::new());
            };
            let users = context
                .registry
                .get("users")
                .ok_or_else(|| WriteError::Internal("the registry has no users".into()))?;
            // A deleted actor has no grants left to exceed; the run then acts as nobody.
            let Some(target) = store::find(tx, users, actor, false).await? else {
                return Ok(Vec::new());
            };
            // Kn-dev spec p9/06 R5: the run acted through its stored assignment, so the retry is
            // compared with that assignment's profile; without one, the actor's root profile.
            let stored = after
                .get("orgAssignment")
                .and_then(Value::as_str)
                .and_then(|id| Uuid::parse_str(id).ok());
            let profile = match stored {
                Some(id) => core_metadata::flows::assignment_profile(tx, id).await?,
                None => None,
            };
            let profiles = [profile.or_else(|| profile_of(&target))];
            if holds_profiles(&self.0, context, tx, *tenant_id, *user_id, &profiles).await? {
                return Ok(Vec::new());
            }
            Err(WriteError::Refused {
                code: RETRY_NOT_PERMITTED,
                detail: "Your profile does not give every permission the run's actor's profile gives".into(),
            })
        }
        .boxed()
    }

    fn reads(&self, _collection: &Collection) -> Vec<StoredRead> {
        // The retried run's actor (copied by the launch hook) and both users' profiles.
        let mut reads = StoredRead::each(&Trigger::AnyCreate, FLOW_RUNS, &["actor", "retryOf", "orgAssignment"]);
        reads.extend(StoredRead::each(&Trigger::AnyCreate, "users", &["profileId"]));
        reads
    }
}

#[cfg(test)]
mod tests;
