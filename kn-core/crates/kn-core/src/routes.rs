//! The core router.
//!
//! Every route the core service serves is added in [`routes`], through `kn_service::Routes`, so
//! the snapshot below lists the full table a core listener serves (agent guide, rule 7). Accept
//! a deliberate change with `cargo insta review`.

use kn_service::Routes;

/// The core service's routes. Slice p1/06 adds `/api/me`; slice p1/08 adds record CRUD.
pub fn routes() -> Routes {
    Routes::new()
}

#[cfg(test)]
mod tests {
    use kn_service::{Process, Service, check_no_wildcard_under_api};

    use super::*;

    fn listener_table() -> Vec<kn_service::RouteEntry> {
        Process::new(crate::BUILD)
            .service(Service::new(crate::SERVICE_NAME, routes()))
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
