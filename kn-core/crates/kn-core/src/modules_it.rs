//! Integration tests of the module host's routes (kn-dev spec p4/06 §6), under the names the
//! spec's test map gives. The bodies live with the install fixture
//! (`crate::authz_it::module_installs::routes`).

#![allow(clippy::unwrap_used)]

mod route_calls;
mod routes;
mod streams;
