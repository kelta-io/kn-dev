//! The tenant scope (kn-dev spec p5/17 C11): the one value every telemetry query takes, built
//! only from a [`RouteCall`] whose checks passed. **Security path** (rule 10).
//!
//! There is no other constructor, no `Default` and no `Deserialize`, so a handler cannot hand
//! the port a tenant from the path, the query or the body:
//!
//! ```compile_fail
//! let scope = kn_observability::scope::TenantScope { tenant: uuid::Uuid::nil() };
//! ```
//!
//! ```compile_fail
//! let scope = kn_observability::scope::TenantScope::default();
//! ```
//!
//! ```compile_fail
//! let scope: kn_observability::scope::TenantScope = serde_json::from_str("{}").unwrap();
//! ```
use kn_module::routes::RouteCall;
use uuid::Uuid;

/// The tenant of one verified route call.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct TenantScope {
    tenant: Uuid,
}

impl TenantScope {
    /// The scope of `call`: its signed `tenant_id`. `kn-module` hands a handler a [`RouteCall`]
    /// only after M1–M15 passed and the tenant check admitted the tenant; `None` only for a call
    /// that names no tenant (the platform-scope credential test, never a route call).
    pub fn of(call: &RouteCall) -> Option<Self> {
        call.context().tenant_id().map(|tenant| Self { tenant })
    }

    /// The tenant id.
    pub fn tenant(&self) -> Uuid {
        self.tenant
    }

    /// The tenant id as the backends store it: the hyphenated lower-case UUID.
    pub fn tenant_text(&self) -> String {
        self.tenant.hyphenated().to_string()
    }

    /// A scope for the query adapters' own unit tests.
    #[cfg(test)]
    pub(crate) fn for_tests(tenant: Uuid) -> Self {
        Self { tenant }
    }
}

impl std::fmt::Debug for TenantScope {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("TenantScope").field(&self.tenant).finish()
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;
    use crate::test_support::{Harness, version_files};
    use http::{Method, StatusCode};
    use kn_module::routes::RouteAnswer;
    use kn_module::testing::{CallOptions, Fault};
    use std::sync::{Arc, Mutex};

    /// C11: a handler gets a scope only from a call whose checks passed, and the scope is the
    /// signed tenant, not one the caller put in the query.
    #[tokio::test]
    async fn only_a_verified_route_call_builds_a_scope() {
        let seen: Arc<Mutex<Vec<Uuid>>> = Arc::default();
        let harness = Harness::start().await;
        let record = seen.clone();
        let handler = move |call: RouteCall| {
            let record = record.clone();
            async move {
                let scope = TenantScope::of(&call).expect("a route call names its tenant");
                record.lock().unwrap().push(scope.tenant());
                RouteAnswer::empty(StatusCode::NO_CONTENT)
            }
        };
        let mut builder = harness.builder(version_files());
        for key in [
            "requests",
            "request",
            "request-spans",
            "request-span",
            "logs",
            "metrics-summary",
            "metrics-series",
            "metrics-endpoints",
            "analytics-dashboard",
        ] {
            builder = builder.route(key, handler.clone());
        }
        let module = builder.build().unwrap();
        let other = Uuid::now_v7();
        let call = harness.platform.route_call(
            "requests",
            Method::GET,
            &format!("/requests?filter[tenant]={other}"),
            None,
            &CallOptions::default(),
        );
        let answer = harness.platform.send(module.router(), &call).await.unwrap();
        assert_eq!(answer.status, StatusCode::NO_CONTENT);
        assert_eq!(*seen.lock().unwrap(), vec![harness.platform.tenant_id()]);

        for fault in [
            Fault::TamperUrl,
            Fault::OtherAudience,
            Fault::Expired,
            Fault::RouteClaimMissing,
        ] {
            let call = harness
                .platform
                .route_call(
                    "requests",
                    Method::GET,
                    "/requests",
                    None,
                    &CallOptions::default(),
                )
                .fault(fault);
            let answer = harness.platform.send(module.router(), &call).await.unwrap();
            assert_eq!(answer.status, StatusCode::UNAUTHORIZED, "{fault:?}");
        }
        assert_eq!(
            seen.lock().unwrap().len(),
            1,
            "no refused call reached the handler"
        );
    }
}
