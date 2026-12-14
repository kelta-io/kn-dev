//! The core service's part of tenancy (spec p1/06): the path segments provisioning refuses as
//! slugs, and the `migrate` step that warns about an existing tenant on one (C6, Q7; spec p1/10
//! Q7 for the issuer base's segment).

use std::collections::BTreeSet;

use core_tenancy::ReservedSegments;
use core_tenancy::registry::{self, REGISTRY_TX, TenantReadError};
use kn_db::Db;
use kn_db::migrate::{Failures, Step};
use kn_service::{Process, RouteEntry};

/// Name of the `migrate` step that warns about a tenant whose slug is a served path segment.
pub const WARN_EDGE_SEGMENTS: &str = "warn-tenants-on-edge-segments";

/// The top-level path segments no slug may take (spec p1/06 C6, Q7), never a hand-kept list:
/// those of every route the core listener serves, from its route table (rule 7), and the edge's
/// ([`crate::edge::top_level_segments`]: the declared routes' `actuator`, `api`, `internal`,
/// `robots.txt` and `ui` in Phase 1, plus the first segment of the issuer base's path when it has
/// one, spec p1/10 Q7). The registry's are the declared routes files `migrate` writes to
/// `edge_route`, its only writer: a module's routes are per-install rows of the tenant table
/// `tenant_module_route`, served from the edge's tenant document under the one platform route
/// `core.modules.routes` (`/{slug}/modules/**`, spec p4/06 C9, C12), so they add no top-level
/// segment. The issuer base is the optional bootstrap value `KELTA_AUTH_ISSUER_URI`
/// ([`crate::config`]); `main()` hands its path in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CoreSegments {
    /// The issuer base's path (`/auth`), when it has one.
    issuer_path: Option<String>,
}

impl CoreSegments {
    /// The segments, with the first segment of `issuer_path` (the issuer base's path,
    /// [`crate::config::IssuerBase::path`]; `None` or `""` when it has none).
    pub fn new(issuer_path: Option<&str>) -> Self {
        Self {
            issuer_path: issuer_path.filter(|p| !p.is_empty()).map(str::to_owned),
        }
    }

    /// The segment the issuer base's path adds, lower-cased; `None` when it has no path.
    pub fn issuer_segment(&self) -> Option<String> {
        kn_routes::top_level_segments(&[], self.issuer_path.as_deref())
            .pop_first()
            .map(|segment| segment.to_lowercase())
    }
}

impl ReservedSegments for CoreSegments {
    fn segments(&self) -> BTreeSet<String> {
        let mut table = Process::new(crate::BUILD).route_table();
        table.extend(crate::routes::route_table());
        let mut segments = segments_of(&table);
        segments.extend(
            crate::edge::top_level_segments(self.issuer_path.as_deref())
                .into_iter()
                .map(|segment| segment.to_lowercase()),
        );
        // Kn-dev spec p9/10 R21: on a custom host the routes it serves without a slug (`oauth2`'s
        // refresh routes, the shell's) take the first segment, so a tenant slugged so would be
        // shadowed on its own custom host.
        segments.extend(
            kn_routes::custom_host_reserved_segments(&crate::edge::declared_routes().unwrap_or_default())
                .into_iter()
                .map(|segment| segment.to_lowercase()),
        );
        segments
    }
}

/// The first segment of each path, lower-cased (`/actuator/health` gives `actuator`).
fn segments_of(table: &[RouteEntry]) -> BTreeSet<String> {
    table
        .iter()
        .filter_map(|route| route.path.trim_start_matches('/').split('/').next())
        .filter(|segment| !segment.is_empty() && !segment.starts_with('{'))
        .map(str::to_lowercase)
        .collect()
}

/// The slugs of the tenants whose slug is one of `segments`, by slug: such a tenant can never
/// be reached, since the route wins.
pub async fn tenants_on_segments(db: &Db, segments: &BTreeSet<String>) -> Result<Vec<String>, TenantReadError> {
    let mut tx = db.begin_platform(REGISTRY_TX).await?;
    let tenants = registry::read_all(&mut tx).await?;
    tx.commit().await?;
    Ok(tenants
        .into_iter()
        .filter(|t| segments.contains(&t.slug))
        .map(|t| t.slug)
        .collect())
}

/// The `migrate` step that logs a warning naming each tenant on a served segment (C6): a new
/// route can land after the tenant was created, and the issuer base can change. `segments` is
/// [`CoreSegments`] with the issuer base `migrate` read. It fails only when the tenants cannot be
/// read.
pub fn warn_edge_segments(segments: CoreSegments) -> Step {
    Step::new(WARN_EDGE_SEGMENTS, move |db| {
        let segments = segments.segments();
        Box::pin(async move {
            let slugs = tenants_on_segments(db, &segments).await.map_err(|e| {
                let mut failures = Failures::new();
                failures.push(e.to_string());
                failures
            })?;
            for slug in slugs {
                tracing::warn!(
                    %slug,
                    "a tenant's slug is a top-level path segment the edge serves: the tenant cannot be reached"
                );
            }
            Ok(())
        })
    })
}

/// Name of the `migrate` step that warns about a `ui-routes` row under a reserved first segment.
pub const WARN_UI_ROUTE_SEGMENTS: &str = "warn-ui-routes-on-reserved-segments";

/// One `ui-routes` row whose path starts with a reserved segment.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ShadowedUiRoute {
    /// The tenant.
    pub tenant: kn_db::TenantId,
    /// The row's `name`.
    pub name: String,
    /// The row's `path`.
    pub path: String,
}

/// Every tenant's `ui-routes` rows whose first path segment is one of
/// [`core_model::ui_routes::RESERVED_FIRST_SEGMENTS`], by tenant then name: one `TenantTx` per
/// tenant (rule 4). The write path refuses such a path, so a row here predates the segment's
/// reservation (spec p4/06 C9 reserves `modules`).
pub async fn ui_routes_on_reserved_segments(db: &Db) -> Result<Vec<ShadowedUiRoute>, Failures> {
    let failure = |e: &dyn std::fmt::Display| {
        let mut failures = Failures::new();
        failures.push(format!("read ui-routes: {e}"));
        failures
    };
    let mut tx = db.begin_platform(REGISTRY_TX).await?;
    let tenants = registry::read_all(&mut tx).await.map_err(|e| failure(&e))?;
    tx.rollback().await?;
    let mut found = Vec::new();
    for tenant in tenants {
        let scope = tenant.scope();
        let mut tx = db
            .begin_tenant_read(&scope, kn_db::NodeBinding::root("kn-core:tenancy"))
            .await?;
        let rows: Vec<(String, String)> =
            sqlx::query_as("SELECT name, path FROM ui_route WHERE tenant_id = $1 ORDER BY name COLLATE \"C\"")
                .bind(scope.id().as_uuid())
                .fetch_all(tx.conn())
                .await
                .map_err(|e| failure(&e))?;
        tx.rollback().await?;
        found.extend(
            rows.into_iter()
                .filter(|(_, path)| {
                    core_model::ui_routes::check_path(path) == Err(core_model::ui_routes::PathProblem::Reserved)
                })
                .map(|(name, path)| ShadowedUiRoute {
                    tenant: scope.id(),
                    name,
                    path,
                }),
        );
    }
    Ok(found)
}

/// The `migrate` step that logs a warning naming each `ui-routes` row under a reserved first
/// segment (spec p4/06 C9): the edge or the shell owns that segment under the slug, so the page
/// can never be reached. [`warn_edge_segments`] checks slugs only. It fails only when the rows
/// cannot be read.
pub fn warn_ui_route_segments() -> Step {
    Step::new(WARN_UI_ROUTE_SEGMENTS, move |db| {
        Box::pin(async move {
            for route in ui_routes_on_reserved_segments(db).await? {
                tracing::warn!(
                    tenant = %route.tenant,
                    name = %route.name,
                    path = %route.path,
                    "a ui-routes row is under a reserved first segment: the page cannot be reached"
                );
            }
            Ok(())
        })
    })
}

#[cfg(test)]
mod it;

#[cfg(test)]
mod tests {
    use super::*;

    /// C6, Q7: the segments are those of the served route table, whatever it holds.
    #[test]
    fn reserved_segments_come_from_the_route_registry() {
        let segments = CoreSegments::new(None).segments();
        let mut table = Process::new(crate::BUILD).route_table();
        table.extend(crate::routes::route_table());
        for route in &table {
            let first = route.path.trim_start_matches('/').split('/').next().unwrap_or("");
            if first.starts_with('{') {
                continue; // a tenant's `/{slug}/…` route
            }
            assert!(segments.contains(first), "{} is not reserved", route.path);
        }
        assert!(
            segments.contains("actuator") && segments.contains("internal"),
            "{segments:?}"
        );
        // The edge's registry adds its own (spec p1/10 → Reserved top-level segments).
        for edge in crate::edge::top_level_segments(None) {
            assert!(segments.contains(&edge), "{edge} is not reserved");
        }
        assert!(
            segments.contains("api") && segments.contains("robots.txt"),
            "{segments:?}"
        );
        let parameter = [RouteEntry {
            method: "GET",
            path: "/{slug}/api/me",
        }];
        assert!(segments_of(&parameter).is_empty(), "a path parameter is not a segment");
    }

    /// Kn-dev spec p9/10 R21: the first segments a custom host serves without a slug are
    /// reserved slugs too (`oauth2`, the refresh routes).
    #[test]
    fn custom_host_segments_are_reserved() {
        let segments = CoreSegments::new(None).segments();
        let routes = crate::edge::declared_routes().unwrap_or_else(|e| panic!("{e:?}"));
        let shared = kn_routes::custom_host_reserved_segments(&routes);
        assert!(shared.contains("oauth2"), "{shared:?}");
        for segment in shared {
            assert!(segments.contains(&segment.to_lowercase()), "{segment} is not reserved");
        }
    }

    /// Spec p1/10 Q7: the first segment of the issuer base's path joins the set; without an
    /// issuer base, or with one without a path, nothing does.
    #[test]
    fn the_issuer_base_adds_its_first_path_segment() {
        let without = CoreSegments::new(None);
        assert_eq!(without.issuer_segment(), None);
        assert!(!without.segments().contains("login-base"), "{:?}", without.segments());
        assert_eq!(CoreSegments::new(Some("")).segments(), without.segments());
        assert_eq!(CoreSegments::new(Some("")).issuer_segment(), None);

        for path in ["/login-base", "/login-base/v1", "/Login-Base"] {
            let with = CoreSegments::new(Some(path));
            assert_eq!(with.issuer_segment().as_deref(), Some("login-base"), "{path}");
            let mut expected = without.segments();
            expected.insert("login-base".to_owned());
            assert_eq!(with.segments(), expected, "{path}");
        }

        // From the bootstrap value, as `main()` reads it.
        let base = crate::config::issuer_from(Some("https://example.test/login-base")).unwrap();
        let from_config = CoreSegments::new(base.as_ref().map(crate::config::IssuerBase::path));
        assert!(from_config.segments().contains("login-base"));
        let origin_only = crate::config::issuer_from(Some("https://login.example.test")).unwrap();
        let no_path = CoreSegments::new(origin_only.as_ref().map(crate::config::IssuerBase::path));
        assert_eq!(no_path.segments(), without.segments());
    }
}
