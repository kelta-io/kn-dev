//! The report engine (kn-dev spec p11/01): what a definition may say, who may see what of it, and
//! the tables it gives. No I/O: the host reads the records through [`run::Reads`].

#![forbid(unsafe_code)]

pub mod access;
mod blend;
mod calc;
pub mod check;
mod datum;
mod filter;
mod format;
pub mod model;
mod params;
mod plan;
pub mod problem;
pub mod run;
mod shape;
mod sound;

pub use access::{Clock, Facts, Limits, Needs};
pub use check::{Checked, check};
pub use params::ParameterProblem;
pub use run::{Labels, Ran, Reads, RunError, Stopped, run};
pub use sound::Sound;

#[cfg(any(test, feature = "testing"))]
pub mod testing;
