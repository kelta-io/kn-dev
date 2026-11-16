//! Health and info, built in (spec p1/10 → Listeners and trust, finding 6). Spec 01's health and
//! info routes are served by kn-service's health router (`IntakeContext::health`) ahead of the
//! route table, on every listener, before and after readiness. The core only decides which
//! requests go there; every other `/actuator/**` path is the registry's `not-found` route.

/// The built-in paths.
pub const PATHS: [&str; 4] = [
    "/actuator/health",
    "/actuator/health/liveness",
    "/actuator/health/readiness",
    "/actuator/info",
];

/// `true` when the request goes to the health router: `GET` or `HEAD` on one of [`PATHS`], with
/// any query. The target must be origin-form; nothing else is normalized.
pub fn is_health_request(method: &str, target: &[u8]) -> bool {
    if method != "GET" && method != "HEAD" {
        return false;
    }
    let path = target.split(|b| *b == b'?').next().unwrap_or_default();
    PATHS.iter().any(|p| p.as_bytes() == path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pipeline::{Decision, Phase};
    use crate::testing;

    #[test]
    fn only_the_four_paths_with_get_or_head() {
        assert!(is_health_request("GET", b"/actuator/health"));
        assert!(is_health_request("HEAD", b"/actuator/health/readiness?x=1"));
        assert!(is_health_request("GET", b"/actuator/info"));
        assert!(!is_health_request("POST", b"/actuator/health"));
        assert!(!is_health_request("GET", b"/actuator/env"));
        assert!(!is_health_request("GET", b"/actuator/health/"));
        assert!(!is_health_request("GET", b"/actuator/%68ealth"));
        assert!(!is_health_request("GET", b"http://x/actuator/health"));
    }

    /// Finding 6: liveness answers while core is down and the route table never loaded.
    #[tokio::test]
    async fn health_answers_before_the_route_table_loads() {
        let edge = testing::EdgeBuilder::new().unloaded().build();
        for path in PATHS {
            let decision = edge.decide(&testing::head("GET", path, &[]), Phase::Starting).await;
            assert!(matches!(decision, Decision::Health), "{path}");
        }
        // Any other request before readiness is 503.
        let decision = edge
            .decide(&testing::head("GET", "/acme/api/users", &[]), Phase::Starting)
            .await;
        assert!(matches!(decision, Decision::Reply(ref r) if r.status == 503));
    }

    /// The same decision whatever the listener and phase: the health listener's adapter serves
    /// only these, the public listener serves them ahead of the pipeline.
    #[tokio::test]
    async fn health_answers_on_every_listener() {
        let edge = testing::EdgeBuilder::new().build_loaded().await;
        for phase in [Phase::Starting, Phase::Ready, Phase::Draining] {
            for path in PATHS {
                let decision = edge.decide(&testing::head("HEAD", path, &[]), phase).await;
                assert!(matches!(decision, Decision::Health), "{path} {phase:?}");
            }
        }
        // Other actuator paths are the registry's not-found route, never an upstream's actuator.
        let decision = edge
            .decide(&testing::head("GET", "/actuator/env", &[]), Phase::Ready)
            .await;
        assert!(matches!(decision, Decision::Reply(ref r) if r.status == 404));
    }
}
