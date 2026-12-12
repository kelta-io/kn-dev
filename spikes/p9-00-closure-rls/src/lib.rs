//! Spike p9/00: closure-table RLS for the org tree (kn-dev spec `specs/p9/00-closure-rls-spike.md`).
//! Throwaway: slices 01 and 03 write their own code from `RESULT.md`.

pub mod data;
pub mod db;
pub mod harness;
pub mod moves;
pub mod queries;
pub mod schema;
pub mod stats;
pub mod tree;
