//! The labelled root-binding sites of the connector receiver (spec p10/16 R39, p9/03 R38).

/// Where the unauthenticated receiver, and the platform's jobs, bind the tenant's root, and why.
/// kn-core's scan test lists the same names.
pub const ROOT_BINDING_SITES: [(&str, &str); 3] = [
    (
        "connector-inbound",
        "the public receiver binds the slug's tenant root only after the signature verified; there is no caller",
    ),
    (
        "connector-attempt",
        "the connector.attempt job runs a tenant's request with no caller; the job's tenant is claimed first",
    ),
    (
        "connector-retention",
        "the connectors.requests.retention job deletes expired rows tenant by tenant, dry-run until armed",
    ),
];

#[cfg(test)]
mod tests {
    use super::*;

    /// R39: every root binding site is listed once, with a reason.
    #[test]
    fn root_binding_sites_listed() {
        let mut names: Vec<&str> = ROOT_BINDING_SITES.iter().map(|(n, _)| *n).collect();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), ROOT_BINDING_SITES.len());
        assert!(ROOT_BINDING_SITES.iter().all(|(_, why)| why.len() > 20));
    }
}
