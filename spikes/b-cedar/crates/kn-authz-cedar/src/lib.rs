//! Spike (b): compile Kelta's authorization inputs (profiles, object/field/system permissions,
//! custom rules, owner scope, record shares) to a Cedar schema + policy set per tenant.

pub mod cel_derive;
pub mod cel_fallback;
pub mod cel_translate;
pub mod compile;
pub mod model;
pub mod request;
pub mod residual_sql;
pub mod slice;
pub mod table;
