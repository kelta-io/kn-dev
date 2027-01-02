//! What a value format (kn-protocol `schemas/ui/value-format.v1`) draws (kn-dev spec p8/45 R19),
//! in two parts:
//!
//! - [`format_value`], the step from a value and its format to what is drawn: default digits, exact
//!   rounding, `scale`, `dateForm`, bytes and durations. It asks a [`Locale`] for each text. Every
//!   user has this one: kn-ui-core (the web and Apple), a report's files and the document renderer.
//! - [`Glyphs`], with the feature `icu`: the [`Locale`] on ICU4X's compiled CLDR data, for what the
//!   server draws itself.

mod exact;
mod format;
#[cfg(feature = "icu")]
mod glyphs;
mod number;
mod zone;

pub use exact::{Decimal, Rounding, is_decimal_text};
pub use format::{FIXTURE_LOCALE, FixtureLocale, Locale, MISSING, format_value, instant_of};
#[cfg(feature = "icu")]
pub use glyphs::{Glyphs, symbol};
pub use number::{js_float, js_number};
pub use zone::{Zone, time_zone};
