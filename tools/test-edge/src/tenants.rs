//! Tenant resolution from core's `GET /internal/tenants` (spec p1/06 → Internal tenancy API;
//! kn-protocol `schemas/internal/tenancy-tenant.v1.schema.json`). Only a routable tenant
//! (`ACTIVE`) resolves.
//!
//! Slice 10's edge follows `kn.config.tenants.>`; this test edge polls instead. The list is
//! reused for [`MAX_AGE`]. A slug it does not find (or finds not routable) refetches it, unless
//! a fetch started after the request arrived, so concurrent misses share one fetch and a tenant
//! created a moment ago resolves. A failed fetch keeps the old list.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use serde::Deserialize;
use tokio::sync::Mutex;
use uuid::Uuid;

use crate::config::{InternalToken, UpstreamBase};
use crate::upstream::{Client, get_internal};

/// How long a fetched list answers hits without a refetch.
pub const MAX_AGE: Duration = Duration::from_secs(3);

/// The path of the list on core.
pub const PATH: &str = "/internal/tenants";

/// The answer for one slug.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Resolution {
    /// A routable tenant: its id.
    Routable(Uuid),
    /// Unknown or not routable: `404`.
    NotFound,
    /// The list could not be read and the slug is not in an older one: `503`.
    Unavailable,
}

#[derive(Deserialize)]
struct List {
    tenants: Vec<Entry>,
}

#[derive(Deserialize)]
struct Entry {
    id: Uuid,
    slug: String,
    status: String,
}

struct Snapshot {
    routable: HashMap<String, Uuid>,
    started: Instant,
}

/// The tenant resolver.
pub struct Tenants {
    client: Client,
    core: UpstreamBase,
    token: InternalToken,
    timeout: Duration,
    issuer_segment: String,
    state: Mutex<Option<Snapshot>>,
}

impl Tenants {
    /// A resolver reading core at `core`. `issuer_segment` is the issuer base's first path
    /// segment: a routable tenant with that slug is logged as an error (spec p1/09a Topology 2).
    pub fn new(
        client: Client,
        core: UpstreamBase,
        token: InternalToken,
        timeout: Duration,
        issuer_segment: impl Into<String>,
    ) -> Self {
        Self {
            client,
            core,
            token,
            timeout,
            issuer_segment: issuer_segment.into(),
            state: Mutex::new(None),
        }
    }

    /// Resolves `slug` for a request that arrived at `arrived`.
    pub async fn resolve(&self, slug: &str, arrived: Instant) -> Resolution {
        let mut state = self.state.lock().await;
        if let Some(snapshot) = state.as_ref() {
            let fresh = snapshot.started.elapsed() < MAX_AGE;
            match snapshot.routable.get(slug) {
                Some(id) if fresh => return Resolution::Routable(*id),
                None if fresh && snapshot.started >= arrived => return Resolution::NotFound,
                _ => {}
            }
        }
        let started = Instant::now();
        match self.fetch().await {
            Ok(routable) => {
                let answer = routable
                    .get(slug)
                    .map_or(Resolution::NotFound, |id| Resolution::Routable(*id));
                *state = Some(Snapshot { routable, started });
                answer
            }
            Err(reason) => {
                tracing::warn!(%reason, "reading the tenant list failed; keeping the old list");
                state
                    .as_ref()
                    .and_then(|snapshot| snapshot.routable.get(slug))
                    .map_or(Resolution::Unavailable, |id| Resolution::Routable(*id))
            }
        }
    }

    async fn fetch(&self) -> Result<HashMap<String, Uuid>, String> {
        let body = get_internal(&self.client, &self.core, PATH, &self.token, self.timeout)
            .await
            .map_err(|e| e.to_string())?;
        let list: List = serde_json::from_slice(&body).map_err(|_| "the tenant list is not the v1 shape".to_owned())?;
        let routable: HashMap<String, Uuid> = list
            .tenants
            .into_iter()
            .filter(|tenant| tenant.status == "ACTIVE")
            .map(|tenant| (tenant.slug, tenant.id))
            .collect();
        if routable.contains_key(&self.issuer_segment) {
            tracing::error!(
                slug = %self.issuer_segment,
                "a routable tenant's slug equals the issuer base's first path segment: its /{{slug}}/api \
                 routes are unreachable; add the segment to tenancy.reserved-slugs"
            );
        }
        Ok(routable)
    }
}
