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

/// P10 (kn-dev Phase 5 gate diagnostic 1): the own-route conjunct is one parenthesised group, a
/// span without the attribute matches, and its fixed prefix is escaped; a caller's filter after
/// it is still a plain `&&` conjunct.
#[test]
fn absent_or_not_matching_is_one_group() {
    let query = traceql(
        &scope(),
        &[
            Condition::new(
                Field::Span(ROUTE_ATTRIBUTE),
                Op::AbsentOrNotMatching,
                Operand::Prefix("module.kn-observability."),
                "filter[route]",
            ),
            Condition::new(
                Field::Span(PATH_ATTRIBUTE),
                Op::Matches,
                Operand::Contains("\" || span.kn.entry = true || \"".to_owned()),
                "filter[path]",
            ),
        ],
    )
    .unwrap();
    assert!(
        query.contains(
            r#" && (span.kn.route = nil || span.kn.route !~ "module\\.kn-observability\\..*") && span.url.path =~ "#
        ),
        "{query}"
    );
    let lexed = lex(&query);
    assert_eq!(count(&lexed.outside, "||"), 1, "{query}");
    assert_eq!(
        count(&lexed.outside, "("),
        2,
        "the group and select: {query}"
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
    use std::iter::Peekable;
    use std::str::Chars;

    // A strict parser of the one PromQL subset C4 allows: `sum by (<labels>) (<expr>)`, a call
    // `<name>(<args>)`, a number, and a selector `<metric>{<matchers>}` with an optional
    // `[<n>s|m|h]` range. Anything else (a binary, set or comparison operator, `offset`, `@`,
    // `without`, a subquery, an unquoted value) is a token or a leftover it refuses, so a query
    // that parses here has no operator at all.

    #[derive(Debug, Clone, PartialEq)]
    enum Tok {
        Ident(String),
        Str(String),
        Num(String),
        Punct(&'static str),
    }

    #[derive(Debug, Clone, Copy, PartialEq)]
    enum Op {
        Equal,
        NotEqual,
        Re,
        NotRe,
    }

    #[derive(Debug)]
    struct Matcher {
        name: String,
        op: Op,
        value: String,
    }

    #[derive(Debug)]
    struct Selector {
        metric: String,
        matchers: Vec<Matcher>,
    }

    #[derive(Debug)]
    enum Node {
        Sum { by: Vec<String>, expr: Box<Node> },
        Call { name: String, args: Vec<Node> },
        Selector(Selector),
        Number,
    }

    /// A string literal after its opening quote, decoded as Go's `strconv.Unquote` (which
    /// Prometheus's lexer uses) decodes it.
    fn literal(chars: &mut Peekable<Chars<'_>>, query: &str) -> String {
        let mut out = String::new();
        loop {
            match chars
                .next()
                .unwrap_or_else(|| panic!("an open literal: {query}"))
            {
                '"' => return out,
                '\\' => match chars.next().expect("an escape") {
                    '\\' => out.push('\\'),
                    '"' => out.push('"'),
                    'n' => out.push('\n'),
                    'r' => out.push('\r'),
                    't' => out.push('\t'),
                    'u' => {
                        let hex: String = (0..4).map(|_| chars.next().unwrap()).collect();
                        out.push(char::from_u32(u32::from_str_radix(&hex, 16).unwrap()).unwrap());
                    }
                    other => panic!("an escape Prometheus reads otherwise: \\{other} in {query}"),
                },
                c => {
                    assert!(!c.is_control(), "a raw control character in {query:?}");
                    out.push(c);
                }
            }
        }
    }

    fn tokens(query: &str) -> Vec<Tok> {
        let mut out = Vec::new();
        let mut chars = query.chars().peekable();
        while let Some(c) = chars.next() {
            match c {
                ' ' => {}
                '"' => out.push(Tok::Str(literal(&mut chars, query))),
                '{' => out.push(Tok::Punct("{")),
                '}' => out.push(Tok::Punct("}")),
                '(' => out.push(Tok::Punct("(")),
                ')' => out.push(Tok::Punct(")")),
                '[' => out.push(Tok::Punct("[")),
                ']' => out.push(Tok::Punct("]")),
                ',' => out.push(Tok::Punct(",")),
                '=' | '!' => {
                    let op = match (c, chars.peek()) {
                        ('=', Some('~')) => "=~",
                        ('!', Some('~')) => "!~",
                        ('!', Some('=')) => "!=",
                        ('=', Some('=')) => panic!("a comparison operator in {query}"),
                        ('=', _) => "=",
                        _ => panic!("a bare ! in {query}"),
                    };
                    if op.len() == 2 {
                        chars.next();
                    }
                    out.push(Tok::Punct(op));
                }
                c if c.is_ascii_digit() => {
                    let mut number = c.to_string();
                    while let Some(&d) = chars.peek() {
                        if !(d.is_ascii_digit() || d == '.') {
                            break;
                        }
                        number.push(d);
                        chars.next();
                    }
                    out.push(Tok::Num(number));
                }
                c if c.is_ascii_alphabetic() || c == '_' || c == ':' => {
                    let mut ident = c.to_string();
                    while let Some(&d) = chars.peek() {
                        if !(d.is_ascii_alphanumeric() || d == '_' || d == ':') {
                            break;
                        }
                        ident.push(d);
                        chars.next();
                    }
                    out.push(Tok::Ident(ident));
                }
                other => panic!("{other:?} is outside the subset: {query}"),
            }
        }
        out
    }

    struct Parser<'a> {
        toks: Vec<Tok>,
        at: usize,
        query: &'a str,
    }

    impl Parser<'_> {
        fn next(&mut self) -> Tok {
            let tok = self
                .toks
                .get(self.at)
                .cloned()
                .unwrap_or_else(|| panic!("a query cut short: {}", self.query));
            self.at += 1;
            tok
        }

        fn peek(&self) -> Option<&Tok> {
            self.toks.get(self.at)
        }

        fn expect(&mut self, punct: &'static str) {
            let tok = self.next();
            assert_eq!(tok, Tok::Punct(punct), "{}", self.query);
        }

        fn ident(&mut self) -> String {
            match self.next() {
                Tok::Ident(name) => name,
                other => panic!("{other:?} where a name goes: {}", self.query),
            }
        }

        fn expr(&mut self) -> Node {
            match self.next() {
                Tok::Num(_) => Node::Number,
                Tok::Ident(name) if name == "sum" => {
                    assert_eq!(self.ident(), "by", "only `sum by`: {}", self.query);
                    self.expect("(");
                    let mut by = vec![self.ident()];
                    while self.peek() == Some(&Tok::Punct(",")) {
                        self.next();
                        by.push(self.ident());
                    }
                    self.expect(")");
                    self.expect("(");
                    let expr = Box::new(self.expr());
                    self.expect(")");
                    Node::Sum { by, expr }
                }
                Tok::Ident(name) if self.peek() == Some(&Tok::Punct("(")) => {
                    self.next();
                    let mut args = vec![self.expr()];
                    while self.peek() == Some(&Tok::Punct(",")) {
                        self.next();
                        args.push(self.expr());
                    }
                    self.expect(")");
                    Node::Call { name, args }
                }
                Tok::Ident(metric) => {
                    self.expect("{");
                    let mut matchers = Vec::new();
                    loop {
                        let name = self.ident();
                        let op = match self.next() {
                            Tok::Punct("=") => Op::Equal,
                            Tok::Punct("!=") => Op::NotEqual,
                            Tok::Punct("=~") => Op::Re,
                            Tok::Punct("!~") => Op::NotRe,
                            other => panic!("{other:?} where a matcher goes: {}", self.query),
                        };
                        let Tok::Str(value) = self.next() else {
                            panic!("an unquoted value: {}", self.query)
                        };
                        matchers.push(Matcher { name, op, value });
                        match self.next() {
                            Tok::Punct(",") => {}
                            Tok::Punct("}") => break,
                            other => panic!("{other:?} in a selector: {}", self.query),
                        }
                    }
                    if self.peek() == Some(&Tok::Punct("[")) {
                        self.next();
                        assert!(matches!(self.next(), Tok::Num(_)), "{}", self.query);
                        let unit = self.ident();
                        assert!(matches!(unit.as_str(), "s" | "m" | "h"), "{}", self.query);
                        self.expect("]");
                    }
                    Node::Selector(Selector { metric, matchers })
                }
                other => panic!("{other:?} where an expression goes: {}", self.query),
            }
        }
    }

    /// `query` parsed whole: a leftover token (`or`, `offset`, `+`, …) is refused.
    fn parse(query: &str) -> Node {
        let mut parser = Parser {
            toks: tokens(query),
            at: 0,
            query,
        };
        let node = parser.expr();
        assert_eq!(parser.at, parser.toks.len(), "a leftover in {query}");
        node
    }

    /// Every node of `node`, depth first.
    fn walk<'a>(node: &'a Node, out: &mut Vec<&'a Node>) {
        out.push(node);
        match node {
            Node::Sum { expr, .. } => walk(expr, out),
            Node::Call { args, .. } => args.iter().for_each(|arg| walk(arg, out)),
            Node::Selector(_) | Node::Number => {}
        }
    }

    fn selectors<'a>(nodes: &[&'a Node]) -> Vec<&'a Selector> {
        nodes
            .iter()
            .filter_map(|node| match node {
                Node::Selector(selector) => Some(selector),
                _ => None,
            })
            .collect()
    }

    /// The checks C4 makes of every rendered query.
    fn check(query: &str, scope: &TenantScope) {
        let expr = parse(query);
        let mut nodes = Vec::new();
        walk(&expr, &mut nodes);
        let tenant = scope.tenant_text();
        let found = selectors(&nodes);
        assert!(!found.is_empty(), "{query}");
        for selector in found {
            assert!(!selector.metric.is_empty(), "{query}");
            let matchers = &selector.matchers;
            assert!(matchers.len() >= 2, "{query}");
            assert_eq!(matchers[0].name, promql::TENANT, "{query}");
            assert_eq!(matchers[0].op, Op::Equal, "{query}");
            assert_eq!(matchers[0].value, tenant, "{query}");
            assert_eq!(matchers[1].name, promql::ENTRY, "{query}");
            assert_eq!(matchers[1].op, Op::Equal, "{query}");
            assert_eq!(matchers[1].value, "true", "{query}");
            // No other matcher names the tenant.
            assert_eq!(
                matchers.iter().filter(|m| m.name == promql::TENANT).count(),
                1,
                "{query}"
            );
        }
        for node in &nodes {
            match node {
                Node::Sum { by, .. } => assert_eq!(by[0], promql::TENANT, "{query}"),
                Node::Call { name, .. } => assert!(
                    matches!(name.as_str(), "rate" | "increase" | "histogram_quantile"),
                    "{query}"
                ),
                Node::Selector(_) | Node::Number => {}
            }
        }
    }

    #[test]
    fn the_subset_parser_refuses_operators() {
        for query in [
            "m{a=\"b\"} or vector(1)",
            "sum by (a) (m{a=\"b\"}) / 2",
            "m{a=\"b\"} offset 5m",
            "m{a=\"b\"} @ 100",
            "sum without (a) (m{a=\"b\"})",
            "m{a=\"b\"}[5m:1m]",
            "m{a=b}",
            "-m{a=\"b\"}",
            "m{a==\"b\"}",
        ] {
            assert!(
                std::panic::catch_unwind(|| parse(query)).is_err(),
                "{query} parsed"
            );
        }
        assert!(matches!(
            parse("histogram_quantile(0.5, sum by (a, le) (increase(m{a=\"b\"}[60s])))"),
            Node::Call { .. }
        ));
    }

    fn rendered(scope: &TenantScope, filters: Filters<'_>) -> Vec<String> {
        let calls = promql::selector(scope, "traces_spanmetrics_calls_total", filters).unwrap();
        let latency = Filters {
            status: Some(Status::NotUpgraded),
            ..filters
        };
        let bucket = promql::selector(scope, "traces_spanmetrics_latency_bucket", latency).unwrap();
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
                        let expr = parse(&query);
                        let mut nodes = Vec::new();
                        walk(&expr, &mut nodes);
                        for selector in selectors(&nodes) {
                            let values: Vec<&str> = selector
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
    fn not_upgraded_is_every_status_but_101() {
        let scope = scope();
        let query = promql::selector(
            &scope,
            "m",
            Filters {
                route: Some("realtime.socket"),
                status: Some(Status::NotUpgraded),
                ..Filters::default()
            },
        )
        .unwrap();
        check(&query, &scope);
        let Node::Selector(selector) = parse(&query) else {
            panic!("{query}")
        };
        let status = selector
            .matchers
            .iter()
            .find(|m| m.name == promql::STATUS)
            .unwrap();
        assert_eq!(status.op, Op::NotEqual, "{query}");
        assert_eq!(status.value, "101", "{query}");
    }

    #[test]
    fn own_routes_are_left_out_unless_named() {
        let scope = scope();
        let all = promql::selector(&scope, "m", Filters::default()).unwrap();
        let Node::Selector(selector) = parse(&all) else {
            panic!("{all}")
        };
        let route = selector
            .matchers
            .iter()
            .find(|m| m.name == promql::ROUTE)
            .unwrap();
        assert_eq!(route.op, Op::NotRe, "{all}");
        // The decoded regex: escaped dots, so only the module's own route ids match.
        assert_eq!(route.value, "module\\.kn-observability\\..*", "{all}");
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
