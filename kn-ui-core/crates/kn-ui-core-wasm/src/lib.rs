//! The UI core for the web (kn-dev spec p2/46 R4, R11, R16; a security path, R60): one
//! synchronous call per input. Every document crosses as JSON text (R20): the catalog, the
//! manifest and the host context at construction, then `core-input.v1` in and
//! `{patches, effects}` out. There is no future and no effect callback: the TS driver carries out
//! each effect and hands the answer back as the next input. The one call into the host is R11's
//! `Locale` (`format(spec)`, `plural(n)`), a synchronous JS object given to the constructor.

use std::cell::RefCell;

use serde_json::Value;
use wasm_bindgen::prelude::*;

#[wasm_bindgen]
extern "C" {
    /// The host's `Locale` (R11): `{format(specJson): string, plural(n): string}`.
    pub type JsLocale;

    #[wasm_bindgen(method, catch)]
    fn format(this: &JsLocale, spec: &str) -> Result<String, JsValue>;

    #[wasm_bindgen(method, catch)]
    fn plural(this: &JsLocale, n: &str) -> Result<String, JsValue>;
}

thread_local! {
    /// Each core's JS locale, by slot: the core's `Locale` must be `Send + Sync`, a JS object is
    /// neither, and the web's WASM runs on one thread, so the core holds only the slot.
    static LOCALES: RefCell<Vec<Option<JsLocale>>> = const { RefCell::new(Vec::new()) };
}

/// A core's handle on its slot of [`LOCALES`].
struct WebLocale {
    slot: usize,
}

impl WebLocale {
    fn call(&self, run: impl FnOnce(&JsLocale) -> Result<String, JsValue>) -> Option<String> {
        LOCALES.with(|locales| {
            locales
                .borrow()
                .get(self.slot)
                .and_then(Option::as_ref)
                .and_then(|locale| run(locale).ok())
        })
    }
}

impl kn_ui_core::Locale for WebLocale {
    fn format(&self, spec: &Value) -> String {
        // A host that throws draws the dash, as a value no format can read.
        self.call(|locale| locale.format(&spec.to_string()))
            .unwrap_or_else(|| "—".to_owned())
    }

    fn plural(&self, n: &str) -> String {
        self.call(|locale| locale.plural(n))
            .unwrap_or_else(|| "other".to_owned())
    }
}

fn keep(locale: JsLocale) -> usize {
    LOCALES.with(|locales| {
        let mut locales = locales.borrow_mut();
        match locales.iter().position(Option::is_none) {
            Some(free) => {
                locales[free] = Some(locale);
                free
            }
            None => {
                locales.push(Some(locale));
                locales.len() - 1
            }
        }
    })
}

fn parse(json: &str, what: &str) -> Result<Value, JsError> {
    serde_json::from_str(json).map_err(|_| JsError::new(&format!("{what} is not JSON")))
}

/// The geometry of a `kn.chart` model at a size, as JSON (kn-dev spec p11/04 R31): the plot, ticks,
/// marks and paths. Pure: it needs no core.
#[wasm_bindgen(js_name = chartGeometry)]
pub fn chart_geometry(model: &str, width: f64, height: f64) -> Result<String, JsError> {
    Ok(kn_chart::geometry(&parse(model, "the model")?, width, height).to_json())
}

/// Which charts fit a data set of `shape`, best first, as JSON (kn-dev spec p11/04 R23).
#[wasm_bindgen(js_name = chartSuggest)]
pub fn chart_suggest(shape: &str) -> Result<String, JsError> {
    Ok(kn_chart::suggest_json(&parse(shape, "the shape")?).to_string())
}

/// One workspace's core (R36).
#[wasm_bindgen]
pub struct UiCore {
    core: kn_ui_core::UiCore,
    slot: Option<usize>,
}

impl Drop for UiCore {
    fn drop(&mut self) {
        if let Some(slot) = self.slot {
            LOCALES.with(|locales| {
                if let Some(kept) = locales.borrow_mut().get_mut(slot) {
                    *kept = None;
                }
            });
        }
    }
}

#[wasm_bindgen]
impl UiCore {
    /// A core for the compiled catalog (an array of entries), the UI manifest and R10's context,
    /// formatting through `locale` (R11); without one, the fixture locale (R52). The manifest's
    /// `principal` carries `id` and, for a binding, `orgNode` (kn-dev spec p9/13 R5), which the core
    /// binds `{"$user": "orgNode"}` to; the boundary passes both through unread.
    #[wasm_bindgen(constructor)]
    pub fn new(
        catalog: &str,
        manifest: &str,
        context: &str,
        locale: Option<JsLocale>,
    ) -> Result<UiCore, JsError> {
        let catalog = parse(catalog, "the catalog")?;
        let manifest = parse(manifest, "the manifest")?;
        let context = parse(context, "the context")?;
        Ok(match locale {
            Some(locale) => {
                let slot = keep(locale);
                Self {
                    core: kn_ui_core::UiCore::with_locale(
                        &catalog,
                        manifest,
                        context,
                        Box::new(WebLocale { slot }),
                    ),
                    slot: Some(slot),
                }
            }
            None => Self {
                core: kn_ui_core::UiCore::new(&catalog, manifest, context),
                slot: None,
            },
        })
    }

    /// Handles one `core-input.v1` document at `now` (an RFC 3339 instant; absent, the context's)
    /// and answers `{patches, effects}`.
    pub fn handle(&mut self, input: &str, now: Option<String>) -> Result<String, JsError> {
        let input = parse(input, "the input")?;
        Ok(self
            .core
            .handle(&input, now.as_deref())
            .to_json()
            .to_string())
    }

    /// The current tree of `session`, as JSON, for a host that mounts late.
    pub fn tree(&self, session: &str) -> Option<String> {
        self.core.tree(session).map(Value::to_string)
    }

    /// The workspace's look (R50, `theme.apply`'s `resolved`) as JSON: what the host draws at start.
    pub fn theme(&self) -> String {
        self.core.theme().to_string()
    }

    /// A web path to `{route, params}` or `{notFound: true}`, as JSON (R36).
    #[wasm_bindgen(js_name = matchRoute)]
    pub fn match_route(&self, path: &str) -> String {
        self.core.match_route(path).to_string()
    }

    /// Pasted HTML as a canonical `rich-text.v1` document, as JSON (R49).
    #[wasm_bindgen(js_name = importHtml)]
    pub fn import_html(&self, html: &str) -> String {
        self.core.import_html(html).to_string()
    }

    /// The default record page of a collection definition (the `attributes` of
    /// `/api/collection-definitions/{name}`, as JSON) as a `view.v1` definition, as JSON, at the
    /// served catalog's versions (ops/ui-ledger R23: the page builder's start). `body` is `fields`
    /// or `generated`. Pure: it touches no session.
    #[wasm_bindgen(js_name = defaultRecordView)]
    pub fn default_record_view(&self, definition: &str, body: &str) -> Result<String, JsError> {
        let definition = parse(definition, "the definition")?;
        let body = kn_ui_core::RecordViewBody::parse(body)
            .ok_or_else(|| JsError::new("the body is `fields` or `generated`"))?;
        self.core
            .default_record_view(&definition, body)
            .map(|view| view.to_string())
            .map_err(|problem| JsError::new(&problem))
    }

    /// Fills a view template (the row's `definition`, as JSON) of `kind` (`view` or
    /// `detail.page`) against a collection definition (as for `defaultRecordView`): the JSON of
    /// `{definition, omitted}` or `{unavailable, omitted}` (kn-dev spec p8/33 R7). Pure.
    #[wasm_bindgen(js_name = fillViewTemplate)]
    pub fn fill_view_template(
        &self,
        template: &str,
        kind: &str,
        collection: &str,
    ) -> Result<String, JsError> {
        let template = parse(template, "the template")?;
        let kind = kn_ui_core::ViewTemplateKind::parse(kind)
            .ok_or_else(|| JsError::new("the kind is `view` or `detail.page`"))?;
        let collection = parse(collection, "the definition")?;
        Ok(self
            .core
            .fill_view_template(&template, kind, &collection)
            .to_string())
    }
}
