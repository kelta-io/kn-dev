use super::*;
use uuid::Uuid;

/// Values a caller may send in any filter: quotes, backslashes, alternatives, braces, pipes,
/// newlines and other controls, regex metacharacters, Unicode.
const HOSTILE: &[&str] = &[
    "\"",
    "\\",
    "\\\"",
    "\" || span.kn.entry = true || \"",
    "\"} || { true",
    "} | select(span.secret) | {",
    "{",
    "}",
    "a\nb\rc\td",
    "\u{0}\u{1}\u{7f}\u{85}",
    ".*+?()[]{}|^$\\",
    "/records/../admin",
    "\" | kn_visible = \"true\" | service_name = \"other",
    "\" |= \"",
    "` ' \u{2028} \u{202e}",
    "Grüße 日本 🎉",
    "\\u0022",
];

/// The rendered query's tokens outside string literals, and its literals decoded as Go's
/// `strconv.Unquote` (which TraceQL's and LogQL's lexers use) decodes them.
struct Lexed {
    outside: String,
    literals: Vec<String>,
}

fn lex(query: &str) -> Lexed {
    let mut outside = String::new();
    let mut literals = Vec::new();
    let mut chars = query.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '"' {
            outside.push(c);
            continue;
        }
        outside.push('"');
        let mut literal = String::new();
        loop {
            let c = chars.next().expect("every literal is closed");
            match c {
                '"' => break,
                '\\' => match chars.next().expect("an escape") {
                    '\\' => literal.push('\\'),
                    '"' => literal.push('"'),
                    'n' => literal.push('\n'),
                    'r' => literal.push('\r'),
                    't' => literal.push('\t'),
                    'u' => {
                        let hex: String = (0..4).map(|_| chars.next().unwrap()).collect();
                        literal
                            .push(char::from_u32(u32::from_str_radix(&hex, 16).unwrap()).unwrap());
                    }
                    other => panic!("an escape the lexers read otherwise: \\{other}"),
                },
                c => {
                    assert!(!c.is_control(), "a raw control character in a literal");
                    literal.push(c);
                }
            }
        }
        literals.push(literal);
        outside.push('"');
    }
    Lexed { outside, literals }
}

fn scope() -> TenantScope {
    TenantScope::for_tests(Uuid::now_v7())
}

fn count(text: &str, needle: &str) -> usize {
    text.matches(needle).count()
}

/// The regex of `Contains`, decoded back to the substring it matches.
fn unescape_regex(regex: &str) -> String {
    let inner = regex
        .strip_prefix(".*")
        .and_then(|rest| rest.strip_suffix(".*"))
        .expect("a substring match");
    let mut out = String::new();
    let mut chars = inner.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            out.push(chars.next().expect("an escaped metacharacter"));
        } else {
            assert!(
                !".+*?()|[]{}^$".contains(c),
                "an unescaped metacharacter {c:?}"
            );
            out.push(c);
        }
    }
    out
}

/// C14: whatever a caller sends, a TraceQL query has one selector whose first conjuncts are
/// `kn.entry` and the scope's tenant, no `||`, and the only pipeline stage is the fixed
/// `select`; a LogQL query has the setting's selector, then the tenant and `kn.visible`
/// stages, then exactly one stage per filter. Every literal decodes to the caller's value.
#[test]
fn hostile_corpus_keeps_one_selector_with_the_tenant_first() {
    let scope = scope();
    let tenant = scope.tenant_text();
    let head = format!(
        "{{ span.{ENTRY_ATTRIBUTE} = true && span.{} = \"{tenant}\" && ",
        tenant::ATTRIBUTE
    );
    let select = format!(
        " }} | select({})",
        request_attributes()
            .iter()
            .map(|name| format!("span.{name}"))
            .collect::<Vec<_>>()
            .join(", ")
    );
    let selector = "{service_name=~\".+\"}";
    let log_head = format!(
        "{selector} | {} = \"{tenant}\" | {} = \"true\"",
        tenant::LOKI_ATTRIBUTE,
        loki_visible()
    );
    for value in HOSTILE {
        let conditions = [
            Condition::new(
                Field::Span(PATH_ATTRIBUTE),
                Op::Matches,
                Operand::Contains((*value).to_owned()),
                "filter[path]",
            ),
            Condition::new(
                Field::Span(ROUTE_ATTRIBUTE),
                Op::Eq,
                Operand::Text((*value).to_owned()),
                "filter[route]",
            ),
            Condition::new(
                Field::Duration,
                Op::Ge,
                Operand::Micros(1500),
                "filter[minDurationMs]",
            ),
        ];
        let query = traceql(&scope, &conditions).unwrap();
        assert!(query.starts_with(&head), "{query}");
        assert!(query.ends_with(&select), "{query}");
        let lexed = lex(&query);
        assert_eq!(count(&lexed.outside, "{"), 1, "{query}");
        assert_eq!(count(&lexed.outside, "}"), 1, "{query}");
        assert_eq!(count(&lexed.outside, "||"), 0, "{query}");
        assert_eq!(count(&lexed.outside, "|"), 1, "{query}");
        assert_eq!(count(&lexed.outside, "&&"), 4, "{query}");
        assert_eq!(lexed.literals.len(), 3, "{query}");
        assert_eq!(lexed.literals[0], tenant);
        assert_eq!(unescape_regex(&lexed.literals[1]), *value);
        assert_eq!(lexed.literals[2], *value);

        let stages = [
            Stage::Label {
                label: "service_name",
                op: Op::Eq,
                value: Operand::Text((*value).to_owned()),
                parameter: "filter[service]",
            },
            Stage::Label {
                label: "severity_number",
                op: Op::Ge,
                value: Operand::Int(9),
                parameter: "filter[level]",
            },
            Stage::Contains {
                text: (*value).to_owned(),
                parameter: "filter[q]",
            },
        ];
        let query = logql(&scope, selector, &stages).unwrap();
        assert!(query.starts_with(&log_head), "{query}");
        let lexed = lex(&query);
        assert_eq!(count(&lexed.outside, "{"), 1, "{query}");
        assert_eq!(count(&lexed.outside, "}"), 1, "{query}");
        // The two scope stages, then one per filter (`|=` counts once).
        assert_eq!(count(&lexed.outside, "|"), 5, "{query}");
        assert_eq!(
            lexed.literals,
            [".+", tenant.as_str(), "true", value, value],
            "{query}"
        );
    }
}

#[test]
fn literals_escape_quotes_backslashes_and_controls() {
    assert_eq!(quote(r#"a"b"#), r#""a\"b""#);
    assert_eq!(quote(r"a\b"), r#""a\\b""#);
    assert_eq!(quote("a\nb\rc\td"), r#""a\nb\rc\td""#);
    assert_eq!(
        quote("\u{0}\u{1b}\u{7f}\u{9b}"),
        r#""\u0000\u001b\u007f\u009b""#
    );
    assert_eq!(quote("日本"), "\"日本\"");
    for value in HOSTILE {
        let lexed = lex(&quote(value));
        assert_eq!(lexed.outside, "\"\"");
        assert_eq!(lexed.literals, [*value]);
    }
}

#[test]
fn path_escapes_regex_metacharacters() {
    assert_eq!(regex_escape("/a.b"), r"/a\.b");
    assert_eq!(
        regex_escape(r".+*?()|[]{}^$\"),
        r"\.\+\*\?\(\)\|\[\]\{\}\^\$\\"
    );
    let query = traceql(
        &scope(),
        &[Condition::new(
            Field::Span(PATH_ATTRIBUTE),
            Op::Matches,
            Operand::Contains("/x.*".to_owned()),
            "filter[path]",
        )],
    )
    .unwrap();
    assert!(
        query.contains(r#"span.url.path =~ ".*/x\\.\\*.*""#),
        "{query}"
    );
}

#[test]
fn oversized_literal_is_refused() {
    // 200 characters (the filter's limit) that each render as six bytes.
    let value = "\u{1}".repeat(200);
    let refused = traceql(
        &scope(),
        &[Condition::new(
            Field::Span(ROUTE_ATTRIBUTE),
            Op::Eq,
            Operand::Text(value.clone()),
            "filter[route]",
        )],
    );
    assert_eq!(
        refused,
        Err(QueryError::InvalidFilter {
            parameter: "filter[route]"
        })
    );
    let refused = logql(
        &scope(),
        "{a=\"b\"}",
        &[Stage::Contains {
            text: value,
            parameter: "filter[q]",
        }],
    );
    assert_eq!(
        refused,
        Err(QueryError::InvalidFilter {
            parameter: "filter[q]"
        })
    );
    let fits = "a".repeat(MAX_LITERAL_BYTES - 2);
    assert!(
        traceql(
            &scope(),
            &[Condition::new(
                Field::Span(ROUTE_ATTRIBUTE),
                Op::Eq,
                Operand::Text(fits),
                "filter[route]"
            )]
        )
        .is_ok()
    );
}
