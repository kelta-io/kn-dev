//! The report engine (kn-dev spec p11/01): what a definition may say, who may see what of it, and
//! the tables it gives. No I/O: the host reads the records through [`run::Reads`].

#![forbid(unsafe_code)]

pub mod access;
mod blend;
mod calc;
pub mod check;
mod datum;
pub mod drill;
mod filter;
mod format;
mod layout;
pub mod model;
pub mod page;
mod params;
mod plan;
pub mod problem;
pub mod run;
mod shape;
mod sound;

pub use access::{Clock, Facts, Limits, Needs};
pub use check::{Checked, check};
pub use drill::{Asked, Drilled, drill};
pub use page::{Paged, page};
pub use params::ParameterProblem;
pub use run::{Labels, Ran, Reads, RunError, Stopped, admits, run};
pub use sound::Sound;

#[cfg(any(test, feature = "testing"))]
pub mod testing;
