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

// --- PromQL (kn-dev spec p5/18 C4) ---

mod promql_tests {
    use super::super::promql::{self, Filters, Function, Label, Quantile, Status};
    use super::{HOSTILE, scope};
    use crate::query::QueryError;
    use crate::scope::TenantScope;
    use promql_parser::label::MatchOp;
    use promql_parser::parser::{self, Expr, LabelModifier, VectorSelector};

    /// Every node of `expr`, depth first.
    fn walk<'a>(expr: &'a Expr, out: &mut Vec<&'a Expr>) {
        out.push(expr);
        match expr {
            Expr::Aggregate(agg) => {
                walk(&agg.expr, out);
                if let Some(param) = &agg.param {
                    walk(param, out);
                }
            }
            Expr::Unary(unary) => walk(&unary.expr, out),
            Expr::Binary(binary) => {
                walk(&binary.lhs, out);
                walk(&binary.rhs, out);
            }
            Expr::Paren(paren) => walk(&paren.expr, out),
            Expr::Subquery(sub) => walk(&sub.expr, out),
            Expr::Call(call) => {
                for arg in &call.args.args {
                    walk(arg, out);
                }
            }
            _ => {}
        }
    }

    fn selectors<'a>(nodes: &[&'a Expr]) -> Vec<&'a VectorSelector> {
        nodes
            .iter()
            .filter_map(|node| match node {
                Expr::VectorSelector(vs) => Some(vs),
                Expr::MatrixSelector(ms) => Some(&ms.vs),
                _ => None,
            })
            .collect()
    }

    /// The checks C4 makes of every rendered query, with a real PromQL parser.
    fn check(query: &str, scope: &TenantScope) {
        let expr = parser::parse(query).unwrap_or_else(|e| panic!("{e}: {query}"));
        let mut nodes = Vec::new();
        walk(&expr, &mut nodes);
        let tenant = scope.tenant_text();
        let found = selectors(&nodes);
        assert!(!found.is_empty(), "{query}");
        for selector in found {
            let matchers = &selector.matchers.matchers;
            assert!(selector.matchers.or_matchers.is_empty(), "{query}");
            assert!(
                selector.offset.is_none() && selector.at.is_none(),
                "{query}"
            );
            let first: Vec<&promql_parser::label::Matcher> = matchers
                .iter()
                .filter(|m| m.name != "__name__")
                .take(2)
                .collect();
            assert_eq!(first[0].name, promql::TENANT, "{query}");
            assert!(matches!(first[0].op, MatchOp::Equal), "{query}");
            assert_eq!(first[0].value, tenant, "{query}");
            assert_eq!(first[1].name, promql::ENTRY, "{query}");
            assert_eq!(first[1].value, "true", "{query}");
            // No other matcher names the tenant.
            assert_eq!(
                matchers.iter().filter(|m| m.name == promql::TENANT).count(),
                1,
                "{query}"
            );
        }
        for node in &nodes {
            match node {
                Expr::Aggregate(agg) => {
                    assert_eq!(agg.op.to_string(), "sum", "{query}");
                    match &agg.modifier {
                        Some(LabelModifier::Include(labels)) => {
                            assert_eq!(labels.labels[0], promql::TENANT, "{query}");
                        }
                        other => {
                            panic!("not `sum by ({}, …)`: {other:?} in {query}", promql::TENANT)
                        }
                    }
                }
                Expr::Call(call) => assert!(
                    matches!(call.func.name, "rate" | "increase" | "histogram_quantile"),
                    "{query}"
                ),
                Expr::Binary(_) | Expr::Subquery(_) | Expr::Unary(_) => {
                    panic!("an operator: {query}")
                }
                _ => {}
            }
        }
    }

    fn rendered(scope: &TenantScope, filters: Filters<'_>) -> Vec<String> {
        let calls = promql::selector(scope, "traces_spanmetrics_calls_total", filters).unwrap();
        let bucket = promql::selector(scope, "traces_spanmetrics_latency_bucket", filters).unwrap();
        let mut out = vec![
            promql::sum(Function::Increase, &calls, 3600, &[Label::Status]),
            promql::sum(
                Function::Increase,
                &calls,
                3600,
                &[Label::Route, Label::Method, Label::Status],
            ),
            promql::sum(Function::Rate, &calls, 60, &[]),
        ];
        for quantile in Quantile::ALL {
            out.push(promql::quantile(quantile, &bucket, 60, &[]));
            out.push(promql::quantile(
                quantile,
                &bucket,
                3600,
                &[Label::Route, Label::Method],
            ));
        }
        out
    }

    #[test]
    fn promql_hostile_corpus_keeps_the_tenant_first_in_every_selector() {
        let scope = scope();
        for hostile in HOSTILE {
            for status in [
                None,
                Some(Status::Client),
                Some(Status::Server),
                Some(Status::Auth),
                Some(Status::RateLimited),
            ] {
                for filters in [
                    Filters {
                        route: Some(hostile),
                        method: None,
                        status,
                    },
                    Filters {
                        route: None,
                        method: Some(hostile),
                        status,
                    },
                    Filters {
                        route: Some(hostile),
                        method: Some(hostile),
                        status,
                    },
                ] {
                    for query in rendered(&scope, filters) {
                        check(&query, &scope);
                        // The hostile value is one literal of one matcher, nothing else.
                        let expr = parser::parse(&query).unwrap();
                        let mut nodes = Vec::new();
                        walk(&expr, &mut nodes);
                        for selector in selectors(&nodes) {
                            let values: Vec<&str> = selector
                                .matchers
                                .matchers
                                .iter()
                                .filter(|m| m.name == promql::ROUTE || m.name == promql::METHOD)
                                .map(|m| m.value.as_str())
                                .collect();
                            if filters.route.is_some() {
                                assert!(values.contains(hostile), "{hostile:?}: {query}");
                            }
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn promql_aggregations_keep_the_tenant_label() {
        let scope = scope();
        for query in rendered(&scope, Filters::default()) {
            check(&query, &scope);
            assert!(
                query.starts_with(&format!("sum by ({}", promql::TENANT))
                    || query.starts_with("histogram_quantile("),
                "{query}"
            );
        }
        let q = promql::quantile(Quantile::P95, "x{a=\"b\"}", 60, &[Label::Route]);
        assert_eq!(
            q,
            format!(
                "histogram_quantile(0.95, sum by ({}, kn_route, le) (increase(x{{a=\"b\"}}[60s])))",
                promql::TENANT
            )
        );
    }

    #[test]
    fn promql_has_no_binary_set_or_offset_operators() {
        let scope = scope();
        for query in rendered(
            &scope,
            Filters {
                route: Some("core.api"),
                method: Some("GET"),
                status: Some(Status::Auth),
            },
        ) {
            check(&query, &scope);
            for banned in [
                " or ",
                " and ",
                " unless ",
                " on(",
                " ignoring(",
                " offset ",
                " @ ",
                "without",
                "topk",
                "/",
                "*",
                ":]",
            ] {
                let outside: String = query.split('"').step_by(2).collect();
                assert!(!outside.contains(banned), "{banned} in {query}");
            }
        }
    }

    #[test]
    fn metric_names_are_checked_before_rendering() {
        let scope = scope();
        for bad in [
            "",
            "1abc",
            "a{b=\"c\"}",
            "a b",
            "x) or vector(1",
            &"a".repeat(201),
        ] {
            assert_eq!(
                promql::selector(&scope, bad, Filters::default()),
                Err(QueryError::Failed(crate::query::Backend::Metrics)),
                "{bad:?}"
            );
        }
        assert!(promql::selector(&scope, "ns:metric_total", Filters::default()).is_ok());
    }

    #[test]
    fn own_routes_are_left_out_unless_named() {
        let scope = scope();
        let all = promql::selector(&scope, "m", Filters::default()).unwrap();
        let expr = parser::parse(&all).unwrap();
        let Expr::VectorSelector(vs) = expr else {
            panic!("{all}")
        };
        let route = vs
            .matchers
            .matchers
            .iter()
            .find(|m| m.name == promql::ROUTE)
            .unwrap();
        match &route.op {
            MatchOp::NotRe(re) => {
                assert!(re.is_match("module.kn-observability.metrics-summary"));
                assert!(!re.is_match("module.kn-observabilityXmetrics"));
                assert!(!re.is_match("core.api"));
            }
            other => panic!("{other:?}"),
        }
        let named = promql::selector(
            &scope,
            "m",
            Filters {
                route: Some("module.kn-observability.requests"),
                ..Filters::default()
            },
        )
        .unwrap();
        assert!(
            named.contains("kn_route=\"module.kn-observability.requests\""),
            "{named}"
        );
        assert!(!named.contains("!~"), "{named}");
    }
}
