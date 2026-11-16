//! Pre-authentication admission (spec p2/11): an attempt that may take a hash slot asks here first,
//! in memory, before any SQL, Core call or hash. A refusal is the answer of a full hashing queue.
//! Slice 18 replaces [`LocalAdmission`] by providing another [`PreAuthAdmission`] in `main()`.

use std::collections::HashMap;
use std::net::IpAddr;
use std::sync::{Arc, Mutex, PoisonError};

use futures::future::BoxFuture;
use kn_config::Live;
use kn_db::TenantId;
use uuid::Uuid;

/// Holds one attempt's place until dropped.
pub struct AdmissionPermit(#[allow(dead_code, reason = "held for its Drop")] Box<dyn Send + Sync>);

impl AdmissionPermit {
    /// A permit that releases `held` when dropped.
    pub fn new(held: impl Send + Sync + 'static) -> Self {
        Self(Box::new(held))
    }
}

impl std::fmt::Debug for AdmissionPermit {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("AdmissionPermit")
    }
}

/// The admission of anonymous attempts.
pub trait PreAuthAdmission: Send + Sync {
    /// A permit for one attempt at `tenant` from `client` (the signed `cip`), `None` to refuse.
    fn admit(&self, tenant: TenantId, client: Option<IpAddr>) -> BoxFuture<'_, Option<AdmissionPermit>>;
}

/// The two in-flight limits.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    /// `identity.audit.admission.tenant-in-flight`.
    pub tenant: usize,
    /// `identity.audit.admission.address-in-flight`.
    pub address: usize,
}

/// What one address counts as.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Address {
    /// A request without `cip`: one key per tenant.
    Shared,
    V4(u32),
    /// The /64.
    V6(u64),
}

impl Address {
    fn of(client: Option<IpAddr>) -> Self {
        match client.map(|ip| ip.to_canonical()) {
            None => Self::Shared,
            Some(IpAddr::V4(ip)) => Self::V4(ip.to_bits()),
            Some(IpAddr::V6(ip)) => Self::V6(u64::try_from(ip.to_bits() >> 64).unwrap_or(u64::MAX)),
        }
    }
}

#[derive(Debug, Default)]
struct Counts {
    tenants: HashMap<Uuid, usize>,
    addresses: HashMap<(Uuid, Address), usize>,
}

impl Counts {
    fn release(&mut self, tenant: Uuid, address: Address) {
        if let Some(count) = self.tenants.get_mut(&tenant) {
            *count = count.saturating_sub(1);
            if *count == 0 {
                self.tenants.remove(&tenant);
            }
        }
        if let Some(count) = self.addresses.get_mut(&(tenant, address)) {
            *count = count.saturating_sub(1);
            if *count == 0 {
                self.addresses.remove(&(tenant, address));
            }
        }
    }
}

/// Two in-flight counts in this process. There is no clock, bucket or eviction: an entry exists only
/// while an attempt is in flight.
#[derive(Debug)]
pub struct LocalAdmission {
    limits: Live<Limits>,
    counts: Arc<Mutex<Counts>>,
}

impl LocalAdmission {
    /// An admission reading `limits` live.
    pub fn new(limits: impl Into<Live<Limits>>) -> Self {
        Self {
            limits: limits.into(),
            counts: Arc::default(),
        }
    }

    fn take(&self, tenant: Uuid, client: Option<IpAddr>) -> Option<AdmissionPermit> {
        let limits = self.limits.get();
        let address = Address::of(client);
        let mut counts = self.counts.lock().unwrap_or_else(PoisonError::into_inner);
        let in_tenant = counts.tenants.get(&tenant).copied().unwrap_or(0);
        let at_address = counts.addresses.get(&(tenant, address)).copied().unwrap_or(0);
        if in_tenant >= limits.tenant || at_address >= limits.address {
            return None;
        }
        *counts.tenants.entry(tenant).or_default() += 1;
        *counts.addresses.entry((tenant, address)).or_default() += 1;
        Some(AdmissionPermit::new(Held {
            counts: self.counts.clone(),
            tenant,
            address,
        }))
    }
}

struct Held {
    counts: Arc<Mutex<Counts>>,
    tenant: Uuid,
    address: Address,
}

impl Drop for Held {
    fn drop(&mut self) {
        self.counts
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .release(self.tenant, self.address);
    }
}

impl PreAuthAdmission for LocalAdmission {
    fn admit(&self, tenant: TenantId, client: Option<IpAddr>) -> BoxFuture<'_, Option<AdmissionPermit>> {
        let permit = self.take(tenant.as_uuid(), client);
        Box::pin(std::future::ready(permit))
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use std::time::Duration;

    use axum::extract::{Path, State};
    use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, Uri};
    use axum::response::IntoResponse;
    use kn_service::RequestId;
    use serde_json::json;
    use tokio::time::Instant;

    use super::*;
    use crate::audit::attempt::{Attempt, detach};
    use crate::settings::{ADMISSION_ADDRESS, ADMISSION_TENANT, MIN_FAILURE};
    use crate::testing::{Harness, harness_with, lazy_db};

    const SLUG: &str = "acme";

    fn tenant() -> TenantId {
        TenantId::from_uuid(Uuid::now_v7()).unwrap()
    }

    fn local(tenant: usize, address: usize) -> LocalAdmission {
        LocalAdmission::new(Live::fixed(Limits { tenant, address }))
    }

    fn ip(text: &str) -> Option<IpAddr> {
        Some(text.parse().unwrap())
    }

    async fn limited(tenant_limit: usize, address: usize, floor_ms: u64) -> (Harness, Uuid) {
        let values = vec![
            (ADMISSION_TENANT, json!(tenant_limit)),
            (ADMISSION_ADDRESS, json!(address)),
            (MIN_FAILURE, json!(floor_ms)),
        ];
        let h = harness_with(lazy_db(), values, false).await;
        let tenant = h.core.add_tenant(SLUG);
        h.state.tenants.load().await.unwrap();
        (h, tenant)
    }

    /// Whether a second attempt would get a permit now.
    async fn free(h: &Harness, tenant: Uuid) -> bool {
        let id = TenantId::from_uuid(tenant).unwrap();
        h.state.admission.admit(id, None).await.is_some()
    }

    /// C14: a full count answers the hash queue's `503`, with no SQL, no core call and no hash.
    #[tokio::test]
    async fn refuses_before_any_sql_or_core_call() {
        let (h, tenant) = limited(1, 1, 400).await;
        let _held = h
            .state
            .admission
            .admit(TenantId::from_uuid(tenant).unwrap(), None)
            .await;
        let path = format!("/{SLUG}/login");
        let mut headers = HeaderMap::new();
        let assertion = h.assertion(tenant, None, "POST", &path);
        headers.insert("kn-assertion", HeaderValue::from_str(&assertion).unwrap());
        let started = Instant::now();
        let response = crate::oidc::signin::submit(
            State(h.state.clone()),
            Path(SLUG.to_owned()),
            Method::POST,
            path.parse::<Uri>().unwrap(),
            RequestId::generate(),
            headers,
            "username=a&password=b&auth_request=c".to_owned(),
        )
        .await
        .into_response();
        assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(response.headers()["retry-after"], "1");
        // The lazy database's acquire timeout is a second: nothing tried it.
        assert!(started.elapsed() < Duration::from_millis(500));
        let counts = h.state.hasher.counts();
        assert_eq!((counts.argon2(), counts.bcrypt()), (0, 0));
        assert!(h.core.security_requests().is_empty());
    }

    /// C14: the task holds the permit through the floor, and a write beyond it to the write's end.
    #[tokio::test]
    async fn a_permit_lasts_through_the_floor_and_the_detached_write() {
        let (h, tenant) = limited(1, 1, 100).await;
        let ctx = h.ctx(tenant, SLUG);
        let (release, written) = tokio::sync::oneshot::channel::<()>();
        let task_state = h.state.clone();
        let started = Instant::now();
        let response = detach(
            &h.state,
            started,
            &RequestId::generate(),
            || StatusCode::GONE.into_response(),
            move |attempt: Attempt| async move {
                assert!(attempt.admit(&ctx, &HeaderMap::new()).await);
                let held = attempt.clone();
                task_state.attempts.spawn(async move {
                    let _ = written.await;
                    drop(held);
                });
                StatusCode::OK.into_response()
            },
        )
        .await;
        assert_eq!(response.status(), StatusCode::OK);
        assert!(!free(&h, tenant).await, "answered, and the floor has not passed");
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert!(!free(&h, tenant).await, "the floor passed, and the write has not ended");
        release.send(()).unwrap();
        tokio::time::sleep(Duration::from_millis(20)).await;
        assert!(free(&h, tenant).await);
    }

    /// C14: a client that disconnects ends the wait, not the attempt.
    #[tokio::test]
    async fn a_disconnect_keeps_the_permit_through_the_floor() {
        let (h, tenant) = limited(1, 1, 150).await;
        let ctx = h.ctx(tenant, SLUG);
        let state = h.state.clone();
        let (admitted, wait) = tokio::sync::oneshot::channel();
        let handler = tokio::spawn(async move {
            detach(
                &state,
                Instant::now(),
                &RequestId::generate(),
                || StatusCode::GONE.into_response(),
                move |attempt: Attempt| async move {
                    assert!(attempt.admit(&ctx, &HeaderMap::new()).await);
                    admitted.send(()).unwrap();
                    tokio::time::sleep(Duration::from_millis(20)).await;
                    StatusCode::OK.into_response()
                },
            )
            .await
        });
        wait.await.unwrap();
        handler.abort();
        tokio::time::sleep(Duration::from_millis(60)).await;
        assert!(!free(&h, tenant).await, "the permit outlives the handler");
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert!(free(&h, tenant).await);
    }

    /// C14: one address stops at its own count; the tenant's count stays for the others.
    #[tokio::test]
    async fn address_cannot_take_the_tenant_count() {
        let admission = local(8, 4);
        let tenant = tenant();
        let mut held = Vec::new();
        for _ in 0..4 {
            held.push(admission.admit(tenant, ip("192.0.2.1")).await.unwrap());
        }
        assert!(admission.admit(tenant, ip("192.0.2.1")).await.is_none());
        assert!(admission.admit(tenant, ip("192.0.2.2")).await.is_some());
    }

    /// C14: an IPv6 address counts by its /64.
    #[tokio::test]
    async fn ipv6_counts_by_its_64() {
        let admission = local(8, 1);
        let tenant = tenant();
        let _held = admission.admit(tenant, ip("2001:db8:1:2::1")).await.unwrap();
        assert!(admission.admit(tenant, ip("2001:db8:1:2:ffff::9")).await.is_none());
        assert!(admission.admit(tenant, ip("2001:db8:1:3::1")).await.is_some());
    }

    /// C14: requests without `cip` share one key per tenant.
    #[tokio::test]
    async fn no_cip_shares_one_key() {
        let admission = local(8, 1);
        let (first, second) = (tenant(), tenant());
        let _held = admission.admit(first, None).await.unwrap();
        assert!(admission.admit(first, None).await.is_none());
        assert!(admission.admit(second, None).await.is_some());
    }

    /// C14: the key is the signed `cip`, never a header a caller can set; an entry lasts only
    /// while an attempt is in flight.
    #[tokio::test]
    async fn keys_on_the_signed_address() {
        let (h, tenant) = limited(8, 1, 400).await;
        let path = format!("/{SLUG}/login");
        let signed = |address: &str| {
            let mut headers = HeaderMap::new();
            let token = h
                .signer
                .for_request_from(crate::AUDIENCE, tenant, None, "POST", &path, address);
            headers.insert("kn-assertion", HeaderValue::from_str(&token).unwrap());
            headers.insert("x-forwarded-for", HeaderValue::from_static("198.51.100.77"));
            crate::web::resolve(&h.state, &headers, &Method::POST, &path.parse().unwrap(), SLUG).unwrap()
        };
        let attempt = || Attempt::new(h.state.clone(), Instant::now(), &RequestId::generate());
        let first = attempt();
        assert!(first.admit(&signed("192.0.2.1"), &HeaderMap::new()).await);
        assert!(!attempt().admit(&signed("192.0.2.1"), &HeaderMap::new()).await);
        assert!(attempt().admit(&signed("192.0.2.2"), &HeaderMap::new()).await);
        drop(first);
        assert!(attempt().admit(&signed("192.0.2.1"), &HeaderMap::new()).await);
    }
}
