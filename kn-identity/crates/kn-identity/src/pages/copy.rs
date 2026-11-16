//! The tenant pages' copy (kn-dev spec p5/02 → Copy): every user-visible string is a `ui-messages`
//! key of area `identity` under `module.kn-identity.`. kn-identity embeds its packaged rows
//! (`package/records/ui-messages.json`, byte-identical to kn-protocol's
//! `modules/kn-identity/package/records/ui-messages.json`): the fallback when core cannot be read,
//! and, one key at a time, for a key the sign-in data lacks.

use std::collections::BTreeMap;
use std::sync::{Arc, LazyLock};

use serde::Deserialize;

/// The packaged copy, as kn-protocol ships it.
pub const PACKAGED_JSON: &str = include_str!("../../package/records/ui-messages.json");

/// Every key kn-identity's package ships starts with this.
pub const PREFIX: &str = "module.kn-identity.";

/// The locale the packaged copy is in.
pub const PACKAGED_LOCALE: &str = "en";

/// How many locale tags kn-identity sends core.
pub const MAX_LOCALES: usize = 8;

/// The `ui-messages` locale field's length limit.
const MAX_LOCALE_CHARS: usize = 20;

#[derive(Deserialize)]
struct Package {
    records: Vec<Row>,
}

#[derive(Deserialize)]
struct Row {
    key: String,
    locale: String,
    text: String,
}

/// The packaged `en` texts by key. A file that does not parse is a build error the tests catch;
/// it reads as no rows, so every page shows keys rather than failing.
static PACKAGED: LazyLock<BTreeMap<String, String>> = LazyLock::new(|| {
    serde_json::from_str::<Package>(PACKAGED_JSON)
        .map(|package| {
            package
                .records
                .into_iter()
                .filter(|row| row.locale == PACKAGED_LOCALE)
                .map(|row| (row.key, row.text))
                .collect()
        })
        .unwrap_or_else(|error| {
            tracing::error!(%error, "the packaged copy does not parse");
            BTreeMap::new()
        })
});

/// The packaged `en` texts by key.
pub fn packaged() -> &'static BTreeMap<String, String> {
    &PACKAGED
}

/// A copy key (`module.kn-identity.…`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Key(pub &'static str);

impl Key {
    /// The packaged `en` text (the key itself when the package lacks it; a test forbids that).
    pub fn en(self) -> &'static str {
        PACKAGED.get(self.0).map_or(self.0, String::as_str)
    }
}

/// A text to show: a key and its placeholder values (`{min}`, `{max}`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Message {
    /// The key.
    pub key: Key,
    /// The placeholder values.
    pub params: Vec<(&'static str, String)>,
}

impl Message {
    /// A text with placeholder values.
    pub fn with(key: Key, params: Vec<(&'static str, String)>) -> Self {
        Self { key, params }
    }

    /// The packaged `en` text, placeholders filled: what an API error's `detail` says.
    pub fn en(&self) -> String {
        fill(self.key.en(), &self.params)
    }
}

impl From<Key> for Message {
    fn from(key: Key) -> Self {
        Self {
            key,
            params: Vec::new(),
        }
    }
}

impl std::fmt::Display for Message {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.en())
    }
}

/// `text` with each `{name}` of `params` replaced by its value. A text is plain: the templates
/// escape the result.
pub fn fill(text: &str, params: &[(&str, String)]) -> String {
    let mut out = text.to_owned();
    for (name, value) in params {
        out = out.replace(&format!("{{{name}}}"), value);
    }
    out
}

/// One render's copy: the sign-in data's texts, the packaged one for each key they lack, and the
/// tenant display name for `{tenant}`.
#[derive(Clone, Debug)]
pub struct Texts {
    lang: String,
    messages: Arc<BTreeMap<String, String>>,
    tenant: Option<String>,
}

impl Texts {
    /// The packaged copy (built-in pages, and every tenant page when core cannot be read).
    pub fn packaged(tenant: Option<&str>) -> Self {
        Self {
            lang: PACKAGED_LOCALE.to_owned(),
            messages: Arc::default(),
            tenant: tenant.map(str::to_owned),
        }
    }

    /// The sign-in data's copy in `locale`.
    pub fn of(locale: &str, messages: BTreeMap<String, String>, tenant: Option<&str>) -> Self {
        let lower = locale.to_ascii_lowercase();
        let lang = if is_locale(&lower) {
            lower
        } else {
            PACKAGED_LOCALE.to_owned()
        };
        Self {
            lang,
            messages: Arc::new(messages),
            tenant: tenant.map(str::to_owned),
        }
    }

    /// The `<html lang>`.
    pub fn lang(&self) -> &str {
        &self.lang
    }

    /// The tenant's text of `key` when it has one (any key, label rows included).
    pub fn data(&self, key: &str) -> Option<&str> {
        self.messages.get(key).map(String::as_str)
    }

    /// `key`'s text: the sign-in data's, else the packaged one, else the key; `{tenant}` filled.
    pub fn text(&self, key: &str) -> String {
        let text = self
            .messages
            .get(key)
            .or_else(|| PACKAGED.get(key))
            .map_or(key, String::as_str);
        self.tenant_filled(text, &[])
    }

    /// A message's text, its placeholders filled.
    pub fn message(&self, message: &Message) -> String {
        let text = self
            .messages
            .get(message.key.0)
            .or_else(|| PACKAGED.get(message.key.0))
            .map_or(message.key.0, String::as_str);
        self.tenant_filled(text, &message.params)
    }

    fn tenant_filled(&self, text: &str, params: &[(&'static str, String)]) -> String {
        let mut all = params.to_vec();
        all.push(("tenant", self.tenant.clone().unwrap_or_default()));
        fill(text, &all)
    }

    /// Every packaged key's text, by the key without [`PREFIX`]: the templates' `t`.
    pub fn table(&self) -> BTreeMap<String, String> {
        PACKAGED
            .keys()
            .filter_map(|key| key.strip_prefix(PREFIX).map(|short| (short.to_owned(), self.text(key))))
            .collect()
    }
}

/// Whether `tag` (already lower-cased) matches the `ui-messages` locale pattern
/// `^[a-z]{2,3}([_-][A-Za-z0-9]{2,8})*$` within its 20 characters.
pub fn is_locale(tag: &str) -> bool {
    if tag.is_empty() || tag.chars().count() > MAX_LOCALE_CHARS {
        return false;
    }
    let mut parts = tag.split(['-', '_']);
    let language = parts.next().unwrap_or_default();
    (2..=3).contains(&language.len())
        && language.bytes().all(|b| b.is_ascii_lowercase())
        && parts.all(|p| (2..=8).contains(&p.len()) && p.bytes().all(|b| b.is_ascii_alphanumeric()))
}

/// The `locales` kn-identity sends core (spec p5/02 → Which read, review finding 2): the pending
/// request's `ui_locales` in order, then `Accept-Language` by `q`; `*` dropped, every tag
/// lower-cased and kept only when it matches the locale pattern, duplicates dropped, the first 8.
/// Input can only change which copy shows, never whether the page renders.
pub fn locales(ui_locales: Option<&str>, accept_language: Option<&str>) -> Vec<String> {
    let mut accepted: Vec<(u32, usize, &str)> = accept_language
        .unwrap_or_default()
        .split(',')
        .enumerate()
        .filter_map(|(i, item)| {
            let mut parts = item.split(';');
            let tag = parts.next()?.trim();
            let mut q = 1000;
            for param in parts {
                if let Some(value) = param
                    .trim()
                    .strip_prefix("q=")
                    .or_else(|| param.trim().strip_prefix("Q="))
                {
                    q = parse_q(value.trim())?;
                }
            }
            (q > 0).then_some((q, i, tag))
        })
        .collect();
    accepted.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
    let mut out: Vec<String> = Vec::new();
    let candidates = ui_locales
        .unwrap_or_default()
        .split_ascii_whitespace()
        .chain(accepted.into_iter().map(|(_, _, tag)| tag));
    for tag in candidates {
        if out.len() == MAX_LOCALES {
            break;
        }
        let tag = tag.to_ascii_lowercase();
        if tag != "*" && is_locale(&tag) && !out.contains(&tag) {
            out.push(tag);
        }
    }
    out
}

/// A `q` value in thousandths; `None` for one that does not parse (the item is dropped).
fn parse_q(value: &str) -> Option<u32> {
    let (whole, fraction) = value.split_once('.').unwrap_or((value, ""));
    if fraction.len() > 3 || !fraction.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let whole: u32 = match whole {
        "0" => 0,
        "1" => 1,
        _ => return None,
    };
    let mut thousandths = 0;
    for (i, digit) in fraction.bytes().enumerate() {
        thousandths += u32::from(digit - b'0') * 10_u32.pow(2 - u32::try_from(i).unwrap_or(2));
    }
    let q = whole * 1000 + thousandths;
    (q <= 1000).then_some(q)
}
