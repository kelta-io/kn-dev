//! Quotas and tiers as settings (kn-dev spec p2/06): the wiring lives in [`crate::settings`]
//! (the catalog's handler and load) and `service_on` (the quota stage, the usage report route);
//! this module holds the slice's integration tests.

#[cfg(test)]
mod it;
