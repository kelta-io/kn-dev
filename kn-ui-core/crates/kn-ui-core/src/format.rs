//! A value as display text (kn-dev spec p2/46 R11, R33): the step from a format to what is drawn is
//! `kn-value-format`'s, shared with a report's files and the document renderer (spec p8/45 R19).

use kn_value_format::Zone;
pub use kn_value_format::{FIXTURE_LOCALE, FixtureLocale, Locale};
pub(crate) use kn_value_format::{MISSING, instant_of};
use serde_json::Value;

/// `value` as display text, its instants on the clock of `time_zone`.
pub(crate) fn format_value(
    value: &Value,
    format: Option<&Value>,
    time_zone: &str,
    locale: &dyn Locale,
) -> String {
    kn_value_format::format_value(value, format, Zone::Named(time_zone), locale)
}
