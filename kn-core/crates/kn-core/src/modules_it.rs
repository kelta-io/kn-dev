//! Integration tests of the module host's routes (kn-dev spec p4/06 §6) and of a distribution
//! platform module's routes and content (kn-dev spec p5/17 C20–C23), under the names the specs'
//! test maps give. The bodies live with the install fixture
//! (`crate::authz_it::module_installs::routes`) and the platform module fixture
//! (`crate::authz_it::platform_modules`), and of direct module action calls (kn-dev spec p5/16
//! C3–C5, `crate::authz_it::module_installs::direct_actions`).

#![allow(clippy::unwrap_used)]

mod direct_actions;
mod native_installs;
mod platform_content;
mod route_calls;
mod routes;
mod streams;
