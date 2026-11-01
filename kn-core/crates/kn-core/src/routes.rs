//! The core router.
//!
//! Every route the core service serves is added in [`routes`], through `kn_service::Routes`, so
//! the snapshot below lists the full table a core listener serves (agent guide, rule 7). Accept
//! a deliberate change with `cargo insta review`.

use core_settings::internal::LayersState;
use kn_service::{RouteEntry, Routes};

/// The state core's handlers share.
pub type CoreState = LayersState;

fn table(routes: Routes<CoreState>) -> Routes<CoreState> {
    core_settings::internal::add(routes)
}

/// The core service's routes: the internal settings layers endpoint (spec p1/04). Slice p1/06
/// adds `/api/me` and mounts the settings API; slice p1/08 adds record CRUD.
pub fn routes(state: CoreState) -> Routes {
    table(Routes::new()).with_state(state)
}

/// Every route [`routes`] registers.
pub fn route_table() -> Vec<RouteEntry> {
    table(Routes::new()).table().to_vec()
}

#[cfg(test)]
mod tests {
    use kn_service::{Process, Service, check_no_wildcard_under_api};

    use super::*;

    fn listener_table() -> Vec<kn_service::RouteEntry> {
        let source = kn_settings::testing::StaticLayers::new(kn_settings::Layers::default());
        let settings = kn_settings::Settings::new(std::sync::Arc::new(source), kn_settings::Registry::default());
        let state = CoreState::new(settings, kn_config::Secret::new("t".repeat(32)));
        Process::new(crate::BUILD)
            .service(Service::new(crate::SERVICE_NAME, routes(state)))
            .route_table()
    }

    #[test]
    fn route_table() {
        let lines: Vec<String> = listener_table().iter().map(ToString::to_string).collect();
        insta::assert_snapshot!(lines.join("\n"));
    }

    #[test]
    fn no_wildcard_under_api() {
        let allowed: &[&str] = &[];
        if let Err(offending) = check_no_wildcard_under_api(&listener_table(), allowed) {
            panic!("catch-all routes under /api shadow specific routes: {offending:?}");
        }
    }
}
