//! What kn-core resolves in a template before a render (kn-dev spec p6/12 C9, C14, C15; build
//! notes B1 → The WIT): colour tokens to the theme's light `#rrggbb`, `style.color` to the
//! theme's `fg` when absent, a default `fileName` (the template's label and the root's display
//! value), the document's locale and time zone, and its cleaned name.

use serde_json::{Map, Value, json};
use unicode_normalization::UnicodeNormalization as _;

/// `@kn/ui`'s built-in light map (`kn-sdk-web/packages/ui/src/tokens.ts` `LIGHT`): the colours
/// of a template whose tenant has no active theme. A test pins it to the TypeScript source.
pub const LIGHT: [(&str, &str); 17] = [
    ("bg", "#f4f6f8"),
    ("surface", "#ffffff"),
    ("muted", "#fafbfc"),
    ("accent", "#e9ecf0"),
    ("fg", "#161a21"),
    ("muted-fg", "#5b6472"),
    ("border", "#dce0e6"),
    ("input-border", "#828a98"),
    ("primary", "#3554d1"),
    ("primary-hover", "#2a44b0"),
    ("primary-fg", "#ffffff"),
    ("danger", "#b42318"),
    ("danger-fg", "#ffffff"),
    ("success", "#1c6b45"),
    ("warning", "#8a5300"),
    ("info", "#0b5a93"),
    ("ring", "#3554d1"),
];

/// The built-in light map as a token map.
pub fn built_in_light() -> Map<String, Value> {
    LIGHT.iter().map(|(k, v)| ((*k).to_owned(), json!(v))).collect()
}

/// The light map of a `ui-themes` row's `tokens`, or `None` when it has none.
pub fn light_of(tokens: &Value) -> Option<Map<String, Value>> {
    tokens.get("light").and_then(Value::as_object).cloned()
}

fn resolve_colors(value: &mut Value, light: &Map<String, Value>) {
    match value {
        Value::Object(map) => {
            for (key, member) in map.iter_mut() {
                if key == "color"
                    && let Value::String(token) = member
                    && !token.starts_with('#')
                    && let Some(hex) = light.get(token.as_str())
                {
                    *member = hex.clone();
                    continue;
                }
                resolve_colors(member, light);
            }
        }
        Value::Array(items) => {
            for item in items {
                resolve_colors(item, light);
            }
        }
        _ => {}
    }
}

/// The members of kn-protocol's `document-template.v1`: the only ones the renderer takes (it
/// refuses any other, and a stored item also carries its id and audit fields).
fn template_members() -> &'static [String] {
    static MEMBERS: std::sync::LazyLock<Vec<String>> = std::sync::LazyLock::new(|| {
        core_model::protocol::schema(crate::templates::SCHEMA)
            .and_then(|schema| schema.document.get("properties"))
            .and_then(Value::as_object)
            .map(|properties| properties.keys().cloned().collect())
            .unwrap_or_default()
    });
    &MEMBERS
}

/// The template item the renderer takes: `item`'s `document-template.v1` members that are not
/// `null`, with every colour token resolved in `light`, `style.color` defaulted to `fg`, and,
/// when it has no `fileName`, one of its `label` and the root's `display` field (the plan reads
/// that field at `/fileName`).
pub fn render_template(item: &Map<String, Value>, light: &Map<String, Value>, display: Option<&str>) -> Value {
    let members = template_members();
    let mut template = Value::Object(
        item.iter()
            .filter(|(name, value)| !value.is_null() && members.iter().any(|member| member == *name))
            .map(|(name, value)| (name.clone(), value.clone()))
            .collect(),
    );
    resolve_colors(&mut template, light);
    if let Some(map) = template.as_object_mut() {
        let fg = light.get("fg").cloned().unwrap_or_else(|| json!("#000000"));
        let style = map.entry("style").or_insert_with(|| json!({}));
        if let Some(style) = style.as_object_mut() {
            style.entry("color").or_insert(fg);
        }
        if map.get("fileName").is_none_or(Value::is_null) {
            let label = map
                .get("label")
                .and_then(Value::as_str)
                .unwrap_or("Document")
                .to_owned();
            let mut inlines = vec![json!({"type": "text", "text": label})];
            if let Some(display) = display {
                inlines.push(json!({"type": "text", "text": " "}));
                inlines.push(json!({"type": "field", "path": display}));
            }
            map.insert("fileName".to_owned(), Value::Array(inlines));
        }
    }
    template
}

/// The title of every laid-out form: the PDF is only a page to draw on, and its own title is the
/// form's (kn-dev spec p6/18 R16).
const LAYOUT_TITLE: &str = "Form";

/// A form's layout as the renderer's template (p6/18 R16): its colours resolved in `light`, and the
/// template's `statement` in the place of its node.
pub fn layout_template(layout: &Map<String, Value>, statement: &str, light: &Map<String, Value>) -> Value {
    const MEMBERS: [&str; 6] = ["page", "style", "header", "footer", "firstPage", "body"];
    let members = layout
        .iter()
        .filter(|(name, value)| !value.is_null() && MEMBERS.contains(&name.as_str()))
        .map(|(name, value)| (name.clone(), value.clone()));
    let mut template: Map<String, Value> = members.collect();
    template.insert("label".to_owned(), json!(LAYOUT_TITLE));
    for region in template.values_mut() {
        put_statement(region, statement);
    }
    render_template(&template, light, None)
}

fn put_statement(value: &mut Value, statement: &str) {
    match value {
        Value::Object(map) if map.get("type").and_then(Value::as_str) == Some("statement") => {
            *value = json!({"type": "text", "text": statement});
        }
        Value::Object(map) => map.values_mut().for_each(|member| put_statement(member, statement)),
        Value::Array(items) => items.iter_mut().for_each(|item| put_statement(item, statement)),
        _ => {}
    }
}

/// The longest name before `.pdf`, in characters (spec p6/12 → The document).
pub const MAX_NAME_CHARS: usize = 200;

/// A document's name from the renderer's `fileName` texts (C15, spec p6/04's cleaning): NFC, no
/// path, no control or bidi character, 1–200 characters, `.pdf` appended; `fallback` when the
/// texts clean to nothing.
pub fn document_name(texts: &[String], fallback: &str) -> String {
    let removed =
        |c: char| c.is_control() || ('\u{202A}'..='\u{202E}').contains(&c) || ('\u{2066}'..='\u{2069}').contains(&c);
    let clean = |text: &str| -> String {
        let normalized: String = text.nfc().collect();
        normalized
            .chars()
            .map(|c| if c == '/' || c == '\\' { '-' } else { c })
            .filter(|c| !removed(*c))
            .collect::<String>()
            .trim()
            .to_owned()
    };
    let mut name = clean(&texts.concat());
    if name.is_empty() {
        name = clean(fallback);
    }
    if name.is_empty() {
        name = "document".to_owned();
    }
    let mut name: String = name.chars().take(MAX_NAME_CHARS).collect();
    name.push_str(".pdf");
    name
}

/// Whether `value` is a locale C14 accepts.
pub fn is_locale(value: &str) -> bool {
    let (language, region) = value.split_once('_').map_or((value, None), |(l, r)| (l, Some(r)));
    (2..=3).contains(&language.len())
        && language.chars().all(|c| c.is_ascii_lowercase())
        && region.is_none_or(|r| r.len() == 2 && r.chars().all(|c| c.is_ascii_uppercase()))
}

/// Where a template's locale or time zone comes from (C14).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Source {
    /// The tenant's default.
    Tenant,
    /// The generator's own.
    Generator,
    /// A field of the root record, by path.
    Field(String),
    /// The template's value.
    Fixed(String),
}

/// The source of `item`'s `member` (`locale` or `timeZone`); `tenant` when absent.
pub fn source(item: &Map<String, Value>, member: &str) -> Source {
    let Some(spec) = item.get(member).and_then(Value::as_object) else {
        return Source::Tenant;
    };
    let text = |name: &str| spec.get(name).and_then(Value::as_str).unwrap_or_default().to_owned();
    match spec.get("source").and_then(Value::as_str) {
        Some("generator") => Source::Generator,
        Some("field") => Source::Field(text("field")),
        Some("fixed") => Source::Fixed(text("value")),
        _ => Source::Tenant,
    }
}

/// The field path a `field` source reads, for the plan (C15).
pub fn field_sources(item: &Map<String, Value>) -> Vec<String> {
    ["locale", "timeZone"]
        .into_iter()
        .filter_map(|member| match source(item, member) {
            Source::Field(path) => Some(path),
            _ => None,
        })
        .collect()
}

/// One resolved choice and whether it fell back to the tenant's (a `fallback` warning).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Chosen {
    /// The value.
    pub value: String,
    /// Whether the source's value was empty or unknown.
    pub fell_back: bool,
}

/// C14's choice: the source's value when `known` accepts it, else the tenant's.
pub fn choose(
    source: &Source,
    tenant: &str,
    generator: Option<&str>,
    field: Option<&str>,
    known: impl Fn(&str) -> bool,
) -> Chosen {
    let candidate = match source {
        Source::Tenant => {
            return Chosen {
                value: tenant.to_owned(),
                fell_back: false,
            };
        }
        Source::Generator => generator,
        Source::Field(_) => field,
        Source::Fixed(value) => Some(value.as_str()),
    };
    match candidate.map(str::trim).filter(|v| !v.is_empty() && known(v)) {
        Some(value) => Chosen {
            value: value.to_owned(),
            fell_back: false,
        },
        None => Chosen {
            value: tenant.to_owned(),
            fell_back: true,
        },
    }
}

#[cfg(test)]
mod tests;
