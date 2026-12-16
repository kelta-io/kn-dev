//! Kn-dev spec p10/17: the platform side of analytics extraction: the grants route
//! ([`grants`]) and its maintenance job ([`jobs`]). The declaration's rules and apply live in
//! `core-analytics` and are bound in `wiring.rs`.

pub mod grants;
pub mod jobs;
