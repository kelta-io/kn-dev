//! The `org-node-domains` hooks (R1–R8, R36) and the `org-nodes` delete guard (R7).
//!
//! - `org-node-domain-input` (stage 1a): a body carries only `host` and `orgNode`; every other
//!   attribute is the server's, `400 readOnly` (R5).
//! - `org-node-domain-host` (normalize): R1's host, folded to lower case, `400 invalidHost` or
//!   `400 required` at `/data/attributes/host`; R3's `400 required` at
//!   `/data/relationships/orgNode`.
//! - `org-node-domain-add` (defaults, a create): R2's `400 reservedHost`, R3's one row per host
//!   (`409 CONFLICT`, `meta.id`), R8's daily adds (`409 QUOTA_EXCEEDED`), then the proof (R9).
//! - `org-node-domain-events` (effect, delete prepare, delete effect): R5's move of a held host
//!   first, R6's release first, and R36's audits (`removed` in the delete's prepare, with the
//!   row still read).
//! - `org-node-domains` on `org-nodes` (delete guard): R7's `409 IN_USE`.

use std::sync::Arc;

use core_metadata::audit;
use core_metadata::error::{FieldError, WriteError};
use core_metadata::hooks::{
    Access, AccessHook, DefaultsHook, DeleteGuard, EffectHook, HookContext, HooksBuilder, NormalizeHook, StoredRead,
    Trigger,
};
use core_metadata::store::{Record, Tx};
use core_model::Collection;
use core_settings::quota::MeterError;
use core_tenancy::domains::host::{self, RESERVED_HOST};
use core_tenancy::domains::proof;
use futures::FutureExt as _;
use futures::future::BoxFuture;
use kn_audit::Target;
use kn_audit::details::{OrgNodeDomainAdded, OrgNodeDomainMoved, OrgNodeDomainRemoved};
use kn_outbox::PendingReceipt;
use serde::Serialize;
use serde_json::{Map, Value, json};
use uuid::Uuid;

use super::{ADDS_PER_DAY, DOMAINS, Domains, TARGET, move_holding, release, store};

/// The stage 1a hook.
pub const INPUT_HOOK: &str = "org-node-domain-input";
/// The normalize hook.
pub const HOST_HOOK: &str = "org-node-domain-host";
/// The defaults hook.
pub const ADD_HOOK: &str = "org-node-domain-add";
/// The effect, delete guard and delete effect.
pub const EVENTS_HOOK: &str = "org-node-domain-events";
/// The `org-nodes` delete guard (R7).
pub const NODE_HOOK: &str = "org-node-domains";
/// The `ui-routes` validator of R21.
pub const RESERVED_PATH_HOOK: &str = "ui-route-reserved-path";
/// R21's constraint.
pub const RESERVED_PATH: &str = "reservedPath";
/// The `tenants` effect of a decommission (R37).
pub const DECOMMISSION_HOOK: &str = "org-node-domain-decommission";
/// The constraint of a server-written attribute (R5).
pub const READ_ONLY: &str = "readOnly";
/// The attributes a body may carry.
const WRITABLE: &[&str] = &["host", "orgNode", "id", "tenantId"];
/// The most dependants R7's answer names.
const DEPENDANTS: i64 = 20;

/// Binds every hook of this module to `builder`.
pub fn bind(builder: HooksBuilder, domains: &Domains) -> HooksBuilder {
    let state = Arc::new(Hooks {
        domains: domains.clone(),
    });
    builder
        .access(DOMAINS, INPUT_HOOK, state.clone())
        .normalize(DOMAINS, HOST_HOOK, state.clone())
        .defaults(DOMAINS, ADD_HOOK, state.clone())
        .effect(DOMAINS, EVENTS_HOOK, state.clone())
        .delete_guard(DOMAINS, EVENTS_HOOK, state)
        .delete_guard(core_org_tree::NODES, NODE_HOOK, Arc::new(NodeDomains))
        .validator(
            core_model::ui_routes::UI_ROUTES,
            RESERVED_PATH_HOOK,
            Arc::new(ReservedPaths::of_declared()),
        )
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
    WriteError::Internal(format!("org-node-domains: {e}"))
}

fn tenant_tx<'a, 'b, 'db>(tx: &'a mut Tx<'b, 'db>) -> Result<&'a mut kn_db::TenantTx<'db>, WriteError> {
    match tx {
        Tx::Tenant(t) => Ok(t),
        _ => Err(WriteError::Internal(
            "org-node-domains are written only in their tenant's transaction".to_owned(),
        )),
    }
}

fn uuid_of(record: &Record, name: &str) -> Option<Uuid> {
    record.get(name)?.as_str().and_then(|s| Uuid::parse_str(s).ok())
}

fn str_of<'a>(record: &'a Record, name: &str) -> &'a str {
    record.get(name).and_then(Value::as_str).unwrap_or_default()
}

async fn audit<D: Serialize>(
    context: HookContext<'_>,
    tx: &mut Tx<'_, '_>,
    event_type: &str,
    id: &str,
    host: &str,
    details: &D,
) -> Result<PendingReceipt, WriteError> {
    let queue = context
        .emitter
        .audit()
        .ok_or_else(|| internal("the domain audits need the audit queue"))?;
    let event = audit::builder(event_type, context.actor, context.correlation_id, context.client)
        .target(Some(Target::new(TARGET, id.to_owned(), Some(host.to_owned()))))
        .details(details)
        .build()
        .map_err(audit::refused)?;
    audit::record(queue, tx, event).await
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
        let raw = match body.get("host") {
            Some(Value::String(raw)) => raw.clone(),
            Some(Value::Null) => String::new(),
            Some(_) => {
                return Err(WriteError::field(FieldError::new(
                    "host",
                    host::INVALID_HOST,
                    host::Refusal::Invalid.detail(),
                )));
            }
            // An update leaves the host alone; a create needs one.
            None if before.is_some() => return Ok(()),
            None => String::new(),
        };
        let parsed = host::parse(&raw).map_err(|r| WriteError::field(FieldError::new("host", r.code(), r.detail())))?;
        body.insert("host".to_owned(), Value::String(parsed));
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
            let host = str_of(record, "host").to_owned();
            // R2.
            if self.domains.reserved().refuses(&host) {
                return Err(WriteError::field(FieldError::new(
                    "host",
                    RESERVED_HOST,
                    host::Refusal::Reserved.detail(),
                )));
            }
            let t = tenant_tx(tx)?;
            // R3: one row per host per tenant; another tenant's row never conflicts (C2).
            if let Some(id) = store::by_host(t, &host).await.map_err(internal)? {
                return Err(WriteError::Conflict {
                    code: "CONFLICT",
                    detail: "The tenant already has a domain with this host".to_owned(),
                    meta: Map::from_iter([("id".to_owned(), json!(context.pipeline.wire_id(DOMAINS, id)))]),
                });
            }
            // R8: the daily adds, in the write's transaction (rolled back with it).
            if let Some(meter) = self.domains.meter() {
                match meter.consume(t, ADDS_PER_DAY, 1).await {
                    Ok(_) | Err(MeterError::NotPeriod(_)) => {}
                    Err(MeterError::Exceeded { key, limit, used }) => {
                        return Err(WriteError::Conflict {
                            code: "QUOTA_EXCEEDED",
                            detail: "The tenant's custom domain adds for today are used up".to_owned(),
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
            // R9.
            let token = proof::token().map_err(internal)?;
            let record_name = proof::record_name(&self.domains.label(), &host);
            let now = jiff::Timestamp::now().to_string();
            record.insert("status".to_owned(), json!(proof::Status::Pending.as_str()));
            record.insert("token".to_owned(), json!(token));
            record.insert("recordName".to_owned(), json!(record_name));
            record.insert("statusChangedAt".to_owned(), json!(now));
            record.insert("certificateStatus".to_owned(), json!("NONE"));
            Ok(())
        }
        .boxed()
    }

    fn reads(&self, _collection: &Collection) -> Vec<StoredRead> {
        Vec::new()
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
            let host = str_of(stored, "host").to_owned();
            let node = uuid_of(stored, "orgNode").ok_or_else(|| internal("a domain without its node"))?;
            let Some(previous) = previous else {
                let details = OrgNodeDomainAdded {
                    host: host.clone(),
                    org_node: node,
                };
                return Ok(vec![
                    audit(context, tx, "org-node-domain.added", &id, &host, &details).await?,
                ]);
            };
            let old = uuid_of(previous, "orgNode").ok_or_else(|| internal("a domain without its node"))?;
            if old == node {
                return Ok(Vec::new());
            }
            // R5: the holding moves first, in its own labelled transaction.
            let tenant = tx.tenant().ok_or_else(|| internal("a domain write without a tenant"))?;
            let domain = Uuid::parse_str(&id).map_err(internal)?;
            if let Some(db) = self.domains.db() {
                move_holding(db, context.emitter, tenant, domain, node)
                    .await
                    .map_err(internal)?;
            } else if str_of(stored, "status") == proof::Status::Active.as_str() {
                return Err(internal("a held host cannot move without the database"));
            }
            let details = OrgNodeDomainMoved {
                host: host.clone(),
                old_org_node: old,
                new_org_node: node,
            };
            Ok(vec![
                audit(context, tx, "org-node-domain.moved", &id, &host, &details).await?,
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
        StoredRead::each(&Trigger::Delete, collection.name(), &["host", "status"])
    }

    /// R6: the host is released before the row goes. A crash after the release leaves the row,
    /// which R13's job reconciles.
    fn prepare<'a>(
        &'a self,
        context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        record: &'a Record,
    ) -> BoxFuture<'a, Result<Vec<PendingReceipt>, WriteError>> {
        async move {
            let tenant = tx
                .tenant()
                .ok_or_else(|| internal("a domain delete without a tenant"))?;
            let domain = uuid_of(record, "id").ok_or_else(|| internal("a domain without its id"))?;
            match self.domains.db() {
                Some(db) => {
                    release(db, context.emitter, tenant, domain).await.map_err(internal)?;
                }
                None if str_of(record, "status") == proof::Status::Active.as_str() => {
                    return Err(internal("a held host cannot be released without the database"));
                }
                None => {}
            }
            let id = domain.to_string();
            let host = str_of(record, "host").to_owned();
            let details = OrgNodeDomainRemoved {
                host: host.clone(),
                status: str_of(record, "status").to_owned(),
            };
            Ok(vec![
                audit(context, tx, "org-node-domain.removed", &id, &host, &details).await?,
            ])
        }
        .boxed()
    }
}

/// R7: a node a domain names is kept.
struct NodeDomains;

impl DeleteGuard for NodeDomains {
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
            // A platform writer (a decommission) removes domains first (R37); the foreign key
            // backs this guard everywhere.
            let Tx::Tenant(t) = tx else { return Ok(()) };
            let (ids, count) = store::on_node(t, node, DEPENDANTS).await.map_err(internal)?;
            if count == 0 {
                return Ok(());
            }
            let dependants: Vec<Value> = ids
                .iter()
                .map(|id| json!({"type": DOMAINS, "key": context.pipeline.wire_id(DOMAINS, id), "path": "/orgNode"}))
                .collect();
            Err(WriteError::Conflict {
                code: "IN_USE",
                detail: format!("The node is named by {count} custom domains"),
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

/// R37: a tenant's decommission releases every host it holds (R6: the key leaves the vault) and
/// deletes its domains, before the status commits; so R7's `RESTRICT` never blocks a later node
/// removal and no key outlives the tenant. A crash after a release leaves an `ACTIVE` row without
/// its host, which nothing routes to.
struct Decommission {
    domains: Domains,
}

const DECOMMISSIONED: &str = "DECOMMISSIONED";

impl EffectHook for Decommission {
    fn after_write<'a>(
        &'a self,
        context: HookContext<'a>,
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
            let tenant = kn_db::TenantId::from_uuid(id).map_err(internal)?;
            let mut ptx = db
                .begin_platform(core_tenancy::domains::claim::REGISTRY)
                .await
                .map_err(internal)?;
            let held = core_tenancy::domains::claim::holdings_of(&mut ptx, tenant)
                .await
                .map_err(internal)?;
            ptx.commit().await.map_err(internal)?;
            for holding in held {
                release(db, context.emitter, tenant, holding.domain_id)
                    .await
                    .map_err(internal)?;
            }
            if let Some(scope) = self.domains.scope_of(id) {
                let mut t = db
                    .begin_tenant(&scope, kn_db::NodeBinding::root("kn-core:domains/decommission"))
                    .await
                    .map_err(internal)?;
                store::delete_all(&mut t).await.map_err(internal)?;
                t.commit().await.map_err(internal)?;
            }
            Ok(Vec::new())
        }
        .boxed()
    }
}

/// R21: a `ui-routes` path whose first segment is the first literal segment of a `shared` or
/// `refresh` edge route never reaches the tenant on a custom host, so an API writer's is refused
/// (`400 reservedPath` at `/data/attributes/path`). The segments come from the declared route
/// table (`kn_routes::custom_host_reserved_segments`), fixed for the process.
pub struct ReservedPaths {
    segments: std::collections::BTreeSet<String>,
}

impl ReservedPaths {
    /// Over the declared routes files.
    pub fn of_declared() -> Self {
        let routes = crate::edge::declared_routes().unwrap_or_default();
        Self::new(kn_routes::custom_host_reserved_segments(&routes))
    }

    /// Over `segments`.
    pub fn new(segments: std::collections::BTreeSet<String>) -> Self {
        Self { segments }
    }

    /// The refusal of `path`, if any.
    pub fn problem(&self, path: &str) -> Option<FieldError> {
        let first = path.trim_start_matches('/').split('/').next().unwrap_or_default();
        self.segments.contains(first).then(|| {
            FieldError::new(
                "path",
                RESERVED_PATH,
                format!("The first segment '{first}' is reserved on custom hosts"),
            )
        })
    }
}

impl core_metadata::hooks::ValidatorHook for ReservedPaths {
    fn validate<'a>(
        &'a self,
        context: HookContext<'a>,
        _tx: &'a mut Tx<'_, '_>,
        before: Option<&'a Record>,
        after: &'a Record,
    ) -> BoxFuture<'a, Result<Vec<FieldError>, WriteError>> {
        Box::pin(async move {
            let path = str_of(after, "path");
            let unchanged = before.is_some_and(|b| str_of(b, "path") == path);
            if !context.actor.is_api_caller() || unchanged {
                return Ok(Vec::new());
            }
            Ok(self.problem(path).into_iter().collect())
        })
    }

    fn reads(&self, _collection: &Collection) -> Vec<StoredRead> {
        StoredRead::each(&Trigger::AnyUpdate, core_model::ui_routes::UI_ROUTES, &["path"])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reserved_first_segments_are_refused() {
        let declared = ReservedPaths::of_declared();
        assert!(declared.segments.contains("oauth2"), "{:?}", declared.segments);
        assert!(declared.segments.contains("ui"), "{:?}", declared.segments);
        for path in ["/oauth2/token", "/ui/x", "oauth2"] {
            let problem = declared.problem(path).unwrap();
            assert_eq!(problem.code.as_deref(), Some(RESERVED_PATH), "{path}");
            assert_eq!(problem.field.as_deref(), Some("path"));
        }
        for path in ["/", "/app", "/app/views/:view", "/uix", "/portal"] {
            assert!(declared.problem(path).is_none(), "{path}");
        }
    }
}
