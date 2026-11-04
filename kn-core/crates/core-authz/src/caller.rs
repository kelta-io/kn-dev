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
}

/// Verifies assertions and reads principals.
#[derive(Clone)]
pub struct Authenticator {
    verifier: Arc<Verifier>,
    tenants: TenantRegistry,
    db: Db,
    authorization: Option<Arc<crate::runtime::TenantAuthorization>>,
}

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
        }
    }

    /// Production current-grant source and request-evidence binding for the settings API.
    pub fn with_authorization(mut self, authorization: Arc<crate::runtime::TenantAuthorization>) -> Self {
        self.authorization = Some(authorization);
        self
    }

    /// Steps 1 to 3: the verified assertion and the URL's routable tenant.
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
        Ok((tenant, assertion))
    }

    /// Steps 1 to 4: a signed-in caller.
    pub async fn signed_in(&self, head: &RequestHead) -> Result<Caller, Refusal> {
        let (tenant, assertion) = self.tenant(head)?;
        let user = assertion.subject.ok_or(Refusal::Unauthorized)?;
        let platform_admin = principal::grant_held(&self.db, tenant.id, user)
            .await
            .map_err(|e| Refusal::Unavailable(e.to_string()))?;
        let mut tx = self
            .db
            .begin_tenant(&tenant.scope())
            .await
            .map_err(|e| Refusal::Unavailable(e.to_string()))?;
        let read = principal::read(&mut tx, user, platform_admin)
            .await
            .map_err(|e| Refusal::Unavailable(e.to_string()))?;
        tx.commit().await.map_err(|e| Refusal::Unavailable(e.to_string()))?;
        match read {
            Some(principal) if principal.status == ACTIVE => Ok(Caller {
                tenant,
                principal,
                amr: assertion.amr,
            }),
            _ => Err(Refusal::Unauthorized),
        }
    }
}

/// The settings API's caller (spec p1/04 → `PrincipalSource`).
impl PrincipalSource for Authenticator {
    fn authenticated<'a>(
        &'a self,
        head: &'a RequestHead,
    ) -> BoxFuture<'a, Result<core_settings::api::Authenticated, Refusal>> {
        Box::pin(async move {
            let caller = self.signed_in(head).await?;
            let (permissions, authorization) = if let Some(source) = &self.authorization {
                let evidence = crate::records::verified_evidence(source, &caller.principal)
                    .ok_or_else(|| Refusal::Unavailable("authorization bundle unavailable".into()))?;
                let permissions = source
                    .with_input(caller.tenant.id, |input| {
                        caller
                            .principal
                            .profile_id
                            .and_then(|id| input.profiles.get(&id))
                            .map(|profile| profile.permissions.clone())
                            .unwrap_or_default()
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
                    permissions,
                    platform_admin: caller.principal.platform_admin,
                    portal: caller.principal.user_type == "PORTAL",
                },
                authorization,
            })
        })
    }

    fn principal<'a>(&'a self, head: &'a RequestHead) -> BoxFuture<'a, Result<authz::Principal, Refusal>> {
        Box::pin(async move {
            let caller = self.signed_in(head).await?;
            let permissions: BTreeSet<String> = caller.principal.granted().map(str::to_owned).collect();
            Ok(authz::Principal {
                tenant: caller.tenant.scope(),
                user_id: caller.principal.user_id,
                permissions,
                platform_admin: caller.principal.platform_admin,
                portal: caller.principal.user_type == "PORTAL",
            })
        })
    }
}
