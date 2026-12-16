//! Calculation runs, the pure part (kn-dev spec p10/06): [`hash`] (R32), [`stages`] (R8) and
//! [`policy`] (R24). No database and no I/O: the run engine in kn-core calls these.

pub mod hash;
pub mod policy;
pub mod stages;
