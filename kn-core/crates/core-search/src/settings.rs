//! The `search.*` settings (spec p2/32 §9.9), read per use: a tenant view on a request path, the
//! platform view in the background task. Each has a seeded default; the fallbacks here are the
//! same defaults, for a view that cannot answer.

use std::time::Duration;

use kn_settings::View;

/// The text-search configuration of `fulltext` rows.
pub const TEXT_CONFIG: &str = "search.text-config";

/// What one search reads (tenant view).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QuerySettings {
    /// `search.text-config`.
    pub text_config: String,
    /// `search.query.min-length`.
    pub min_length: usize,
    /// `search.query.min-prefix-length`.
    pub min_prefix: usize,
    /// `search.page.default-size`, clamped to `max_size`.
    pub default_size: u64,
    /// `search.page.max-size`.
    pub max_size: u64,
    /// `search.label.max-length`.
    pub label_max: usize,
    /// `search.page.overfetch`.
    pub overfetch: u64,
    /// `search.query.max-length`.
    pub max_length: usize,
    /// `search.query.max-terms`.
    pub max_terms: usize,
}

fn size(view: &View, key: &str, fallback: u64) -> usize {
    usize::try_from(view.u64_or(key, fallback)).unwrap_or(usize::MAX)
}

impl QuerySettings {
    /// The values of `view`.
    pub fn of(view: &View) -> Self {
        let max_size = view.u64_or("search.page.max-size", 100).clamp(1, 100);
        Self {
            text_config: text_config(view),
            min_length: size(view, "search.query.min-length", 3),
            min_prefix: size(view, "search.query.min-prefix-length", 3),
            default_size: view.u64_or("search.page.default-size", 20).clamp(1, max_size),
            max_size,
            label_max: size(view, "search.label.max-length", 500).min(500),
            overfetch: view.u64_or("search.page.overfetch", 2).max(1),
            max_length: size(view, "search.query.max-length", 256),
            max_terms: size(view, "search.query.max-terms", 16),
        }
    }
}

/// `search.text-config` of `view`.
pub fn text_config(view: &View) -> String {
    view.get_or(TEXT_CONFIG, "english".to_owned())
}

/// What the indexer and the background task read (platform view).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IndexSettings {
    /// `search.index.max-field-bytes`.
    pub max_field_bytes: usize,
    /// `search.reindex.batch-size`.
    pub batch_size: i64,
    /// `search.reindex.poll-seconds`.
    pub poll: Duration,
    /// `search.reindex.max-attempts`.
    pub max_job_attempts: i32,
    /// `search.reindex.lease-seconds`.
    pub lease: Duration,
    /// `search.retry.base-delay-seconds`.
    pub retry_base: Duration,
    /// `search.retry.max-attempts`.
    pub retry_max_attempts: i32,
    /// `search.retry.max-delay-seconds`.
    pub retry_max_delay: Duration,
    /// `search.coverage.interval-seconds`.
    pub coverage_interval: Duration,
    /// `search.coverage.grace-seconds`.
    pub coverage_grace: Duration,
}

impl IndexSettings {
    /// The values of `view`.
    pub fn of(view: &View) -> Self {
        let int = |key: &str, fallback: u64| i32::try_from(view.u64_or(key, fallback)).unwrap_or(i32::MAX);
        Self {
            max_field_bytes: size(view, "search.index.max-field-bytes", 262_144),
            batch_size: i64::try_from(view.u64_or("search.reindex.batch-size", 500))
                .unwrap_or(500)
                .max(1),
            poll: view.seconds_or("search.reindex.poll-seconds", Duration::from_secs(15)),
            max_job_attempts: int("search.reindex.max-attempts", 5),
            lease: view.seconds_or("search.reindex.lease-seconds", Duration::from_secs(120)),
            retry_base: view.seconds_or("search.retry.base-delay-seconds", Duration::from_secs(30)),
            retry_max_attempts: int("search.retry.max-attempts", 10),
            retry_max_delay: view.seconds_or("search.retry.max-delay-seconds", Duration::from_secs(3600)),
            coverage_interval: view.seconds_or("search.coverage.interval-seconds", Duration::from_secs(3600)),
            coverage_grace: view.seconds_or("search.coverage.grace-seconds", Duration::from_secs(300)),
        }
    }
}
