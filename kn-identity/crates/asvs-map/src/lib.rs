//! The `asvs-map` check (spec p1/09a Q15, finding 10).
//!
//! `docs/asvs.json` lists every OWASP ASVS 5.0.0 level 1 and level 2 requirement of the chapters
//! kn-identity is held to, and maps each one to what holds it: tests of this workspace, tests of
//! another `kn-*` repo, in-repo files (documentation or configuration), a planned change, or a
//! reason why it does not apply. This crate has no code: its tests are the check, so
//! `ci / Quality Gate` runs it with the rest of the workspace. It fails when a requirement id of
//! those chapters is missing, unknown or out of order, when an entry holds nothing, and when a
//! named in-repo test or file does not exist. See `.claude/docs/asvs.md`.

#[cfg(test)]
mod tests;
