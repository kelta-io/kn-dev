//! A summary's text (kn-dev spec p11/03 R33–R35). A model writes sentences that name facts; it
//! never writes a figure or a name. This checks every sentence against the facts and puts the
//! figures in, or says what is wrong. **Security path.**

use std::collections::BTreeSet;

use serde_json::{Value, json};

use crate::facts::{Direction, Fact};
use crate::words::{self, Words};

/// The most characters of a summary.
const LENGTH: usize = 600;
/// The most sentences.
const SENTENCES: usize = 4;

/// What a sentence claims of a fact.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Claim {
    Rose,
    Fell,
    Unchanged,
    Highest,
    Lowest,
}

const CLAIMS: [(&str, Claim); 5] = [
    ("rose", Claim::Rose),
    ("fell", Claim::Fell),
    ("unchanged", Claim::Unchanged),
    ("highest", Claim::Highest),
    ("lowest", Claim::Lowest),
];

impl Claim {
    fn name(self) -> &'static str {
        CLAIMS
            .iter()
            .find(|(_, claim)| *claim == self)
            .map_or("", |(name, _)| name)
    }

    /// Whether the figures say so.
    fn holds(self, fact: &Fact) -> bool {
        match self {
            Claim::Rose => fact.direction == Some(Direction::Rose),
            Claim::Fell => fact.direction == Some(Direction::Fell),
            Claim::Unchanged => fact.direction == Some(Direction::Unchanged),
            Claim::Highest => fact.highest,
            Claim::Lowest => fact.lowest,
        }
    }
}

/// A piece of a sentence.
enum Piece<'t> {
    Text(&'t str),
    Ref(&'t str, &'t str),
}

/// The pieces of `text`; `None` when a brace opens or closes nothing.
fn pieces(text: &str) -> Option<Vec<Piece<'_>>> {
    let mut out = Vec::new();
    let mut rest = text;
    while let Some(open) = rest.find(['{', '}']) {
        let (before, from) = rest.split_at(open);
        let inside = from.strip_prefix('{')?;
        let (name, after) = inside.split_once('}')?;
        let (code, member) = name.trim().split_once('.')?;
        if !before.is_empty() {
            out.push(Piece::Text(before));
        }
        out.push(Piece::Ref(code, member));
        rest = after;
    }
    if !rest.is_empty() {
        out.push(Piece::Text(rest));
    }
    Some(out)
}

/// A figure or a name of `fact` as `report-summary.v1` writes it; `None` when it has none.
fn part(fact: &Fact, member: &str) -> Option<Value> {
    let named = |parts: &[crate::facts::Part]| -> Option<Value> {
        let keys: Vec<Value> = parts
            .iter()
            .map(|p| json!({"column": p.column, "key": p.key}))
            .collect();
        (!keys.is_empty()).then(|| json!({"keys": keys}))
    };
    let ratio = |value: &Option<Value>| -> Option<Value> {
        let mut column = json!({"key": fact.measure["key"], "label": fact.measure["label"], "type": "number"});
        column["format"] = json!({"kind": "percent"});
        Some(json!({"column": column, "value": value.as_ref()?}))
    };
    let figure = |value: &Value| Some(json!({"column": fact.measure, "value": value}));
    match member {
        "value" => figure(&fact.value),
        "previous" => figure(fact.previous.as_ref()?),
        "change" => figure(fact.change.as_ref()?),
        "changeRatio" => ratio(&fact.change_ratio),
        "share" => ratio(&fact.share),
        "shareOfChange" => ratio(&fact.share_of_change),
        "label" => named(&fact.label),
        "from" => named(&fact.from),
        _ => None,
    }
}

/// How long a part is on a page, near enough.
fn length(part: &Value) -> usize {
    let text = |value: &Value| match value {
        Value::String(text) => text.chars().count(),
        Value::Object(money) => money.get("amount").and_then(Value::as_str).map_or(0, str::len) + 2,
        other => other.to_string().len(),
    };
    if let Some(words) = part.get("text") {
        return text(words);
    }
    match part.get("keys").and_then(Value::as_array) {
        Some(keys) => keys
            .iter()
            .map(|part| {
                let key = &part["key"];
                text(key.get("label").unwrap_or(&key["value"])) + 2
            })
            .sum(),
        None => text(&part["value"]),
    }
}

/// What is wrong with the characters of `text` (R33, R35).
fn characters(text: &str) -> Option<&'static str> {
    if text.chars().any(char::is_numeric) {
        return Some("it writes a number; name a fact instead, such as {f1.value}");
    }
    if text.contains(|c: char| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}')) {
        return Some("it has a line break or a control character");
    }
    let odd = |c: char| {
        // Letters of another script, and marks a reader cannot see.
        (c.is_alphabetic() && c > '\u{24F}')
            || matches!(c, '\u{AD}' | '\u{200B}'..='\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2060}'..='\u{206F}' | '\u{FEFF}')
            || matches!(
                c,
                '<' | '>' | '[' | ']' | '|' | '\\' | '`' | '*' | '_' | '#' | '@' | '~' | '^' | '=' | '%'
            )
    };
    if text.contains(odd) {
        return Some("it has markup, an address or a character that is not plain text");
    }
    let letters: Vec<char> = text.chars().collect();
    let address = letters
        .windows(3)
        .any(|w| w[1] == '.' && w[0].is_alphanumeric() && w[2].is_alphanumeric())
        || text.contains("://")
        || text.to_lowercase().contains("www.");
    address.then_some("it has a link or an address")
}

/// The words of a language that need a claim.
fn claimed(words: &Words) -> [(&crate::words::List, Claim); 5] {
    [
        (&words.rose, Claim::Rose),
        (&words.fell, Claim::Fell),
        (&words.unchanged, Claim::Unchanged),
        (&words.highest, Claim::Highest),
        (&words.lowest, Claim::Lowest),
    ]
}

/// Checks one sentence and adds its parts to `parts`.
fn sentence(sentence: &Value, facts: &[Fact], words: &Words, parts: &mut Vec<Value>) -> Result<(), String> {
    let text = sentence["text"].as_str().unwrap_or_default().trim();
    if text.is_empty() {
        return Err("it is empty".to_owned());
    }
    let pieces = pieces(text).ok_or("a reference is not of the form {f1.value}")?;
    let mut named: Vec<(&Fact, &str)> = Vec::new();
    let mut said: Vec<String> = Vec::new();
    let mut made = Vec::new();
    for piece in &pieces {
        match piece {
            Piece::Text(text) => {
                if let Some(problem) = characters(text) {
                    return Err(problem.to_owned());
                }
                said.extend(words::split(text));
                // Words on two sides of a figure are no phrase.
                said.push("\u{0}".to_owned());
                made.push(json!({"text": text}));
            }
            Piece::Ref(code, member) => {
                let fact = facts.iter().find(|fact| fact.code == *code);
                let part = fact.and_then(|fact| Some((fact, part(fact, member)?)));
                let (fact, part) = part.ok_or_else(|| format!("there is no {{{code}.{member}}}"))?;
                named.push((fact, member));
                made.push(part);
            }
        }
    }
    if !named.iter().any(|(_, member)| !matches!(*member, "label" | "from")) {
        return Err("it names no figure".to_owned());
    }
    if let Some(word) = words.numbers.find(&said) {
        return Err(format!("\"{word}\" is a number in words; name a fact instead"));
    }
    if let Some(word) = words.comparisons.find(&said) {
        return Err(format!("\"{word}\" compares two groups, which nothing here checks"));
    }

    let mut claims: BTreeSet<Claim> = BTreeSet::new();
    let mut moved: BTreeSet<&str> = BTreeSet::new();
    for claim in sentence["claims"].as_array().into_iter().flatten() {
        let code = claim["fact"].as_str().unwrap_or_default();
        let name = claim["claim"].as_str().unwrap_or_default();
        let known = CLAIMS.iter().find(|(known, _)| *known == name).map(|(_, claim)| *claim);
        let (Some(claim), Some((fact, _))) = (known, named.iter().find(|(fact, _)| fact.code == code)) else {
            return Err(format!("the claim {name} of {code} is about nothing in the sentence"));
        };
        if !claim.holds(fact) {
            return Err(format!("{code} is not {name}"));
        }
        claims.insert(claim);
        if matches!(claim, Claim::Rose | Claim::Fell | Claim::Unchanged) {
            moved.insert(&fact.code);
        }
    }
    for (list, claim) in claimed(words) {
        if let Some(word) = list.find(&said).filter(|_| !claims.contains(&claim)) {
            return Err(format!(
                "\"{word}\" needs the claim {}, of a fact it holds for",
                claim.name()
            ));
        }
    }
    for (fact, member) in &named {
        if matches!(*member, "change" | "changeRatio" | "shareOfChange") && !moved.contains(fact.code.as_str()) {
            return Err(format!("{{{}.{member}}} needs the claim rose or fell", fact.code));
        }
        // A figure beside another group's name would be read as that group's.
        let own = |(other, member): &(&Fact, &str)| *member == "label" && other.label == fact.label;
        if !matches!(*member, "label" | "from") && !fact.label.is_empty() && !named.iter().any(own) {
            return Err(format!(
                "{{{}.{member}}} needs {{{}.label}} beside it",
                fact.code, fact.code
            ));
        }
    }
    if !parts.is_empty() {
        parts.push(json!({"text": " "}));
    }
    parts.extend(made);
    Ok(())
}

/// What the model gets beside the facts (R31).
#[derive(Clone, Copy, Debug)]
pub struct Told<'a> {
    /// The report's title.
    pub title: &'a str,
    /// The report's own instructions.
    pub report: &'a str,
    /// The workspace's.
    pub workspace: &'a str,
    /// One of [`crate::language`]'s.
    pub language: &'a str,
    /// The reader's date.
    pub today: &'a str,
}

/// The variables of the packaged prompt `core-report-summary`. Each is JSON, so no label can pass
/// for a part of the prompt.
pub fn variables(told: Told<'_>, facts: &[Fact]) -> Value {
    let quoted = |value: Value| Value::String(crate::ask::ordered(value));
    let facts: Vec<Value> = facts.iter().map(Fact::sent).collect();
    json!({
        "report": quoted(json!(told.title)),
        "facts": quoted(json!(facts)),
        "reportInstructions": quoted(json!(told.report)),
        "instructions": quoted(json!(told.workspace)),
        "language": quoted(json!(words::language_name(told.language))),
        "today": quoted(json!(told.today)),
    })
}

/// The parts of `report-summary.v1` a model's answer makes over `facts`, in the language `language`
/// of [`crate::language`]. An error says what to correct, for the one more try there is (R35).
pub fn read(answer: &Value, facts: &[Fact], language: &str) -> Result<Vec<Value>, String> {
    let words = words::of(language)
        .or_else(|| words::of(words::ENGLISH))
        .ok_or("no words")?;
    let sentences = answer["sentences"].as_array().map(Vec::as_slice).unwrap_or_default();
    if sentences.is_empty() || sentences.len() > SENTENCES {
        return Err(format!("Write one to {SENTENCES} sentences."));
    }
    let mut parts: Vec<Value> = Vec::new();
    let mut problems = Vec::new();
    for (place, one) in sentences.iter().enumerate() {
        if let Err(problem) = sentence(one, facts, words, &mut parts) {
            problems.push(format!("Sentence {}: {problem}.", place + 1));
        }
    }
    if !problems.is_empty() {
        return Err(problems.join(" "));
    }
    if parts.iter().map(length).sum::<usize>() > LENGTH {
        return Err(format!("The text is longer than {LENGTH} characters."));
    }
    // One text beside another is one text.
    let mut out: Vec<Value> = Vec::new();
    for part in parts {
        if let (Some(text), Some(Value::String(last))) = (
            part["text"].as_str(),
            out.last_mut().and_then(|last| last.get_mut("text")),
        ) {
            last.push_str(text);
        } else {
            out.push(part);
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests;
