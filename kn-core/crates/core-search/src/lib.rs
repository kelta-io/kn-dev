//! Search (spec p2/32). A signed-in caller searches every user collection of the tenant with
//! one request and sees only what the record API would let them read; the index is kept right by
//! a work consumer that re-reads each record, retries what failed, durable reindex jobs and a
//! scheduled coverage check that repairs per record.
//!
//! - [`tokenize`]: the one tokenizer of index values and queries (§9.2).
//! - [`backend`]: [`backend::SearchBackend`] and its PostgreSQL implementation over
//!   `kn_data.search_document`, one row per indexable field value (§9.3, §9.4).
//! - [`indexer`]: one record's index rows, re-read under the collection's `FOR SHARE` and a
//!   per-record advisory lock (§9.5).
//! - [`consumer`]: the `kn-core-search-indexer` work consumer on `KELTA_RECORDS` (§9.5).
//! - [`jobs`]: the `search reindex` background task: failed-record retries, reindex jobs and
//!   coverage checks (§9.5, §9.7, §9.8).
//! - [`api`]: `GET /{slug}/api/_search`, `GET /{slug}/api/admin/search-indexes`,
//!   `POST /{slug}/api/admin/search-reindexes`, `GET /{slug}/api/admin/search-reindexes/{id}`.
//! - [`settings`]: the `search.*` settings (§9.9).
//! - [`database`]: the `search database settings` startup report (C20, C22).
//!
//! The indexability rule is `core_model::search` and the definition side (purge and enqueue in
//! a definition write's transaction) is `core_storage::search`.

pub mod api;
pub mod backend;
pub mod consumer;
pub mod database;
pub mod indexer;
pub mod jobs;
pub mod metrics;
pub mod settings;
pub mod tokenize;

#[cfg(test)]
mod tests;
