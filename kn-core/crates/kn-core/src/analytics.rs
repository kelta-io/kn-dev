//! Kn-dev spec p10/17: the platform side of analytics extraction: the grants route
//! ([`grants`]), its maintenance job ([`jobs`]), the cursor-index job ([`index`]) and the health
//! job ([`health`]). The declaration's rules and apply live in
//! `core-analytics` and are bound in `wiring.rs`.

pub mod grants;
pub mod health;
pub mod index;
pub mod jobs;
