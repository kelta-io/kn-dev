//! The UI core for native apps (kn-dev spec p2/46 R5, R36; a security path, R60): a uniffi object
//! in proc-macro mode, so Swift (and later Kotlin) bindings are generated from this file and no
//! UDL. Documents cross as JSON text, as on the web (R20). The crate is built with
//! `panic = "unwind"`, so uniffi turns a panic at the boundary into a `CoreError` instead of
//! aborting the app (p8/02 R13); the core holds no token and calls no host (R43).
//!
//! The host's calls: R11's `Locale`, the foreign trait [`HostLocale`], synchronous, given to the
//! constructor; and R15's effect loop (`driver`): the foreign traits `Host` and `PatchSink`
//! given to `attach`, the async `run`, and a `ViewSession` per open view.

mod driver;

use std::sync::{Arc, Mutex};

pub use driver::{Host, PatchSink, ViewSession};

use serde_json::Value;

uniffi::setup_scaffolding!();

/// A document that did not parse, or a core the boundary could not reach.
#[derive(Debug, uniffi::Error)]
pub enum CoreError {
    /// The named document is not JSON.
    Json {
        /// Which document: the catalog, the manifest, the context or the input.
        what: String,
    },
    /// A previous call panicked inside the core: its state is unknown, so it answers nothing.
    Poisoned,
    /// The driver's calls need a host: `attach` first.
    NotAttached,
    /// `run` is already running for this host.
    Running,
}

impl std::fmt::Display for CoreError {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Json { what } => write!(out, "{what} is not JSON"),
            Self::Poisoned => out.write_str("the core is unusable after a failure"),
            Self::NotAttached => out.write_str("no host is attached"),
            Self::Running => out.write_str("the effect loop is already running"),
        }
    }
}

fn parse(json: &str, what: &str) -> Result<Value, CoreError> {
    serde_json::from_str(json).map_err(|_| CoreError::Json {
        what: what.to_owned(),
    })
}

/// The host's `Locale` (R11, R33): Swift's `NumberFormatter` and `Date.FormatStyle`, Kotlin's ICU.
/// Both calls are pure lookups needed mid-render, so they are synchronous.
#[uniffi::export(with_foreign)]
pub trait HostLocale: Send + Sync {
    /// The display text of a format spec (`{kind, value, …}` as JSON; kn-protocol
    /// `ui/conformance/format/specs.json`).
    fn format(&self, spec: String) -> String;
    /// The CLDR plural category of `n` (decimal text).
    fn plural(&self, n: String) -> String;
}

/// The core's `Locale` over the host's.
struct Foreign(Arc<dyn HostLocale>);

impl kn_ui_core::Locale for Foreign {
    fn format(&self, spec: &Value) -> String {
        self.0.format(spec.to_string())
    }

    fn plural(&self, n: &str) -> String {
        self.0.plural(n.to_owned())
    }
}

/// One workspace's core (R36).
#[derive(uniffi::Object)]
pub struct UiCore {
    core: Mutex<kn_ui_core::UiCore>,
    driver: Mutex<Option<driver::Attached>>,
    outbox: driver::Outbox,
}

#[uniffi::export]
impl UiCore {
    /// A core for the compiled catalog (an array of entries), the UI manifest and R10's context,
    /// formatting through `locale` (R11); without one, the fixture locale (R52). The manifest's
    /// `principal` carries `id` and, for a binding, `orgNode` (kn-dev spec p9/13 R5), which the core
    /// binds `{"$user": "orgNode"}` to; the boundary passes both through unread.
    #[uniffi::constructor(default(locale = None))]
    pub fn new(
        catalog: String,
        manifest: String,
        context: String,
        locale: Option<Arc<dyn HostLocale>>,
    ) -> Result<Self, CoreError> {
        let catalog = parse(&catalog, "the catalog")?;
        let manifest = parse(&manifest, "the manifest")?;
        let context = parse(&context, "the context")?;
        let core = match locale {
            Some(locale) => kn_ui_core::UiCore::with_locale(
                &catalog,
                manifest,
                context,
                Box::new(Foreign(locale)),
            ),
            None => kn_ui_core::UiCore::new(&catalog, manifest, context),
        };
        Ok(Self {
            core: Mutex::new(core),
            driver: Mutex::new(None),
            outbox: driver::Outbox::default(),
        })
    }

    /// Handles one `core-input.v1` document at `now` (RFC 3339; absent, the context's) and
    /// answers `{patches, effects}` as JSON.
    pub fn handle(&self, input: String, now: Option<String>) -> Result<String, CoreError> {
        let input = parse(&input, "the input")?;
        let mut core = self.core.lock().map_err(|_| CoreError::Poisoned)?;
        Ok(core.handle(&input, now.as_deref()).to_json().to_string())
    }

    /// The current tree of `session`, as JSON.
    pub fn tree(&self, session: String) -> Result<Option<String>, CoreError> {
        let core = self.core.lock().map_err(|_| CoreError::Poisoned)?;
        Ok(core.tree(&session).map(Value::to_string))
    }

    /// The workspace's look (R50, `theme.apply`'s `resolved`) as JSON: what the host draws at start.
    pub fn theme(&self) -> Result<String, CoreError> {
        let core = self.core.lock().map_err(|_| CoreError::Poisoned)?;
        Ok(core.theme().to_string())
    }

    /// A web path to `{route, params}` or `{notFound: true}`, as JSON (R36, p8/02 R50).
    pub fn match_route(&self, path: String) -> Result<String, CoreError> {
        let core = self.core.lock().map_err(|_| CoreError::Poisoned)?;
        Ok(core.match_route(&path).to_string())
    }

    /// Pasted HTML as a canonical `rich-text.v1` document, as JSON (R49).
    pub fn import_html(&self, html: String) -> Result<String, CoreError> {
        let core = self.core.lock().map_err(|_| CoreError::Poisoned)?;
        Ok(core.import_html(&html).to_string())
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::{CoreError, HostLocale, UiCore};

    struct Upper;

    impl HostLocale for Upper {
        fn format(&self, spec: String) -> String {
            let spec: serde_json::Value = serde_json::from_str(&spec).unwrap();
            format!("<{}>", spec["value"].as_str().unwrap_or_default())
        }

        fn plural(&self, _n: String) -> String {
            "other".into()
        }
    }

    #[test]
    fn a_host_locale_draws_the_texts() {
        let core = UiCore::new(
            "[]".into(),
            "{}".into(),
            r#"{"now":"2026-11-28T00:00:00Z","timeZone":"UTC","locale":"en","renderer":"apple"}"#
                .into(),
            Some(Arc::new(Upper)),
        );
        assert!(core.is_ok());
    }

    #[test]
    fn the_look_at_start_follows_the_appearance() {
        let core = UiCore::new(
            "[]".into(),
            "{}".into(),
            r#"{"now":"2026-11-28T00:00:00Z","timeZone":"UTC","locale":"en","renderer":"apple","appearance":{"prefersDark":true}}"#
                .into(),
            None,
        )
        .expect("a core");
        let look: serde_json::Value =
            serde_json::from_str(&core.theme().expect("the look")).expect("JSON");
        assert_eq!(look["resolved"], "dark");
        assert_eq!(look["density"], "normal", "kn-dev spec ops/ui-ledger R20");
    }

    #[test]
    fn a_document_that_is_not_json_is_an_error() {
        assert!(matches!(
            UiCore::new("[".into(), "{}".into(), "{}".into(), None),
            Err(CoreError::Json { .. })
        ));
        let core = UiCore::new(
            "[]".into(),
            "{}".into(),
            r#"{"now":"2026-11-28T00:00:00Z","timeZone":"UTC","locale":"en","renderer":"apple"}"#
                .into(),
            None,
        )
        .unwrap();
        assert!(matches!(
            core.handle("{".into(), None),
            Err(CoreError::Json { .. })
        ));
        let output: serde_json::Value = serde_json::from_str(
            &core
                .handle(r#"{"kind":"close","session":"s9"}"#.into(), None)
                .unwrap(),
        )
        .unwrap();
        assert!(output["patches"].is_array() && output["effects"].is_array());
    }
}
