//! The `org-node-email-domains` hooks (R1–R8, R23, R32), the `org-nodes` delete guard (R7), the
//! `auth-methods` delete guard (R23) and the `tenants` decommission effect (R33).
//!
//! - `org-node-email-domain-input` (stage 1a): a body carries only `domain`, `signInMethod` and
//!   `orgNode`; every other attribute is the server's, `400 readOnly` (R5).
//! - `org-node-email-domain-shape` (normalize): R2's domain, folded to lower case, `400
//!   invalidHost` or `400 required` at `/data/attributes/domain`; R3's `400 required` at
//!   `/data/relationships/orgNode`; an empty `signInMethod` is none.
//! - `org-node-email-domain-add` (defaults, a create): R2's `400 reservedHost`, R3's one row per
//!   domain (`409 CONFLICT`, `meta.id`), R8's daily adds (`409 QUOTA_EXCEEDED`), then the proof
//!   (R9).
//! - `org-node-email-domain-method` (validator): R23's `reference`, `signInMethodKind` and
//!   `signInMethodNotAbove`, on a create and on a change of `signInMethod` or `orgNode` (R5).
//! - `org-node-email-domain-events` (effect, delete prepare): R32's `added`, `moved` and
//!   `removed`.
//! - `org-node-email-domains` on `org-nodes` (delete guard): R7's `409 IN_USE`.
//! - `org-node-email-domain-method` on `auth-methods` (delete guard): R23's `409 IN_USE`.

use std::sync::Arc;

use core_metadata::audit;
use core_metadata::error::{FieldError, WriteError};
use core_metadata::hooks::{
    Access, AccessHook, DefaultsHook, DeleteGuard, EffectHook, HookContext, HooksBuilder, NormalizeHook, StoredRead,
    Trigger, ValidatorHook,
};
use core_metadata::store::{Record, Tx};
use core_model::Collection;
use core_settings::quota::MeterError;
use core_tenancy::domains::host::{self, RESERVED_HOST};
use core_tenancy::domains::proof;
use core_tenancy::email_domains;
use futures::FutureExt as _;
use futures::future::BoxFuture;
use kn_audit::Target;
use kn_audit::details::{OrgNodeEmailDomainAdded, OrgNodeEmailDomainMoved, OrgNodeEmailDomainRemoved};
use kn_outbox::PendingReceipt;
use serde::Serialize;
use serde_json::{Map, Value, json};
use uuid::Uuid;

use super::{ADDS_PER_DAY, EMAIL_DOMAINS, TARGET, store};
use crate::domains::Domains;

/// The stage 1a hook.
pub const INPUT_HOOK: &str = "org-node-email-domain-input";
/// The normalize hook.
pub const SHAPE_HOOK: &str = "org-node-email-domain-shape";
/// The defaults hook.
pub const ADD_HOOK: &str = "org-node-email-domain-add";
/// The validator of R23, and the `auth-methods` delete guard.
pub const METHOD_HOOK: &str = "org-node-email-domain-method";
/// The effect and delete guard.
pub const EVENTS_HOOK: &str = "org-node-email-domain-events";
/// The `org-nodes` delete guard (R7).
pub const NODE_HOOK: &str = "org-node-email-domains";
/// R12: the `org-nodes` delete guard of node-bound providers and methods.
pub const NODE_SIGN_IN_HOOK: &str = "org-node-sign-in-bindings";
/// The `tenants` effect of a decommission (R33).
pub const DECOMMISSION_HOOK: &str = "org-node-email-domain-decommission";
/// The constraint of a server-written attribute (R5).
pub const READ_ONLY: &str = "readOnly";
/// R23: the method is not an `oidc` method.
pub const SIGN_IN_METHOD_KIND: &str = "signInMethodKind";
/// R23: the method's node is below or beside the domain's.
pub const SIGN_IN_METHOD_NOT_ABOVE: &str = "signInMethodNotAbove";
/// The attributes a body may carry.
const WRITABLE: &[&str] = &["domain", "signInMethod", "orgNode", "id", "tenantId"];
/// The most dependants an `IN_USE` answer names.
const DEPENDANTS: i64 = 20;
/// The `auth-methods` collection.
const AUTH_METHODS: &str = "auth-methods";
/// The `oidc-providers` collection.
const OIDC_PROVIDERS: &str = "oidc-providers";
/// The kind R23 asks for.
const OIDC: &str = "oidc";

/// Binds every hook of this module to `builder`.
pub fn bind(builder: HooksBuilder, domains: &Domains) -> HooksBuilder {
    let state = Arc::new(Hooks {
        domains: domains.clone(),
    });
    builder
        .access(EMAIL_DOMAINS, INPUT_HOOK, state.clone())
        .normalize(EMAIL_DOMAINS, SHAPE_HOOK, state.clone())
        .defaults(EMAIL_DOMAINS, ADD_HOOK, state.clone())
        .validator(EMAIL_DOMAINS, METHOD_HOOK, Arc::new(MethodRule))
        .effect(EMAIL_DOMAINS, EVENTS_HOOK, state.clone())
        .delete_guard(EMAIL_DOMAINS, EVENTS_HOOK, state)
        .delete_guard(core_org_tree::NODES, NODE_HOOK, Arc::new(NodeEmailDomains))
        .delete_guard(AUTH_METHODS, METHOD_HOOK, Arc::new(MethodEmailDomains))
        .delete_guard(core_org_tree::NODES, NODE_SIGN_IN_HOOK, Arc::new(NodeSignIn))
        .effect(
            core_model::kernel::TENANTS,
            DECOMMISSION_HOOK,
            Arc::new(Decommission {
                domains: domains.clone(),
            }),
        )
}

struct Hooks {
    domains: Domains,
}

fn internal(e: impl std::fmt::Display) -> WriteError {
    WriteError::Internal(format!("org-node-email-domains: {e}"))
}

fn tenant_tx<'a, 'b, 'db>(tx: &'a mut Tx<'b, 'db>) -> Result<&'a mut kn_db::TenantTx<'db>, WriteError> {
    match tx {
        Tx::Tenant(t) => Ok(t),
        _ => Err(WriteError::Internal(
            "org-node-email-domains are written only in their tenant's transaction".to_owned(),
        )),
    }
}

fn uuid_of(record: &Record, name: &str) -> Option<Uuid> {
    record.get(name)?.as_str().and_then(|s| Uuid::parse_str(s).ok())
}

fn str_of<'a>(record: &'a Record, name: &str) -> &'a str {
    record.get(name).and_then(Value::as_str).unwrap_or_default()
}

fn method_of(record: &Record) -> Option<&str> {
    record
        .get("signInMethod")
        .and_then(Value::as_str)
        .filter(|m| !m.is_empty())
}

async fn audit<D: Serialize>(
    context: HookContext<'_>,
    tx: &mut Tx<'_, '_>,
    event_type: &str,
    id: &str,
    domain: &str,
    details: &D,
) -> Result<PendingReceipt, WriteError> {
    let queue = context
        .emitter
        .audit()
        .ok_or_else(|| internal("the email domain audits need the audit queue"))?;
    let event = audit::builder(event_type, context.actor, context.correlation_id, context.client)
        .target(Some(Target::new(TARGET, id.to_owned(), Some(domain.to_owned()))))
        .details(details)
        .build()
        .map_err(audit::refused)?;
    audit::record(queue, tx, event).await
}

fn in_use(context: &HookContext<'_>, count: i64, ids: &[Uuid], path: &str, what: &str) -> WriteError {
    let dependants: Vec<Value> = ids
        .iter()
        .map(|id| json!({"type": EMAIL_DOMAINS, "key": context.pipeline.wire_id(EMAIL_DOMAINS, id), "path": path}))
        .collect();
    WriteError::Conflict {
        code: "IN_USE",
        detail: format!("The {what} is named by {count} email domains"),
        meta: Map::from_iter([
            ("dependantCount".to_owned(), json!(count)),
            ("dependants".to_owned(), Value::Array(dependants)),
        ]),
    }
}

impl AccessHook for Hooks {
    fn check<'a>(
        &'a self,
        _context: HookContext<'a>,
        _tx: &'a mut Tx<'_, '_>,
        access: Access,
        _stored: Option<&'a Record>,
        body: Option<&'a Record>,
    ) -> BoxFuture<'a, Result<(), WriteError>> {
        async move {
            let Some(body) = body else { return Ok(()) };
            if access == Access::Delete {
                return Ok(());
            }
            let mut refused: Vec<FieldError> = body
                .keys()
                .filter(|name| !WRITABLE.contains(&name.as_str()))
                .map(|name| FieldError::new(name, READ_ONLY, format!("{name} is written by the server")))
                .collect();
            if refused.is_empty() {
                return Ok(());
            }
            refused.sort_by(|a, b| a.field.cmp(&b.field));
            Err(WriteError::Validation(refused))
        }
        .boxed()
    }

    fn reads(&self, _collection: &Collection) -> Vec<StoredRead> {
        Vec::new()
    }
}

impl NormalizeHook for Hooks {
    fn normalize<'a>(
        &'a self,
        _context: HookContext<'a>,
        before: Option<&'a Record>,
        body: &'a mut Record,
    ) -> Result<(), WriteError> {
        // An empty `signInMethod` names no method.
        if body.get("signInMethod").and_then(Value::as_str) == Some("") {
            body.insert("signInMethod".to_owned(), Value::Null);
        }
        let raw = match body.get("domain") {
            Some(Value::String(raw)) => Some(raw.clone()),
            Some(Value::Null) => Some(String::new()),
            Some(_) => {
                return Err(WriteError::field(FieldError::new(
                    "domain",
                    host::INVALID_HOST,
                    host::Refusal::Invalid.detail(),
                )));
            }
            // An update leaves the domain alone; a create needs one.
            None if before.is_some() => None,
            None => Some(String::new()),
        };
        if let Some(raw) = raw {
            let parsed = email_domains::parse(&raw)
                .map_err(|r| WriteError::field(FieldError::new("domain", r.code(), r.detail())))?;
            body.insert("domain".to_owned(), Value::String(parsed));
        }
        // R3: `orgNode` is required, on a create and on a change that clears it.
        let node_missing = match body.get("orgNode") {
            Some(Value::Null) => true,
            Some(_) => false,
            None => before.is_none(),
        };
        if node_missing {
            return Err(WriteError::field(FieldError::new(
                "orgNode",
                host::REQUIRED,
                "An org node is required",
            )));
        }
        Ok(())
    }

    fn reads(&self, _collection: &Collection) -> Vec<StoredRead> {
        Vec::new()
    }
}

impl DefaultsHook for Hooks {
    fn fill<'a>(
        &'a self,
        context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        record: &'a mut Record,
    ) -> BoxFuture<'a, Result<(), WriteError>> {
        async move {
            let domain = str_of(record, "domain").to_owned();
            // R2.
            if self.domains.reserved().refuses(&domain) {
                return Err(WriteError::field(FieldError::new(
                    "domain",
                    RESERVED_HOST,
                    host::Refusal::Reserved.detail(),
                )));
            }
            let t = tenant_tx(tx)?;
            // R3: one row per domain per tenant; another tenant's row never conflicts (C1).
            if let Some(id) = store::by_domain(t, &domain).await.map_err(internal)? {
                return Err(WriteError::Conflict {
                    code: "CONFLICT",
                    detail: "The tenant already has this email domain".to_owned(),
                    meta: Map::from_iter([("id".to_owned(), json!(context.pipeline.wire_id(EMAIL_DOMAINS, id)))]),
                });
            }
            // R8: the daily adds, in the write's transaction (rolled back with it).
            if let Some(meter) = self.domains.meter() {
                match meter.consume(t, ADDS_PER_DAY, 1).await {
                    Ok(_) | Err(MeterError::NotPeriod(_)) => {}
                    Err(MeterError::Exceeded { key, limit, used }) => {
                        return Err(WriteError::Conflict {
                            code: "QUOTA_EXCEEDED",
                            detail: "The tenant's email domain adds for today are used up".to_owned(),
                            meta: Map::from_iter([
                                ("quota".to_owned(), json!(key)),
                                ("limit".to_owned(), json!(limit)),
                                ("used".to_owned(), json!(used)),
                            ]),
                        });
                    }
                    Err(error) => return Err(internal(error)),
                }
            }
            // R9: the proof, a fresh token per row (R11).
            let token = proof::token().map_err(internal)?;
            let record_name = proof::record_name(&self.domains.label(), &domain);
            let now = jiff::Timestamp::now().to_string();
            record.insert("status".to_owned(), json!(proof::Status::Pending.as_str()));
            record.insert("token".to_owned(), json!(token));
            record.insert("recordName".to_owned(), json!(record_name));
            record.insert("statusChangedAt".to_owned(), json!(now));
            Ok(())
        }
        .boxed()
    }

    fn reads(&self, _collection: &Collection) -> Vec<StoredRead> {
        Vec::new()
    }
}

/// R23: `signInMethod` names an `oidc` method whose method node is at or above the domain's node.
struct MethodRule;

impl ValidatorHook for MethodRule {
    fn validate<'a>(
        &'a self,
        _context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        before: Option<&'a Record>,
        after: &'a Record,
    ) -> BoxFuture<'a, Result<Vec<FieldError>, WriteError>> {
        async move {
            let Some(method) = method_of(after) else {
                return Ok(Vec::new());
            };
            let node = uuid_of(after, "orgNode");
            let method_changed = before.is_none_or(|b| method_of(b) != Some(method));
            let node_changed = before.is_some_and(|b| uuid_of(b, "orgNode") != node);
            if !method_changed && !node_changed {
                return Ok(Vec::new());
            }
            // R5: a move that breaks the rule is refused at the relationship; a new method at
            // the attribute.
            let field = if method_changed { "signInMethod" } else { "orgNode" };
            let t = tenant_tx(tx)?;
            let Some((kind, method_node)) = store::method(t, method).await.map_err(internal)? else {
                return Ok(vec![FieldError::new(
                    "signInMethod",
                    "reference",
                    format!("No sign-in method is named '{method}'"),
                )]);
            };
            if kind != OIDC {
                return Ok(vec![FieldError::new(
                    "signInMethod",
                    SIGN_IN_METHOD_KIND,
                    "The sign-in method must be an oidc method",
                )]);
            }
            let (Some(method_node), Some(node)) = (method_node, node) else {
                // A tenant-wide method speaks for every node.
                return Ok(Vec::new());
            };
            if store::at_or_above(t, method_node, node).await.map_err(internal)? {
                return Ok(Vec::new());
            }
            Ok(vec![FieldError::new(
                field,
                SIGN_IN_METHOD_NOT_ABOVE,
                "The sign-in method must be tenant-wide or bound at or above the domain's node",
            )])
        }
        .boxed()
    }

    fn reads(&self, collection: &Collection) -> Vec<StoredRead> {
        StoredRead::each(&Trigger::AnyUpdate, collection.name(), &["signInMethod", "orgNode"])
    }
}

impl EffectHook for Hooks {
    fn after_write<'a>(
        &'a self,
        context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        previous: Option<&'a Record>,
        stored: &'a Record,
    ) -> BoxFuture<'a, Result<Vec<PendingReceipt>, WriteError>> {
        async move {
            let id = str_of(stored, "id").to_owned();
            let domain = str_of(stored, "domain").to_owned();
            let node = uuid_of(stored, "orgNode").ok_or_else(|| internal("an email domain without its node"))?;
            let Some(previous) = previous else {
                let details = OrgNodeEmailDomainAdded {
                    domain: domain.clone(),
                    org_node: node,
                    sign_in_method: method_of(stored).map(str::to_owned),
                };
                return Ok(vec![
                    audit(context, tx, "org-node-email-domain.added", &id, &domain, &details).await?,
                ]);
            };
            let old = uuid_of(previous, "orgNode").ok_or_else(|| internal("an email domain without its node"))?;
            if old == node {
                return Ok(Vec::new());
            }
            let details = OrgNodeEmailDomainMoved {
                domain: domain.clone(),
                old_org_node: old,
                new_org_node: node,
            };
            Ok(vec![
                audit(context, tx, "org-node-email-domain.moved", &id, &domain, &details).await?,
            ])
        }
        .boxed()
    }
}

impl DeleteGuard for Hooks {
    fn check<'a>(
        &'a self,
        _context: HookContext<'a>,
        _tx: &'a mut Tx<'_, '_>,
        _record: &'a Record,
        _confirmed: bool,
    ) -> BoxFuture<'a, Result<(), WriteError>> {
        Box::pin(async { Ok(()) })
    }

    fn reads(&self, collection: &Collection) -> Vec<StoredRead> {
        StoredRead::each(&Trigger::Delete, collection.name(), &["domain", "status"])
    }

    /// R32: `removed`, with the row still read.
    fn prepare<'a>(
        &'a self,
        context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        record: &'a Record,
    ) -> BoxFuture<'a, Result<Vec<PendingReceipt>, WriteError>> {
        async move {
            let id = str_of(record, "id").to_owned();
            let domain = str_of(record, "domain").to_owned();
            let details = OrgNodeEmailDomainRemoved {
                domain: domain.clone(),
                status: str_of(record, "status").to_owned(),
            };
            Ok(vec![
                audit(context, tx, "org-node-email-domain.removed", &id, &domain, &details).await?,
            ])
        }
        .boxed()
    }
}

/// R7: a node an email domain names is kept.
struct NodeEmailDomains;

impl DeleteGuard for NodeEmailDomains {
    fn check<'a>(
        &'a self,
        context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        record: &'a Record,
        _confirmed: bool,
    ) -> BoxFuture<'a, Result<(), WriteError>> {
        async move {
            let Some(node) = uuid_of(record, "id") else {
                return Ok(());
            };
            // A decommission removes email domains first (R33); the foreign key backs this guard.
            let Tx::Tenant(t) = tx else { return Ok(()) };
            let (ids, count) = store::on_node(t, node, DEPENDANTS).await.map_err(internal)?;
            if count == 0 {
                return Ok(());
            }
            Err(in_use(&context, count, &ids, "/orgNode", "node"))
        }
        .boxed()
    }

    fn reads(&self, _collection: &Collection) -> Vec<StoredRead> {
        Vec::new()
    }
}

/// R12: a node a provider or method is bound to is kept (`409 IN_USE`, `meta.dependants` the
/// providers, then the methods, by name at `/orgNodeId`). The foreign keys back this guard; a
/// decommission removes the rows first (R33).
struct NodeSignIn;

impl DeleteGuard for NodeSignIn {
    fn check<'a>(
        &'a self,
        _context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        record: &'a Record,
        _confirmed: bool,
    ) -> BoxFuture<'a, Result<(), WriteError>> {
        async move {
            let Some(node) = uuid_of(record, "id") else {
                return Ok(());
            };
            let Tx::Tenant(t) = tx else { return Ok(()) };
            let (providers, provider_count) = store::bound_to_node(t, true, node, DEPENDANTS)
                .await
                .map_err(internal)?;
            let (methods, method_count) = store::bound_to_node(t, false, node, DEPENDANTS)
                .await
                .map_err(internal)?;
            let count = provider_count + method_count;
            if count == 0 {
                return Ok(());
            }
            let dependants: Vec<Value> = providers
                .iter()
                .map(|name| json!({"type": OIDC_PROVIDERS, "key": name, "path": "/orgNodeId"}))
                .chain(
                    methods
                        .iter()
                        .map(|name| json!({"type": AUTH_METHODS, "key": name, "path": "/orgNodeId"})),
                )
                .take(usize::try_from(DEPENDANTS).unwrap_or(usize::MAX))
                .collect();
            Err(WriteError::Conflict {
                code: "IN_USE",
                detail: format!("The node has {count} sign-in providers or methods bound to it"),
                meta: Map::from_iter([
                    ("dependantCount".to_owned(), json!(count)),
                    ("dependants".to_owned(), Value::Array(dependants)),
                ]),
            })
        }
        .boxed()
    }

    fn reads(&self, _collection: &Collection) -> Vec<StoredRead> {
        Vec::new()
    }
}

/// R23: a method an email domain names is kept. Email domains are data, so the config graph's
/// G2 guard never sees this reference.
struct MethodEmailDomains;

impl DeleteGuard for MethodEmailDomains {
    fn check<'a>(
        &'a self,
        context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        record: &'a Record,
        _confirmed: bool,
    ) -> BoxFuture<'a, Result<(), WriteError>> {
        async move {
            let name = str_of(record, "name");
            if name.is_empty() {
                return Ok(());
            }
            let Tx::Tenant(t) = tx else { return Ok(()) };
            let (ids, count) = store::naming_method(t, name, DEPENDANTS).await.map_err(internal)?;
            if count == 0 {
                return Ok(());
            }
            Err(in_use(&context, count, &ids, "/signInMethod", "sign-in method"))
        }
        .boxed()
    }

    fn reads(&self, collection: &Collection) -> Vec<StoredRead> {
        StoredRead::each(&Trigger::Delete, collection.name(), &["name"])
    }
}

/// R33: a tenant's decommission deletes, before the status commits, its email domains, its node
/// setting values, its node-bound methods and then its node-bound providers, in the tenant's own
/// `TenantTx`; so no `RESTRICT` reference into its nodes is left.
struct Decommission {
    domains: Domains,
}

const DECOMMISSIONED: &str = "DECOMMISSIONED";

impl EffectHook for Decommission {
    fn after_write<'a>(
        &'a self,
        _context: HookContext<'a>,
        _tx: &'a mut Tx<'_, '_>,
        previous: Option<&'a Record>,
        stored: &'a Record,
    ) -> BoxFuture<'a, Result<Vec<PendingReceipt>, WriteError>> {
        async move {
            let now = str_of(stored, "status") == DECOMMISSIONED;
            let before = previous.is_some_and(|p| str_of(p, "status") == DECOMMISSIONED);
            if !now || before {
                return Ok(Vec::new());
            }
            let (Some(db), Some(id)) = (self.domains.db(), uuid_of(stored, "id")) else {
                return Ok(Vec::new());
            };
            if let Some(scope) = self.domains.scope_of(id) {
                let mut t = db
                    .begin_tenant(&scope, kn_db::NodeBinding::root("kn-core:email-domains/decommission"))
                    .await
                    .map_err(internal)?;
                store::decommission(&mut t).await.map_err(internal)?;
                t.commit().await.map_err(internal)?;
            }
            Ok(Vec::new())
        }
        .boxed()
    }
}
