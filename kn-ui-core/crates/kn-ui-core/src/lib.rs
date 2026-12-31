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
mod rich_text;
mod routes;
mod theme;
mod values;
mod view_template;

pub use core::{Output, UiCore};
pub use format::{FIXTURE_LOCALE, FixtureLocale, Locale};
pub use record_view::Body as RecordViewBody;
pub use view_template::Kind as ViewTemplateKind;
