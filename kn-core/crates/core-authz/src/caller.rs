//! The caller of an edge-forwarded request (spec p1/06 → Caller identity contract, C22, C24).
//! Core learns who calls only from the `Kn-Assertion` the edge signs. For every request on a
//! `/{slug}/…` route, in order:
//!
//! 1. verify the assertion (signature, `iss`, `aud`, lifetime, `htm` and `htu` against the
//!    request as forwarded): `401`;
//! 2. resolve the URL's slug through the tenant registry: unknown or not routable is `404`
//!    `TENANT_NOT_FOUND`;
//! 3. require the assertion's `tid` to be that tenant: `401`;
//! 4. on a signed-in route, read the principal by `sub` in that tenant's `TenantTx`: a user who
//!    is missing or not `ACTIVE` is `401`.
//!
//! No header but the verified assertion names a caller; a missing identity is never trusted.

use std::collections::BTreeSet;
use std::sync::Arc;

use core_identity_data::me::Principal;
use core_settings::api::{PrincipalSource, Refusal, RequestHead};
use core_settings::authz;
use core_tenancy::{Tenant, TenantRegistry};
use futures::future::BoxFuture;
use kn_db::Db;
use kn_service::assertion::{Assertion, Verifier};

use core_identity_data::assignments::Bound;

use crate::principal;

/// The status of a user who may call.
const ACTIVE: &str = "ACTIVE";

/// A verified caller.
#[derive(Clone, Debug)]
pub struct Caller {
    /// The URL's tenant (routable).
    pub tenant: Arc<Tenant>,
    /// The principal, on a signed-in route.
    pub principal: Principal,
    /// Credential origin from the verified signed assertion, never inferred from Actor.
    pub amr: Option<kn_service::assertion::Amr>,
    /// The request's client for an audit event: the signed address and the `User-Agent` (spec
    /// p2/11); `None` with no address and no agent.
    pub client: Option<kn_audit::Client>,
    /// The bound node and assignment (kn-dev spec p9/02 R26): the assertion's `nid` and `aid`,
    /// checked live in the request's transaction.
    pub binding: kn_service::assertion::Binding,
}

impl Caller {
    /// The binding a transaction of this caller's request opens with (kn-dev spec p9/03 R39):
    /// the caller's own node, and its assignment for the request's audit events (kn-dev spec
    /// p9/06 R56).
    pub fn node_binding(&self) -> kn_db::NodeBinding {
        let bound = kn_db::NodeBinding::assigned(self.binding.node, self.binding.assignment);
        // Kn-dev spec p9/07 R14: below the root, with the bound user, whose own assignments it
        // reads at every node.
        if self.binding.is_root(self.tenant.id.as_uuid()) {
            bound
        } else {
            bound.with_user(self.principal.user_id)
        }
    }
}

/// The audit `client` of a request: `ip` from the verified assertion, never from a header.
pub fn audit_client(ip: Option<std::net::IpAddr>, head: &RequestHead) -> Option<kn_audit::Client> {
    let agent = head
        .headers
        .get(axum::http::header::USER_AGENT)
        .and_then(|value| value.to_str().ok());
    (ip.is_some() || agent.is_some()).then(|| kn_audit::Client::new(ip, agent))
}

/// Verifies assertions and reads principals.
#[derive(Clone)]
pub struct Authenticator {
    verifier: Arc<Verifier>,
    tenants: TenantRegistry,
    db: Db,
    authorization: Option<Arc<crate::runtime::TenantAuthorization>>,
    settings: Option<kn_settings::Settings>,
}

/// `api.authz-refresh-wait-ms`: how long a request waits for its tenant's authorization
/// bundle to be rebuilt after a config change before it answers `503` (`0` answers at once).
pub const SNAPSHOT_REFRESH_WAIT: &str = core_api::records::AUTHZ_REFRESH_WAIT;

impl std::fmt::Debug for Authenticator {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Authenticator").finish_non_exhaustive()
    }
}

/// The first path segment: the slug of an edge-forwarded request.
fn slug_of(head: &RequestHead) -> &str {
    head.uri.path().trim_start_matches('/').split('/').next().unwrap_or("")
}

impl Authenticator {
    /// Verifies with `verifier` (its audience is this service), resolves slugs with `tenants`
    /// and reads principals from `db`.
    pub fn new(verifier: Verifier, tenants: TenantRegistry, db: Db) -> Self {
        Self {
            verifier: Arc::new(verifier),
            tenants,
            db,
            authorization: None,
            settings: None,
        }
    }

    /// The settings the request-time waits read (`api.authz-refresh-wait-ms`).
    pub fn with_settings(mut self, settings: kn_settings::Settings) -> Self {
        self.settings = Some(settings);
        self
    }

    /// Production current-grant source and request-evidence binding for the settings API.
    pub fn with_authorization(mut self, authorization: Arc<crate::runtime::TenantAuthorization>) -> Self {
        self.authorization = Some(authorization);
        self
    }

    /// The tenant `id`, when it answers requests (`ACTIVE`): a run's (kn-dev spec p3/06 C2).
    pub(crate) fn routable(&self, id: kn_db::TenantId) -> Option<Arc<Tenant>> {
        self.tenants.get(id).filter(|tenant| tenant.is_routable())
    }

    /// The verifier, for the tree gate (kn-dev spec p9/04 R14: it verifies as the handlers do).
    pub(crate) fn verifier(&self) -> Arc<Verifier> {
        Arc::clone(&self.verifier)
    }

    /// Steps 1 to 3: the verified assertion and the URL's routable tenant. A binding below the
    /// tenant's root passes only inside the tree gate's admission of this request (kn-dev spec
    /// p9/04 R15): `403 ORG_NODE_NOT_ENFORCED` on a route mounted without the gate.
    pub fn tenant(&self, head: &RequestHead) -> Result<(Arc<Tenant>, Assertion), Refusal> {
        let assertion = self
            .verifier
            .verify(&head.headers, &head.method, &head.uri)
            .map_err(|error| {
                tracing::debug!(%error, "assertion refused");
                Refusal::Unauthorized
            })?;
        let slug = slug_of(head);
        let tenant = self
            .tenants
            .by_slug(slug)
            .filter(|t| t.is_routable())
            .ok_or_else(|| Refusal::TenantNotFound(slug.to_owned()))?;
        if tenant.id.as_uuid() != assertion.tenant {
            return Err(Refusal::Unauthorized);
        }
        if !crate::tree_gate::admitted(assertion.tenant, &assertion) {
            return Err(Refusal::OrgNodeNotEnforced);
        }
        Ok((tenant, assertion))
    }

    /// The verified assertion and the routable tenant its `tid` names, never the URL's: a public
    /// route whose tenant must come only from the edge's assertion (spec p3/14 C6, the webhook
    /// receiver). A tenant this process does not know, or one that is not routable, is refused
    /// like a bad assertion. A binding below the root passes only inside the tree gate's
    /// admission (kn-dev spec p9/04 R15), as in [`Authenticator::tenant`].
    pub fn asserted_tenant(&self, head: &RequestHead) -> Result<(Arc<Tenant>, Assertion), Refusal> {
        let assertion = self
            .verifier
            .verify(&head.headers, &head.method, &head.uri)
            .map_err(|error| {
                tracing::debug!(%error, "assertion refused");
                Refusal::Unauthorized
            })?;
        let id = kn_db::TenantId::from_uuid(assertion.tenant).map_err(|_| Refusal::Unauthorized)?;
        let tenant = self
            .tenants
            .get(id)
            .filter(|t| t.is_routable())
            .ok_or(Refusal::Unauthorized)?;
        if !crate::tree_gate::admitted(assertion.tenant, &assertion) {
            return Err(Refusal::OrgNodeNotEnforced);
        }
        Ok((tenant, assertion))
    }

    /// Steps 1 to 4: a signed-in caller. A binding below the root reaches here only where the
    /// tree gate admitted it (kn-dev spec p9/04 R14, R15, through [`Authenticator::tenant`]);
    /// [`Caller::node_binding`] names the caller's node.
    pub async fn signed_in(&self, head: &RequestHead) -> Result<Caller, Refusal> {
        let request_head = head;
        let (tenant, assertion) = self.tenant(head)?;
        let user = assertion.subject.ok_or(Refusal::NoCredential)?;
        // Kn-dev spec p9/02 R26: `sub` comes with `nid` and `aid` (the verifier refuses one without
        // both; this keeps it closed).
        let binding = assertion.binding.ok_or(Refusal::Unauthorized)?;
        if let (Some(authorization), Some(settings)) = (&self.authorization, &self.settings) {
            let wait = settings
                .platform()
                .millis_or(SNAPSHOT_REFRESH_WAIT, std::time::Duration::from_millis(5000));
            if !wait.is_zero() {
                // Out of time is still a 503 further on: this only spares the common case.
                authorization.settled(tenant.id, wait).await;
            }
        }
        let platform_admin = binding.is_root(tenant.id.as_uuid())
            && principal::grant_held(&self.db, tenant.id, user)
                .await
                .map_err(|e| Refusal::Unavailable(e.to_string()))?;
        let mut tx = self
            .db
            .begin_tenant(&tenant.scope(), kn_db::NodeBinding::root("core-authz:caller"))
            .await
            .map_err(|e| Refusal::Unavailable(e.to_string()))?;
        let read = principal::read_bound(&mut tx, user, platform_admin, Bound::Assignment(binding.assignment))
            .await
            .map_err(|e| Refusal::Unavailable(e.to_string()))?
            .filter(|principal| bound_live(principal, &binding));
        // Kn-dev spec p5/01 C11: a delegated request's principal is built here, once, with the
        // intersected grant set; every later reader of held grants sees only that set.
        let read = match (read, delegated_via(&assertion)?) {
            (Some(principal), Some(via)) if principal.status == ACTIVE => Some(
                principal::delegate(&mut tx, principal, via)
                    .await
                    .map_err(|e| Refusal::Unavailable(e.to_string()))?
                    .ok_or(Refusal::Forbidden)?,
            ),
            (read, _) => read,
        };
        // The durable head, in the same transaction: a change made through another replica is
        // already committed here, whether or not its event has reached this one.
        let head: Option<i64> = if self.authorization.is_some() {
            sqlx::query_scalar("SELECT revision FROM authz_revision WHERE tenant_id = $1")
                .bind(tenant.id.as_uuid())
                .fetch_optional(tx.conn())
                .await
                .map_err(|e| Refusal::Unavailable(e.to_string()))?
        } else {
            None
        };
        tx.commit().await.map_err(|e| Refusal::Unavailable(e.to_string()))?;
        if let (Some(head), Some(authorization), Some(settings)) = (head, &self.authorization, &self.settings) {
            let wait = settings
                .platform()
                .millis_or(SNAPSHOT_REFRESH_WAIT, std::time::Duration::from_millis(5000));
            if !authorization.at_least(tenant.id, head, wait).await {
                return Err(Refusal::Unavailable("authorization is converging".into()));
            }
        }
        match read {
            Some(mut principal) if principal.status == ACTIVE => {
                // Kn-dev spec p10/14 R48: an impersonation is decided as the target; the staff
                // user rides along for attribution.
                principal.staff = impersonation_staff(&assertion)?;
                // Kn-dev spec p8/06 R4: a read-only grant passes only a read, decided here from
                // the verified method and path, once.
                if principal.delegation.is_some() {
                    let path = request_head.uri.path();
                    let after_slug = path
                        .trim_start_matches('/')
                        .split_once('/')
                        .map_or("", |(_, rest)| rest);
                    principal.read_intent =
                        crate::delegated::read_intent(&request_head.method, &format!("/{after_slug}"));
                }
                Ok(Caller {
                    tenant,
                    principal,
                    amr: assertion.amr,
                    client: audit_client(assertion.client_ip, request_head),
                    binding,
                })
            }
            _ => Err(Refusal::Unauthorized),
        }
    }
}

impl Authenticator {
    async fn authenticated_caller(&self, head: &RequestHead) -> Result<core_settings::api::Authenticated, Refusal> {
        let caller = self.signed_in(head).await?;
        let (permissions, authorization) = if let Some(source) = &self.authorization {
            let evidence = crate::records::verified_evidence(source, &caller.principal, caller.amr)
                .ok_or_else(|| Refusal::Unavailable("authorization bundle unavailable".into()))?;
            let permissions = source
                .with_input(caller.tenant.id, |input| {
                    crate::delegated::held(input, &caller.principal)
                })
                .ok_or_else(|| Refusal::Unavailable("authorization bundle unavailable".into()))?;
            (permissions, Some(evidence))
        } else {
            (caller.principal.granted().map(str::to_owned).collect(), None)
        };
        Ok(core_settings::api::Authenticated {
            principal: authz::Principal {
                tenant: caller.tenant.scope(),
                user_id: caller.principal.user_id,
                profile_id: caller.principal.profile_id,
                permissions,
                platform_admin: caller.principal.platform_admin,
                portal: caller.principal.user_type == "PORTAL",
                org_node: bound_below_root(&caller),
            },
            authorization,
            amr: caller.amr,
        })
    }
}

/// Kn-dev spec p9/02 R26: the principal's assignment is the one `binding` names (the read
/// already took it by `aid` among the user's own), at `nid`, `ACTIVE` and at a node that is not
/// effectively suspended. A re-created assignment has another id, so it never passes for a
/// removed one.
pub fn bound_live(principal: &core_identity_data::me::Principal, binding: &kn_service::assertion::Binding) -> bool {
    principal
        .assignment
        .as_ref()
        .is_some_and(|a| a.id == binding.assignment && a.org_node_id == binding.node && a.live())
}

/// The install principal a verified assertion acts through: the `act` claim of an `amr`
/// `delegated` assertion (kn-dev spec p5/01 C11, C14), `None` on every other. A delegated
/// assertion without `act` fails closed (`403`); the verifier refuses one already.
pub fn delegated_via(assertion: &Assertion) -> Result<Option<uuid::Uuid>, Refusal> {
    match assertion.amr {
        Some(kn_service::assertion::Amr::Delegated) => assertion.actor.map(Some).ok_or(Refusal::Forbidden),
        _ => Ok(None),
    }
}

/// The staff user and `ro` of an `amr` `impersonation` assertion (kn-dev spec p10/14 R45, R48),
/// `None` on every other. An impersonation assertion without `act` fails closed (`403`); the
/// verifier refuses one already.
pub fn impersonation_staff(assertion: &Assertion) -> Result<Option<core_identity_data::me::Staff>, Refusal> {
    match assertion.amr {
        Some(kn_service::assertion::Amr::Impersonation) => assertion
            .actor
            .map(|actor| {
                Some(core_identity_data::me::Staff {
                    actor,
                    read_only: assertion.read_only,
                })
            })
            .ok_or(Refusal::Forbidden),
        _ => Ok(None),
    }
}

/// The settings API's caller (spec p1/04 → `PrincipalSource`).
impl PrincipalSource for Authenticator {
    fn authenticated<'a>(
        &'a self,
        head: &'a RequestHead,
    ) -> BoxFuture<'a, Result<core_settings::api::Authenticated, Refusal>> {
        Box::pin(self.authenticated_caller(head))
    }

    fn principal<'a>(&'a self, head: &'a RequestHead) -> BoxFuture<'a, Result<authz::Principal, Refusal>> {
        Box::pin(async move {
            let caller = self.signed_in(head).await?;
            let permissions: BTreeSet<String> = caller.principal.granted().map(str::to_owned).collect();
            Ok(authz::Principal {
                tenant: caller.tenant.scope(),
                user_id: caller.principal.user_id,
                profile_id: caller.principal.profile_id,
                permissions,
                platform_admin: caller.principal.platform_admin,
                portal: caller.principal.user_type == "PORTAL",
                org_node: bound_below_root(&caller),
            })
        })
    }
}

/// The path of the node `caller` is bound to, nearest first and without the root (kn-dev spec
/// p9/08 R10, C4), read in `tx` per request; empty for a root binding, or a node deleted since.
pub async fn node_path(tx: &mut kn_db::TenantTx<'_>, caller: &Caller) -> Result<Vec<uuid::Uuid>, sqlx::Error> {
    if caller.binding.is_root(caller.tenant.id.as_uuid()) {
        return Ok(Vec::new());
    }
    Ok(core_settings::nodes::path_in(tx, caller.binding.node)
        .await?
        .unwrap_or_default())
}

/// The node a caller's bound assignment names, when it is below the root (kn-dev spec p9/08 R10).
fn bound_below_root(caller: &Caller) -> Option<uuid::Uuid> {
    caller
        .principal
        .assignment
        .as_ref()
        .filter(|a| !a.is_root(caller.tenant.id))
        .map(|a| a.org_node_id)
}

#[cfg(test)]
mod tests;
