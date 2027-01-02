//! The report engine (kn-dev spec p11/01): what a definition may say, who may see what of it, and
//! the tables it gives. No I/O: the host reads the records through [`run::Reads`].

#![forbid(unsafe_code)]

pub mod access;
mod answer;
pub mod ask;
mod blend;
mod calc;
pub mod check;
pub mod condition;
mod datum;
pub mod drill;
pub mod drivers;
pub mod explain;
pub mod facts;
mod filter;
pub mod fixes;
mod format;
mod layout;
pub mod model;
pub mod page;
mod params;
mod personal;
mod plan;
pub mod problem;
pub mod run;
mod shape;
mod sound;
pub mod sources;
pub mod start;
pub mod summary;
mod words;

pub use access::{Clock, Facts, Limits, Needs};
pub use answer::{Halt, Names, answer, collections as collections_read};
pub use check::{Checked, check};
pub use drill::{Asked, Drilled, drill};
pub use filter::operators;
pub use page::{Paged, page};
pub use params::ParameterProblem;
pub use run::{Labels, Ran, Reads, RunError, Stopped, admits, noting, run};
pub use sound::Sound;
pub use words::{language, language_name};

#[cfg(any(test, feature = "testing"))]
pub mod testing;
