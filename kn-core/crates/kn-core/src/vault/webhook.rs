//! Webhook secrets (spec p3/14 C2–C5): the `webhook-secret` credential checks, the webhook flow
//! checks that name one, and the verify-only capability `flows.webhook` the receiver calls.
//!
//! - [`FlowSecret`] (stage 8 on `flows`): a webhook flow's `trigger.config.secret` names a
//!   `webhook-secret` credential (`400 reference`); an active one needs it active, set and bound
//!   to this flow (`400 webhookSecretUnavailable`); activating it, changing its `runAs` or naming
//!   another credential needs the secret's setter (`secretUpdatedBy`) to cover the run-as user
//!   (`400 runAsNotPermitted`, spec p3/06 C17). All at `/data/attributes/trigger/config/secret`.
//! - [`SecretRules`] (stage 8 on `credentials`): a secret's key decodes to 24 to 64 bytes
//!   (`400 format` at `secret/key`); setting it or changing `flow` needs the writer to cover the
//!   bound flow's run-as user (`400 runAsNotPermitted` at `secret` or `properties/flow`); while an
//!   active webhook flow names the credential, deactivating it, clearing its secret or changing
//!   `flow` is `409 IN_USE`.
//! - [`SecretInUse`] (a delete guard on `credentials`): a credential a webhook flow names is not
//!   deleted (`409 IN_USE`), as the trigger type's `x-kn-ref` `onDelete: restrict` says.
//! - [`Capability::verify`]: `flows.webhook` (C5). Only a verified delivery sets `lastUsedAt`,
//!   counts `outcome="ok"` and is audited through the tenant read window; a refusal writes
//!   nothing.
//!
//! The trigger's config is a JSON member whose schema depends on its type, so the reference guard
//! cannot see `trigger.config.secret`; these hooks check it explicitly.

use std::sync::Arc;

use core_authz::run_as::{RUN_AS_NOT_PERMITTED, holds};
use core_authz::runtime::TenantAuthorization;
use core_flows::webhooks::SECRET_TYPE;
use core_flows::webhooks::signature::Delivery;
use core_metadata::guards::references::{IN_USE, REFERENCE};
use core_metadata::hooks::{DeleteGuard, HookContext, HooksBuilder, StoredRead, Trigger, ValidatorHook};
use core_metadata::store::{self as records, Record, Tx};
use core_metadata::{Actor, FieldError, WriteError};
use core_model::Collection;
use core_outbox::Emitter;
use core_protection::FieldKeys;
use core_protection::vault::VaultScope;
use core_vault::Slot;
use core_vault::capabilities::{self, FLOWS_WEBHOOK, FLOWS_WEBHOOK_CONSUMER, Refusal, Verification};
use futures::FutureExt as _;
use futures::future::BoxFuture;
use kn_audit::details::{Coalescing, VaultCredentialRead};
use kn_audit::{AuditEvent, Target};
use kn_db::{Db, TenantScope, TenantTx};
use kn_outbox::PendingReceipt;
use kn_settings::Settings;
use serde_json::{Map, Value, json};
use uuid::Uuid;

use super::capability::{Metrics, READ_AUDIT_WINDOW};
use super::store::{self, Read, WebhookCredential, Window};
use super::{CREDENTIALS, SECRET, embedded_types};

/// The `flows` collection.
const FLOWS: &str = core_metadata::flows::FLOWS;
/// The flows check's hook name.
pub const FLOW_HOOK: &str = "webhook-flow-secret";
/// The credentials check's hook name.
pub const SECRET_HOOK: &str = "webhook-secret-rules";
/// The credentials delete guard's hook name.
pub const IN_USE_HOOK: &str = "webhook-secret-in-use";
/// `400`: an active webhook flow's credential cannot verify a delivery (C3).
pub const WEBHOOK_SECRET_UNAVAILABLE: &str = "webhookSecretUnavailable";
/// Where the flow's errors point.
const SECRET_POINTER: &str = "trigger/config/secret";
/// The read window's principal (spec p3/15 C12): a delivery's sender is no user.
const PRINCIPAL: &str = "system";

/// Binds the webhook checks: after [`super::bind`]'s hooks and the run-as check.
/// Without the tenant authorization (a test core without Cedar) the run-as checks of C4 are off,
/// as `RunAsCovered` is.
pub fn bind(builder: HooksBuilder, authorization: Option<&Arc<TenantAuthorization>>) -> HooksBuilder {
    builder
        .validator(FLOWS, FLOW_HOOK, Arc::new(FlowSecret(authorization.cloned())))
        .validator(CREDENTIALS, SECRET_HOOK, Arc::new(SecretRules(authorization.cloned())))
        .delete_guard(CREDENTIALS, IN_USE_HOOK, Arc::new(SecretInUse))
}

fn text<'r>(record: &'r Record, name: &str) -> Option<&'r str> {
    record.get(name).and_then(Value::as_str)
}

fn active(record: &Record) -> bool {
    record.get("active").and_then(Value::as_bool).unwrap_or(false)
}

/// The credential a webhook trigger names; `None` for any other trigger.
fn named_secret(record: &Record) -> Option<&str> {
    let trigger = record.get("trigger")?;
    if trigger.get("type").and_then(Value::as_str) != Some(core_flows::webhooks::TRIGGER_TYPE) {
        return None;
    }
    trigger.pointer("/config/secret").and_then(Value::as_str)
}

/// The normalized `flow` a `webhook-secret` binds (exact: the flow-name grammar has no case).
fn bound_flow(properties: &Value) -> Option<&str> {
    properties.get("flow").and_then(Value::as_str)
}

fn tenant_of(tx: &Tx<'_, '_>) -> Result<kn_db::TenantId, WriteError> {
    tx.tenant()
        .ok_or_else(|| WriteError::Internal("a webhook check needs a tenant transaction".into()))
}

/// The `users` row of `email`, for its profile.
async fn user_by_email(
    context: &HookContext<'_>,
    tx: &mut Tx<'_, '_>,
    email: &str,
) -> Result<Option<Record>, WriteError> {
    let users = context
        .registry
        .get("users")
        .ok_or_else(|| WriteError::Internal("the registry has no users".into()))?;
    Ok(records::find_by(tx, users, "email", &Value::String(email.to_owned()))
        .await?
        .into_iter()
        .next())
}

/// Whether the user `holder` covers the run-as user `email` (spec p3/06 C17): the same user or
/// profile always does; a missing holder never does; a missing run-as user is the flow's own
/// `reference` check; without the tenant authorization nothing is checked.
async fn covers_run_as(
    authorization: Option<&TenantAuthorization>,
    context: HookContext<'_>,
    tx: &mut Tx<'_, '_>,
    holder: Option<Uuid>,
    email: &str,
) -> Result<bool, WriteError> {
    let Some(authorization) = authorization else {
        return Ok(true);
    };
    let tenant = tenant_of(tx)?;
    let Some(target) = user_by_email(&context, tx, email).await? else {
        return Ok(true);
    };
    let Some(holder) = holder else {
        return Ok(false);
    };
    if text(&target, "id") == Some(holder.to_string().as_str()) {
        return Ok(true);
    }
    holds(authorization, context, tx, tenant, holder, &target).await
}

/// C3, C4 on `flows`: see the module docs.
#[derive(Debug)]
pub struct FlowSecret(Option<Arc<TenantAuthorization>>);

impl ValidatorHook for FlowSecret {
    fn validate<'a>(
        &'a self,
        context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        before: Option<&'a Record>,
        after: &'a Record,
    ) -> BoxFuture<'a, Result<Vec<FieldError>, WriteError>> {
        async move {
            let Some(secret) = named_secret(after) else {
                return Ok(Vec::new());
            };
            let credential = store::webhook_credential(tx, secret).await?;
            let Some(credential) = credential.filter(|c| c.credential_type == SECRET_TYPE) else {
                return Ok(vec![FieldError::new(
                    SECRET_POINTER,
                    REFERENCE,
                    format!("credentials '{secret}' does not exist or is not a {SECRET_TYPE}"),
                )]);
            };
            if !active(after) {
                return Ok(Vec::new());
            }
            let name = text(after, "name").unwrap_or_default();
            if !credential.active || !credential.secret_set || bound_flow(&credential.properties) != Some(name) {
                return Ok(vec![FieldError::new(
                    SECRET_POINTER,
                    WEBHOOK_SECRET_UNAVAILABLE,
                    "The webhook secret must be active, set and bound to this flow",
                )]);
            }
            let activates = before.is_none_or(|before| !active(before));
            let run_as = text(after, "runAs");
            let rebinds =
                before.is_some_and(|before| text(before, "runAs") != run_as || named_secret(before) != Some(secret));
            if !(activates || rebinds) {
                return Ok(Vec::new());
            }
            let Some(run_as) = run_as else {
                // A webhook flow without a run-as user is the flow rules' `required`.
                return Ok(Vec::new());
            };
            if covers_run_as(self.0.as_deref(), context, tx, credential.secret_updated_by, run_as).await? {
                Ok(Vec::new())
            } else {
                Ok(vec![FieldError::new(
                    SECRET_POINTER,
                    RUN_AS_NOT_PERMITTED,
                    "The webhook secret's setter does not give every permission the run-as user's profile gives",
                )])
            }
        }
        .boxed()
    }

    fn reads(&self, collection: &Collection) -> Vec<StoredRead> {
        // An update compares the stored activation, run-as user and trigger.
        let mut reads = StoredRead::each(
            &Trigger::AnyUpdate,
            collection.name(),
            &["name", "active", "runAs", "trigger"],
        );
        for trigger in [Trigger::AnyCreate, Trigger::AnyUpdate] {
            reads.extend(StoredRead::each(&trigger, "users", &["email", "profileId"]));
        }
        reads
    }
}

/// The supplied secret's `key`, if the write sets one.
fn supplied_key(context: &HookContext<'_>) -> Option<Option<kn_config::Secret<String>>> {
    let input = context.pipeline.input_only(CREDENTIALS)?;
    let value = input.get(SECRET)?;
    let exposed = value.expose();
    if exposed.is_null() {
        return Some(None);
    }
    Some(Some(kn_config::Secret::new(
        exposed
            .get("key")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned(),
    )))
}

/// Whether `key` has the shape of `secretSchema`'s pattern `^whsec_[A-Za-z0-9+/]{32,86}={0,2}$`.
fn has_key_shape(key: &str) -> bool {
    let Some(body) = key.strip_prefix("whsec_") else {
        return false;
    };
    let text = body.trim_end_matches('=');
    let padding = body.len() - text.len();
    padding <= 2
        && (32..=86).contains(&text.len())
        && text
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'+' || b == b'/')
}

fn type_key<'r>(before: Option<&'r Record>, after: &'r Record) -> Option<&'r str> {
    before
        .and_then(|b| text(b, "credentialType"))
        .or_else(|| text(after, "credentialType"))
}

fn properties(record: Option<&Record>) -> Value {
    record
        .and_then(|r| r.get("properties"))
        .filter(|v| !v.is_null())
        .cloned()
        .unwrap_or_else(|| Value::Object(Map::new()))
}

/// `409 IN_USE` naming `flows`, as the reference guard names dependants.
fn in_use(credential: &str, flows: &[String], how: &str) -> WriteError {
    let named: Vec<String> = flows.iter().take(5).map(|f| format!("flows '{f}'")).collect();
    let mut list = named.join(", ");
    if flows.len() > 5 {
        list.push_str(&format!(" and {} more", flows.len() - 5));
    }
    let mut meta = Map::new();
    meta.insert(
        "dependants".into(),
        Value::Array(
            flows
                .iter()
                .take(50)
                .map(|f| json!({"type": "flows", "key": f, "path": "/trigger/config/secret"}))
                .collect(),
        ),
    );
    meta.insert("dependantCount".into(), json!(flows.len()));
    WriteError::Conflict {
        code: IN_USE,
        detail: format!("credentials '{credential}' is used by {list}{how}"),
        meta,
    }
}

/// C2, C3, C4 on `credentials`: see the module docs.
#[derive(Debug)]
pub struct SecretRules(Option<Arc<TenantAuthorization>>);

impl ValidatorHook for SecretRules {
    fn validate<'a>(
        &'a self,
        context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        before: Option<&'a Record>,
        after: &'a Record,
    ) -> BoxFuture<'a, Result<Vec<FieldError>, WriteError>> {
        async move {
            if type_key(before, after) != Some(SECRET_TYPE) {
                return Ok(Vec::new());
            }
            let mut errors = Vec::new();
            let supplied = supplied_key(&context);
            // The schema's pattern answers a key of the wrong shape; this answers one whose
            // base64 does not decode to 24 to 64 bytes.
            if let Some(Some(key)) = &supplied
                && has_key_shape(key.expose())
                && !capabilities::is_webhook_key(key)
            {
                errors.push(FieldError::new(
                    &format!("{SECRET}/key"),
                    "format",
                    "The signing secret must be whsec_ and the base64 of 24 to 64 bytes",
                ));
            }
            let flow_after = bound_flow(&properties(Some(after))).map(str::to_owned);
            let rebinds = before.is_some_and(|before| bound_flow(&properties(Some(before))) != flow_after.as_deref());
            // C3: a credential under an active webhook flow keeps its secret, its flow and its
            // activation; replacing the secret is allowed.
            if let Some(before) = before {
                let deactivates = active(before) && !active(after);
                let clears = matches!(supplied, Some(None));
                if deactivates || clears || rebinds {
                    let name = text(before, "name").unwrap_or_default();
                    let flows = store::webhook_flows_naming(tx, name, true).await?;
                    if !flows.is_empty() {
                        return Err(in_use(name, &flows, " while active; deactivate them first"));
                    }
                }
            }
            // C4: the secret's holder acts as the bound flow's run-as user.
            let sets = matches!(supplied, Some(Some(_)));
            if (sets || rebinds)
                && let Actor::User { user_id, .. } = context.actor
                && let Some(flow) = &flow_after
                && let Some(Some(run_as)) = store::bound_flow_run_as(tx, flow).await?
                && !covers_run_as(self.0.as_deref(), context, tx, Some(*user_id), &run_as).await?
            {
                let pointer = if rebinds { "properties/flow" } else { SECRET };
                errors.push(FieldError::new(
                    pointer,
                    RUN_AS_NOT_PERMITTED,
                    "Your profile does not give every permission the bound flow's run-as user's profile gives",
                ));
            }
            Ok(errors)
        }
        .boxed()
    }

    fn reads(&self, collection: &Collection) -> Vec<StoredRead> {
        // Rebinding (`properties`) compares the stored flow, reads the bound flow's run-as user
        // and that user's profile, and looks for active webhook flows naming the credential;
        // deactivating (`active`) looks for those flows. A secret is no field, so its write
        // declares nothing: the check answers only whether the writer covers the run-as user.
        let properties = Trigger::Field("properties".to_owned());
        let active = Trigger::Field("active".to_owned());
        let mut reads = StoredRead::each(
            &properties,
            collection.name(),
            &["name", "credentialType", "properties"],
        );
        reads.extend(StoredRead::each(&properties, "users", &["email", "profileId"]));
        reads.extend(StoredRead::each(
            &properties,
            FLOWS,
            &["name", "active", "trigger", "runAs"],
        ));
        reads.extend(StoredRead::each(
            &active,
            collection.name(),
            &["name", "credentialType", "active"],
        ));
        reads.extend(StoredRead::each(&active, FLOWS, &["name", "active", "trigger"]));
        reads
    }
}

/// The delete guard of a credential a webhook flow names.
#[derive(Debug)]
pub struct SecretInUse;

impl DeleteGuard for SecretInUse {
    fn check<'a>(
        &'a self,
        _context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        record: &'a Record,
        _confirmed: bool,
    ) -> BoxFuture<'a, Result<(), WriteError>> {
        async move {
            let name = text(record, "name").unwrap_or_default();
            let flows = store::webhook_flows_naming(tx, name, false).await?;
            if flows.is_empty() {
                Ok(())
            } else {
                Err(in_use(name, &flows, ""))
            }
        }
        .boxed()
    }

    fn reads(&self, collection: &Collection) -> Vec<StoredRead> {
        // As the reference guard declares a `restrict` edge: the item's key and the dependants'.
        let mut reads = vec![StoredRead::new(Trigger::Delete, collection.name(), "name")];
        reads.extend(StoredRead::each(&Trigger::Delete, FLOWS, &["name", "trigger"]));
        reads
    }
}

/// What `flows.webhook` answered, for the receiver's counter and its warning.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    /// Verified with the credential `id`: recorded. The run starts only while the flow's row
    /// still names that credential (C8, C4: a registry that has not followed a change of the
    /// flow never lets an earlier secret act as a later run-as user).
    Verified(Uuid),
    /// The secret opened and no signature matched: nothing written.
    Signature,
    /// The credential could not verify (C13's `secret_unavailable`): the reason, for the log.
    Unavailable(&'static str),
}

/// The verify-only capability `flows.webhook` (C5) and its tenant read windows.
#[derive(Clone)]
pub struct Capability {
    db: Db,
    settings: Settings,
    emitter: Emitter,
    keys: Arc<FieldKeys>,
    metrics: Metrics,
}

impl std::fmt::Debug for Capability {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Capability").finish_non_exhaustive()
    }
}

/// The checks of C5 on the credential row before the secret is opened.
fn usable<'c>(flow: &str, credential: Option<&'c WebhookCredential>) -> Result<&'c WebhookCredential, &'static str> {
    let credential = credential.ok_or("the flow's credential does not exist")?;
    if credential.credential_type != SECRET_TYPE {
        return Err("the flow's credential is not a webhook-secret");
    }
    if !credential.active {
        return Err("the flow's credential is inactive");
    }
    if bound_flow(&credential.properties) != Some(flow) {
        return Err("the flow's credential is bound to another flow");
    }
    if !credential.secret_set {
        return Err("the flow's credential has no secret");
    }
    Ok(credential)
}

impl Capability {
    /// Its windows past their deadline are closed by `config_git::close_windows`, which closes
    /// every tenant credential's (spec p3/15 C12).
    pub fn new(db: Db, settings: Settings, emitter: Emitter, keys: Arc<FieldKeys>) -> Self {
        Self {
            db,
            settings,
            emitter,
            keys,
            metrics: Metrics::global(),
        }
    }

    /// `verify(flow, delivery, body)`: opens the credential `secret` (the flow's own
    /// `trigger.config.secret`) of type `webhook-secret`, active, bound to `flow`, and checks the
    /// delivery's signatures. Only [`Verdict::Verified`] writes.
    pub async fn verify(
        &self,
        tenant: &TenantScope,
        flow: &str,
        secret: &str,
        delivery: &Delivery,
        body: &[u8],
    ) -> Result<Verdict, kn_service::BoxError> {
        let mut tx = self
            .db
            .begin_tenant(tenant, kn_db::NodeBinding::root("kn-core:vault/webhook"))
            .await?;
        let credential = store::webhook_credential(&mut Tx::Tenant(&mut tx), secret).await?;
        let credential = match usable(flow, credential.as_ref()) {
            Ok(credential) => credential.clone(),
            Err(reason) => {
                self.metrics.count(FLOWS_WEBHOOK, "refused");
                return Ok(Verdict::Unavailable(reason));
            }
        };
        let Some(envelope) = store::tenant_envelope(&mut tx, credential.id).await? else {
            self.metrics.count(FLOWS_WEBHOOK, "refused");
            return Ok(Verdict::Unavailable("the flow's credential has no secret"));
        };
        let binding = embedded_types()
            .get(SECRET_TYPE)
            .and_then(|kind| kind.binding_digest(&credential.properties));
        let Some(binding) = binding else {
            self.metrics.count(FLOWS_WEBHOOK, "refused");
            return Ok(Verdict::Unavailable("the credential's binding does not normalize"));
        };
        let slot = Slot {
            scope: VaultScope::Tenant(tenant.id().as_uuid()),
            credential: credential.id,
            credential_type: SECRET_TYPE,
            binding,
        };
        match capabilities::flows_webhook(&self.keys, &slot, &envelope, delivery, body).await {
            Verification::Verified => {}
            Verification::Refused(refusal) => {
                // Nothing is written: the transaction only read.
                tx.rollback().await?;
                self.metrics.count(FLOWS_WEBHOOK, "refused");
                return Ok(match refusal {
                    Refusal::Signature => Verdict::Signature,
                    Refusal::Unavailable(reason) => Verdict::Unavailable(reason),
                });
            }
        }
        self.record(tx, &credential).await?;
        self.metrics.count(FLOWS_WEBHOOK, "ok");
        Ok(Verdict::Verified(credential.id))
    }

    /// A verified read (C5, spec p3/05 C13, C19): `lastUsedAt` at most once a minute, the read
    /// window (principal `system`) and its audit entries.
    async fn record(&self, mut tx: TenantTx<'_>, credential: &WebhookCredential) -> Result<(), kn_service::BoxError> {
        let view = match self.settings.tenant(tx.tenant()).await {
            Ok(view) => view,
            Err(_) => self.settings.platform(),
        };
        let seconds = view.u64_or(READ_AUDIT_WINDOW, 3600).clamp(60, 86_400);
        store::mark_used(&mut Tx::Tenant(&mut tx), credential.id).await?;
        let (closed, read) = store::tenant_read_window(
            &mut tx,
            credential.id,
            &credential.name,
            FLOWS_WEBHOOK,
            FLOWS_WEBHOOK_CONSUMER,
            PRINCIPAL,
            seconds,
        )
        .await?;
        let mut pending = Vec::new();
        if let Some(closed) = closed {
            pending.push(close_event(&self.emitter, &mut tx, &closed).await?);
        }
        if let Read::Opened(opened) = read {
            pending.push(open_event(&self.emitter, &mut tx, &opened).await?);
        }
        self.emitter.outbox().commit(tx, pending).await?;
        Ok(())
    }
}

fn target(window: &Window) -> Option<Target> {
    Some(Target::new(
        "credential",
        window.credential.to_string(),
        Some(window.name.clone()),
    ))
}

async fn enqueue(
    emitter: &Emitter,
    tx: &mut TenantTx<'_>,
    event: kn_audit::AuditEventBuilder,
) -> Result<PendingReceipt, kn_service::BoxError> {
    let queue = emitter.audit().ok_or("the vault needs the audit queue")?;
    Ok(kn_audit::enqueue(queue, tx, event.build()?).await?)
}

/// The first `vault-credential.read` entry of `window`.
async fn open_event(
    emitter: &Emitter,
    tx: &mut TenantTx<'_>,
    window: &Window,
) -> Result<PendingReceipt, kn_service::BoxError> {
    let details = VaultCredentialRead {
        capability: window.capability.clone(),
        consumer: window.consumer.clone(),
        tenant_module: None,
        module_id: None,
        purpose: None,
        coalescing: Coalescing::first(window.id, window.ends_at.clone(), false),
        repeats: None,
    };
    let event = AuditEvent::builder("vault-credential.read")
        .id(window.first_event)
        .actor(kn_audit::Actor::system())
        .target(target(window))
        .details(&details);
    enqueue(emitter, tx, event).await
}

/// The closed entry of `window`: always written, `repeats` `0` included (spec p2/11).
async fn close_event(
    emitter: &Emitter,
    tx: &mut TenantTx<'_>,
    window: &Window,
) -> Result<PendingReceipt, kn_service::BoxError> {
    let details = VaultCredentialRead {
        capability: window.capability.clone(),
        consumer: window.consumer.clone(),
        tenant_module: None,
        module_id: None,
        purpose: None,
        coalescing: Coalescing::closed(window.id, window.ends_at.clone(), window.first_event, false),
        repeats: Some(u64::try_from(window.repeats).unwrap_or(0)),
    };
    let event = AuditEvent::builder("vault-credential.read")
        .actor(kn_audit::Actor::system())
        .target(target(window))
        .details(&details);
    enqueue(emitter, tx, event).await
}

#[cfg(test)]
mod tests {
    use super::*;

    fn credential(kind: &str, active: bool, flow: &str, set: bool) -> WebhookCredential {
        WebhookCredential {
            id: Uuid::nil(),
            name: "orders-secret".into(),
            credential_type: kind.into(),
            active,
            properties: json!({"flow": flow}),
            secret_set: set,
            secret_updated_by: None,
        }
    }

    #[test]
    fn the_key_shape_is_the_schemas_pattern() {
        assert!(has_key_shape(&format!("whsec_{}", "A".repeat(32))));
        assert!(has_key_shape(&format!("whsec_{}==", "A".repeat(86))));
        assert!(!has_key_shape(&format!("whsec_{}", "A".repeat(31))));
        assert!(!has_key_shape(&format!("whsec_{}", "A".repeat(87))));
        assert!(!has_key_shape(&format!("whsec_{}===", "A".repeat(40))));
        assert!(!has_key_shape(&format!("whsk_{}", "A".repeat(40))));
        assert!(!has_key_shape(&format!("whsec_{}-", "A".repeat(40))));
    }

    #[test]
    fn the_capability_refuses_any_other_credential() {
        assert!(usable("orders", Some(&credential(SECRET_TYPE, true, "orders", true))).is_ok());
        for refused in [
            None,
            Some(credential("github-token", true, "orders", true)),
            Some(credential(SECRET_TYPE, false, "orders", true)),
            Some(credential(SECRET_TYPE, true, "invoices", true)),
            Some(credential(SECRET_TYPE, true, "orders", false)),
        ] {
            assert!(usable("orders", refused.as_ref()).is_err(), "{refused:?}");
        }
    }
}
