//! The core service's part of tenancy (spec p1/06): the path segments provisioning refuses as
//! slugs, and the `migrate` step that warns about an existing tenant on one (C6, Q7).

use std::collections::BTreeSet;

use core_tenancy::ReservedSegments;
use core_tenancy::registry::{self, REGISTRY_TX, TenantReadError};
use kn_db::Db;
use kn_db::migrate::{Failures, Step};
use kn_service::{Process, RouteEntry};

/// Name of the `migrate` step that warns about a tenant whose slug is a served path segment.
pub const WARN_EDGE_SEGMENTS: &str = "warn-tenants-on-edge-segments";

/// The top-level path segments no slug may take (spec p1/06 C6, Q7), never a hand-kept list:
/// those of every route the core listener serves, from its route table (rule 7), and those of
/// the edge's route registry ([`crate::edge::top_level_segments`]: `actuator`, `api`, `internal`,
/// `robots.txt` in Phase 1). The registry's are the declared routes files `migrate` writes to
/// `edge_route`, its only writer in Phase 1; when the module host writes routes (Phase 3) this
/// reads the table. The issuer base's segment is not known to core (Q7).
#[derive(Clone, Copy, Debug, Default)]
pub struct CoreSegments;

impl ReservedSegments for CoreSegments {
    fn segments(&self) -> BTreeSet<String> {
        let mut table = Process::new(crate::BUILD).route_table();
        table.extend(crate::routes::route_table());
        let mut segments = segments_of(&table);
        segments.extend(crate::edge::top_level_segments());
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
/// route can land after the tenant was created. It fails only when the tenants cannot be read.
pub fn warn_edge_segments() -> Step {
    Step::new(WARN_EDGE_SEGMENTS, |db| {
        Box::pin(async move {
            let slugs = tenants_on_segments(db, &CoreSegments.segments()).await.map_err(|e| {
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

#[cfg(test)]
mod it;

#[cfg(test)]
mod tests {
    use super::*;

    /// C6, Q7: the segments are those of the served route table, whatever it holds.
    #[test]
    fn reserved_segments_come_from_the_route_registry() {
        let segments = CoreSegments.segments();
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
        for edge in crate::edge::top_level_segments() {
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
}
