//! The shared UI core (kn-dev spec p2/46): one Rust crate that turns a view's metadata and its
//! data into a platform-neutral render tree, for every renderer (web through WASM, Apple through
//! FFI). It is sans-I/O: the host carries out each effect it asks for (a request, a timer, a
//! realtime frame, a navigation) and hands back the answer as the next input.
//!
//! `UiCore::handle(input, now)` takes one `core-input.v1` document and answers at most one
//! `render-patch.v1` per session plus a list of `core-effect.v1` documents. kn-protocol
//! `ui/conformance/render/` holds the fixtures every runner replays (R52–R54).

mod admission;
mod check;
mod controller;
mod core;
mod daterange;
mod diff;
mod display;
mod egress;
mod exact;
mod fields;
mod format;
mod io;
mod json;
mod models;
mod normalize;
mod project;
mod query;
mod read_only;
mod record_view;
mod relative;
mod report;
mod report_from_list;
mod rich_text;
mod routes;
mod theme;
mod values;
mod view_template;

pub use core::{Output, UiCore};
pub use format::{FIXTURE_LOCALE, FixtureLocale, Locale};

/// A renderer's own words: the message `key` of `messages` with `values` in place, as the core
/// writes its texts. For a renderer on the core's own side of the boundary (kn-dev spec p11/05 R3);
/// the web and Apple have theirs.
pub fn message_text(
    messages: &serde_json::Value,
    key: &str,
    values: &serde_json::Map<String, serde_json::Value>,
    locale: &dyn Locale,
) -> Option<String> {
    controller::filled(messages.get(key)?, values, locale)
}

/// The words of a report's dataset (`report-result.v1`) as its page writes them, for what core
/// writes without a page: a workbook or a CSV (kn-dev spec p11/05 R10–R12).
pub struct ReportWords<'a> {
    /// Every message by key.
    pub messages: &'a serde_json::Value,
    /// The run's zone.
    pub time_zone: &'a str,
    /// The host's `format` and `plural`.
    pub locale: &'a dyn Locale,
}

impl ReportWords<'_> {
    fn with<T>(&self, read: impl FnOnce(&report::DataWords<'_>) -> T) -> T {
        let say = |key: &str, values: &[(&str, serde_json::Value)]| {
            let values = values
                .iter()
                .map(|(name, value)| ((*name).to_owned(), value.clone()));
            message_text(self.messages, key, &values.collect(), self.locale)
                .unwrap_or_else(|| key.to_owned())
        };
        read(&report::DataWords::new(&say, self.time_zone, self.locale))
    }

    /// A group's key, or a record's field, of `column`.
    #[must_use]
    pub fn key(&self, column: &serde_json::Value, key: &serde_json::Value) -> String {
        self.with(|words| words.key_label(column, key))
    }

    /// What a finished dataset says about itself: what was hidden, and its notes.
    #[must_use]
    pub fn notes(&self, dataset: &serde_json::Value) -> Vec<String> {
        self.with(|words| words.notes(dataset))
    }

    /// Why a dataset did not run; `None` when it did.
    #[must_use]
    pub fn stopped(&self, dataset: &serde_json::Value) -> Option<String> {
        self.with(|words| words.stopped(dataset))
    }
}

pub use record_view::Body as RecordViewBody;
pub use report::address_text as report_address_text;
pub use view_template::Kind as ViewTemplateKind;
