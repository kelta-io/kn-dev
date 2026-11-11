//! The module host's core (Phase 4). **Security path** (CODEOWNERS; kn-dev CLAUDE.md rule 10):
//! module-host code.
//!
//! - Spec p4/01: manifest v2, the fetch of a module version through `kn-egress`, the platform
//!   registry and a tenant's own versions, the `module-versions` routes and the distribution's
//!   module seed.
//! - Spec p4/02: service principals, the key ring and the signer of module calls.
//!
//! This is the crate's skeleton: each slice adds its modules here.
