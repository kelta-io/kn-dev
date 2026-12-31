//! The words a text of a model is judged by (kn-dev spec p11/03 R25, R33, R34), as data by
//! language: `metadata/reporting/summary-words.json`.

use std::collections::BTreeMap;
use std::sync::LazyLock;

use serde::Deserialize;

/// The language used when the reader's has no list.
pub(crate) const ENGLISH: &str = "en";

/// A pattern of one or more words, each of which may start or end with `*`.
type Phrase = Vec<Word>;

#[derive(Debug)]
struct Word {
    text: String,
    open_start: bool,
    open_end: bool,
}

impl Word {
    fn read(text: &str) -> Word {
        Word {
            text: text.trim_matches('*').to_lowercase(),
            open_start: text.starts_with('*'),
            open_end: text.ends_with('*'),
        }
    }

    fn is(&self, word: &str) -> bool {
        match (self.open_start, self.open_end) {
            (false, false) => word == self.text,
            (false, true) => word.starts_with(&self.text),
            (true, false) => word.ends_with(&self.text),
            (true, true) => word.contains(&self.text),
        }
    }
}

/// A list of phrases.
#[derive(Debug, Default)]
pub(crate) struct List(Vec<Phrase>);

impl List {
    fn read(phrases: Vec<String>) -> List {
        let phrase = |text: String| split(&text).iter().map(|word| Word::read(word)).collect();
        List(phrases.into_iter().map(phrase).collect())
    }

    #[cfg(test)]
    pub(crate) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// The first of `words` the list has.
    pub(crate) fn find(&self, words: &[String]) -> Option<String> {
        (0..words.len()).find_map(|start| {
            let rest = &words[start..];
            self.0
                .iter()
                .filter(|phrase| !phrase.is_empty() && phrase.len() <= rest.len())
                .find(|phrase| phrase.iter().zip(rest).all(|(word, text)| word.is(text)))
                .map(|phrase| rest[..phrase.len()].join(" "))
        })
    }
}

/// The words of `text`, in lower case.
pub(crate) fn split(text: &str) -> Vec<String> {
    text.split(|c: char| !(c.is_alphanumeric() || c == '*'))
        .filter(|word| !word.is_empty())
        .map(str::to_lowercase)
        .collect()
}

#[derive(Deserialize)]
struct Written {
    name: String,
    numbers: Vec<String>,
    comparisons: Vec<String>,
    rose: Vec<String>,
    fell: Vec<String>,
    unchanged: Vec<String>,
    highest: Vec<String>,
    lowest: Vec<String>,
    offers: Vec<String>,
}

/// The lists of one language.
#[derive(Debug)]
pub(crate) struct Words {
    /// Its name, as a prompt says it.
    pub name: String,
    pub numbers: List,
    pub comparisons: List,
    pub rose: List,
    pub fell: List,
    pub unchanged: List,
    pub highest: List,
    pub lowest: List,
    pub offers: List,
}

static ALL: LazyLock<BTreeMap<String, Words>> = LazyLock::new(|| {
    let text = include_str!("../../../metadata/reporting/summary-words.json");
    let mut read: BTreeMap<String, serde_json::Value> = serde_json::from_str(text).unwrap_or_default();
    read.remove("$comment");
    read.into_iter()
        .filter_map(|(language, lists)| {
            let written: Written = serde_json::from_value(lists).ok()?;
            Some((
                language,
                Words {
                    name: written.name,
                    numbers: List::read(written.numbers),
                    comparisons: List::read(written.comparisons),
                    rose: List::read(written.rose),
                    fell: List::read(written.fell),
                    unchanged: List::read(written.unchanged),
                    highest: List::read(written.highest),
                    lowest: List::read(written.lowest),
                    offers: List::read(written.offers),
                },
            ))
        })
        .collect()
});

/// Whether `text` offers to do what a draft does not: send, share or schedule something, in any
/// language of the lists.
pub(crate) fn offers(text: &str) -> bool {
    let words = split(text);
    ALL.values().any(|own| own.offers.find(&words).is_some())
}

/// The language a text for a reader of `locale` is written in: theirs when it has a list, else
/// English.
pub fn language(locale: &str) -> &'static str {
    let wanted = locale.split(['-', '_']).next().unwrap_or_default().to_lowercase();
    ALL.get_key_value(&wanted).map_or(ENGLISH, |(language, _)| language)
}

/// The name of a language of [`language`], as a prompt says it.
pub fn language_name(language: &str) -> &'static str {
    of(language).map_or("English", |words| &words.name)
}

pub(crate) fn of(language: &str) -> Option<&'static Words> {
    ALL.get(language)
}

/// The languages that have a list.
#[cfg(test)]
pub(crate) fn all() -> impl Iterator<Item = &'static Words> {
    ALL.values()
}
