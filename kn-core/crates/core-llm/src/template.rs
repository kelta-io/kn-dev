//! The prompt template (R6, R7): a substitution, not a program. `{{name}}` and
//! `{{name.path.to.value}}` over the declared variables; no conditionals, loops, filters or
//! includes. The system text is static.

use kn_service::operation_plan::jcs;
use serde_json::Value;

/// A refusal at a position (1-based line and column).
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum Problem {
    /// `templateInvalid`: the text is not the grammar.
    #[error("the template is not valid at line {line}, column {column}")]
    Invalid {
        /// 1-based line.
        line: usize,
        /// 1-based column.
        column: usize,
    },
    /// `templateUnknownVariable`: a name that is not a declared variable.
    #[error("the template names `{name}`, which is not a declared variable")]
    UnknownVariable {
        /// The first path segment.
        name: String,
        /// 1-based line.
        line: usize,
        /// 1-based column.
        column: usize,
    },
    /// `systemNotTemplated`: the system text holds `{{`.
    #[error("the system text takes no variable")]
    SystemTemplated,
}

/// A variable the render needs and the values do not hold.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error("variable `{0}` has no value")]
pub struct Missing(pub String);

/// One part of a parsed template.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Part {
    Text(String),
    Var(Vec<String>),
}

/// A parsed template.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Template {
    parts: Vec<Part>,
}

fn position(text: &str, at: usize) -> (usize, usize) {
    let before = &text[..at];
    let line = before.matches('\n').count() + 1;
    let column = before.rsplit('\n').next().map_or(0, |l| l.chars().count()) + 1;
    (line, column)
}

fn name_ok(segment: &str) -> bool {
    let mut chars = segment.chars();
    matches!(chars.next(), Some(c) if c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// The system text: it takes no variable (R7).
pub fn check_system(system: &str) -> Result<(), Problem> {
    if system.contains("{{") {
        Err(Problem::SystemTemplated)
    } else {
        Ok(())
    }
}

impl Template {
    /// Parse `text`. `declared` lists the declared variable names; a name outside it is
    /// [`Problem::UnknownVariable`].
    pub fn parse(text: &str, declared: &[&str]) -> Result<Self, Problem> {
        let mut parts = Vec::new();
        let mut rest = 0;
        while let Some(open) = text[rest..].find("{{").map(|i| i + rest) {
            if open > rest {
                parts.push(Part::Text(text[rest..open].to_owned()));
            }
            let (line, column) = position(text, open);
            let invalid = Problem::Invalid { line, column };
            let Some(close) = text[open + 2..].find("}}").map(|i| i + open + 2) else {
                return Err(invalid);
            };
            let path: Vec<String> = text[open + 2..close].trim().split('.').map(str::to_owned).collect();
            if path.iter().any(|s| !name_ok(s)) {
                return Err(invalid);
            }
            if !declared.contains(&path[0].as_str()) {
                return Err(Problem::UnknownVariable {
                    name: path[0].clone(),
                    line,
                    column,
                });
            }
            parts.push(Part::Var(path));
            rest = close + 2;
        }
        if text[rest..].contains("}}") {
            let (line, column) = position(text, rest + text[rest..].find("}}").unwrap_or(0));
            return Err(Problem::Invalid { line, column });
        }
        if rest < text.len() {
            parts.push(Part::Text(text[rest..].to_owned()));
        }
        Ok(Self { parts })
    }

    /// The variable names used (first segments), in order of first use.
    #[must_use]
    pub fn used(&self) -> Vec<&str> {
        let mut out: Vec<&str> = Vec::new();
        for part in &self.parts {
            if let Part::Var(path) = part
                && !out.contains(&path[0].as_str())
            {
                out.push(&path[0]);
            }
        }
        out
    }

    /// Substitute `values` (an object). A string is inserted as text, a number as its canonical
    /// form, an object or array as canonical JSON (RFC 8785).
    pub fn render(&self, values: &Value) -> Result<String, Missing> {
        let mut out = String::new();
        for part in &self.parts {
            match part {
                Part::Text(t) => out.push_str(t),
                Part::Var(path) => {
                    let mut at = values;
                    for segment in path {
                        at = at.get(segment).ok_or_else(|| Missing(path.join(".")))?;
                    }
                    match at {
                        Value::String(s) => out.push_str(s),
                        other => out.push_str(&jcs(other)),
                    }
                }
            }
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn grammar_vectors() {
        let t = Template::parse("Hi {{ name }}, {{ order.total }}!", &["name", "order"]).unwrap();
        assert_eq!(t.used(), ["name", "order"]);
        assert_eq!(
            t.render(&json!({"name": "Ann", "order": {"total": 12}})).unwrap(),
            "Hi Ann, 12!"
        );
        assert!(matches!(
            Template::parse("a\n  {{#if x}}", &["x"]),
            Err(Problem::Invalid { line: 2, column: 3 })
        ));
        assert!(matches!(Template::parse("{{x", &["x"]), Err(Problem::Invalid { .. })));
        assert!(matches!(Template::parse("x}}", &["x"]), Err(Problem::Invalid { .. })));
        assert!(matches!(
            Template::parse("{{x | up}}", &["x"]),
            Err(Problem::Invalid { .. })
        ));
        assert!(matches!(
            Template::parse("{{y}}", &["x"]),
            Err(Problem::UnknownVariable { ref name, .. }) if name == "y"
        ));
        assert_eq!(check_system("static"), Ok(()));
        assert_eq!(check_system("a {{b}}"), Err(Problem::SystemTemplated));
        assert_eq!(
            Template::parse("{{a}}", &["a"]).unwrap().render(&json!({})),
            Err(Missing("a".into()))
        );
    }

    #[test]
    fn objects_are_canonical_json() {
        let t = Template::parse("{{o}}", &["o"]).unwrap();
        assert_eq!(
            t.render(&json!({"o": {"b": 1, "a": [true, null]}})).unwrap(),
            r#"{"a":[true,null],"b":1}"#
        );
    }
}
