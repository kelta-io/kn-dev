#![allow(clippy::unwrap_used)]

use std::cell::RefCell;
use std::collections::BTreeSet;

use html5ever::tendril::StrTendril;
use html5ever::tokenizer::{BufferQueue, TagKind, Token, TokenSink, TokenSinkResult, Tokenizer, TokenizerOpts};
use kn_config::Secret;
use kn_template::Limits;
use proptest::prelude::*;
use serde_json::{Value, json};

use super::super::render::{self, Brand, Context, Rendered};
use super::*;

/// A send's limits as they are seeded (`notify.render.fuel`, `notify.message.max-bytes`).
const SEND: Limits = Limits {
    fuel: 100_000,
    max_bytes: 1_048_576,
};

fn schema(properties: Value) -> Value {
    json!({"type": "object", "properties": properties})
}

fn paragraph(content: Value) -> Value {
    json!({"type": "paragraph", "content": content})
}

fn words(words: &str) -> Value {
    json!({"type": "text", "text": words})
}

fn branded() -> Brand {
    Brand::checked(Some("https://cdn.example.com/logo.png"), Some("#1a2b3c")).named(Some("North"))
}

fn render_sources(sources: &Sources, values: &Value, brand: &Brand) -> Rendered {
    render::render(
        render::Sources {
            subject: "x",
            html: &sources.html,
            text: Some(&sources.text),
        },
        Context {
            tenant_name: "Example & Co",
            tenant_slug: "example",
            tenant_brand: brand,
            tenant_app_url: "https://app.example.com/example",
            recipient: &Secret::new("ada@example.com".to_owned()),
            variables: values,
        },
        SEND,
    )
    .unwrap()
}

/// The HTML and the plain part of `blocks`.
fn draw(blocks: Value, variables: &Value, values: &Value) -> (String, String) {
    let sources = compile(&json!({"blocks": blocks}), variables).unwrap();
    let mail = render_sources(&sources, values, &Brand::default());
    (mail.html.expose().clone(), mail.text.unwrap().expose().clone())
}

fn plain_of(blocks: Value, variables: &Value, values: &Value) -> String {
    draw(blocks, variables, values).1
}

/// Each error's field and code.
fn refusals(blocks: Value, variables: &Value) -> Vec<(String, String)> {
    compile(&json!({"blocks": blocks}), variables)
        .unwrap_err()
        .into_iter()
        .map(|error| (error.field.unwrap(), error.code.unwrap()))
        .collect()
}

fn one(field: &str, code: &str) -> Vec<(String, String)> {
    vec![(field.to_owned(), code.to_owned())]
}

/// What an HTML reader makes of a mail: its tags with their attributes, and the text between.
#[derive(Debug, PartialEq, Eq)]
enum Read {
    Open(String, Vec<(String, String)>),
    Close(String),
    Text(String),
}

#[derive(Default)]
struct Reader(RefCell<Vec<Read>>);

impl TokenSink for Reader {
    type Handle = ();

    fn process_token(&self, token: Token, _line: u64) -> TokenSinkResult<()> {
        let mut read = self.0.borrow_mut();
        match token {
            Token::TagToken(tag) if tag.kind == TagKind::StartTag => read.push(Read::Open(
                tag.name.to_string(),
                tag.attrs
                    .iter()
                    .map(|a| (a.name.local.to_string(), a.value.to_string()))
                    .collect(),
            )),
            Token::TagToken(tag) => read.push(Read::Close(tag.name.to_string())),
            Token::CharacterTokens(characters) => match read.last_mut() {
                Some(Read::Text(text)) => text.push_str(&characters),
                _ => read.push(Read::Text(characters.to_string())),
            },
            Token::NullCharacterToken | Token::CommentToken(_) => read.push(Read::Text("\u{0}".to_owned())),
            _ => {}
        }
        TokenSinkResult::Continue
    }
}

fn read(html: &str) -> Vec<Read> {
    let input = BufferQueue::default();
    input.push_back(StrTendril::from_slice(html));
    let tokenizer = Tokenizer::new(Reader::default(), TokenizerOpts::default());
    let _ = tokenizer.feed(&input);
    tokenizer.end();
    tokenizer.sink.0.into_inner()
}

/// The words of a mail, in order, and where its links go.
fn words_and_links(html: &str) -> (Vec<String>, Vec<String>) {
    let (mut words, mut links) = (Vec::new(), Vec::new());
    for part in read(html) {
        match part {
            Read::Text(text) => words.extend(text.split_whitespace().map(str::to_owned)),
            Read::Open(tag, attributes) if tag == "a" => {
                links.extend(
                    attributes
                        .into_iter()
                        .filter(|(name, _)| name == "href")
                        .map(|(_, to)| to),
                );
            }
            _ => {}
        }
    }
    (words, links)
}

const EVERY_BLOCK: &str =
    include_str!("../../../../../../kn-protocol/schemas/notify/examples/message-body/valid/every-block.json");
const LOAN_REMINDER: &str =
    include_str!("../../../../../../kn-protocol/schemas/notify/examples/message-body/valid/loan-reminder.json");

fn loan_variables() -> Value {
    schema(json!({
        "firstName": {"type": "string"}, "item": {"type": "string"}, "dueOn": {"type": "string"},
        "late": {"type": "boolean"}, "link": {"type": "string", "format": "uri"},
    }))
}

/// Kn-dev spec p8/45 §3: the example, with every value and with every optional one left out.
#[test]
fn the_example_with_and_without_its_optional_values() {
    let body: Value = serde_json::from_str(LOAN_REMINDER).unwrap();
    let sources = compile(&body, &loan_variables()).unwrap();
    let all = json!({"firstName": "Ada", "item": "a drill", "dueOn": "1 May", "late": true, "link": "https://example.com/l/1"});
    let mail = render_sources(&sources, &all, &branded());
    assert_eq!(
        mail.text.unwrap().expose(),
        "Hi Ada,\n\nThis is overdue.\n\nPlease return a drill by 1 May.\n\nSee the loan: https://example.com/l/1"
    );
    let html = mail.html.expose();
    assert!(html.contains("<strong>This is overdue.</strong>"), "{html}");
    assert!(html.contains("background-color:#1a2b3c"), "{html}");
    for missing in [json!({}), json!({"firstName": null, "late": null, "link": null})] {
        let mut values = json!({"item": "a drill", "dueOn": "1 May"});
        values
            .as_object_mut()
            .unwrap()
            .extend(missing.as_object().unwrap().clone());
        let mail = render_sources(&sources, &values, &Brand::default());
        assert_eq!(
            mail.text.unwrap().expose(),
            "Hi there,\n\nPlease return a drill by 1 May."
        );
        let html = mail.html.expose();
        for gone in ["<a ", "<img", "See the loan", "overdue"] {
            assert!(!html.contains(gone), "{gone}: {html}");
        }
    }
}

/// Every block and inline in both parts (R34): a whole document with inline styles, one column, and
/// no script, form, sheet or font.
#[test]
fn what_is_drawn() {
    let body: Value = serde_json::from_str(EVERY_BLOCK).unwrap();
    let variables = schema(json!({
        "name": {"type": "string"}, "kind": {"type": "string"},
        "count": {"type": "integer"}, "link": {"type": "string"},
    }));
    let sources = compile(&body, &variables).unwrap();
    let values = json!({"name": "Ada", "kind": "early", "count": 0, "link": "https://example.com/open"});
    let mail = render_sources(&sources, &values, &branded());
    let html = mail.html.expose();
    assert_eq!(
        mail.text.unwrap().expose(),
        "Hello\n\nNews\n\nRead the page (https://example.com/a)\nAda (https://app.example.com/example) or \
         write to us (mailto:help@example.com)\n\n- One\n- Ada\n\n---\n\nA picture\n\nNone\n\n\
         Open: https://example.com/open"
    );
    let read = read(html);
    let tags: BTreeSet<&str> = read
        .iter()
        .filter_map(|part| match part {
            Read::Open(tag, _) => Some(tag.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(
        tags,
        BTreeSet::from([
            "a", "body", "br", "em", "h1", "h2", "head", "hr", "html", "img", "li", "meta", "ol", "p", "table", "td",
            "tr"
        ])
    );
    assert!(html.contains("max-width:600px"));
    let images: Vec<_> = read
        .iter()
        .filter_map(|part| match part {
            Read::Open(tag, attributes) if tag == "img" => Some(attributes.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(images[0][0], ("src".into(), "https://cdn.example.com/logo.png".into()));
    assert_eq!(images[0][1], ("alt".into(), "Example & Co".into()));
    assert_eq!(images[1][2], ("width".into(), "300".into()));
    assert_eq!(
        words_and_links(html).1,
        [
            "https://example.com/a",
            "https://app.example.com/example",
            "mailto:help@example.com",
            "https://example.com/open"
        ]
    );
    // Without a brand there is no logo, and a button is a plain link.
    let plain = render_sources(&sources, &values, &Brand::default());
    assert!(!plain.html.expose().contains("cdn.example.com"));
    assert!(
        plain
            .html
            .expose()
            .contains(r#"<a href="https:&#x2f;&#x2f;example.com&#x2f;open">Open</a>"#)
    );
}

/// The blank lines of the plain part belong to what prints: it never starts or ends with one.
#[test]
fn a_block_that_prints_nothing_leaves_no_gap() {
    let variables = schema(json!({"on": {"type": "boolean"}, "to": {"type": "string"}}));
    let when =
        |said: &str| json!({"type": "if", "when": {"variable": "on"}, "then": [paragraph(json!([words(said)]))]});
    let blocks = json!([
        {"type": "logo"},
        when("First"),
        paragraph(json!([words("Always")])),
        when("Last"),
        {"type": "button", "label": "Open", "href": {"variable": "to"}},
    ]);
    assert_eq!(plain_of(blocks.clone(), &variables, &json!({"on": false})), "Always");
    assert_eq!(
        plain_of(blocks, &variables, &json!({"on": true, "to": "https://example.com/"})),
        "First\n\nAlways\n\nLast\n\nOpen: https://example.com/"
    );
    // Either branch may be all there is.
    let either = json!([when("If"), {"type": "if", "when": {"variable": "on"},
        "then": [when("Also"), paragraph(json!([words("Yes")])), {"type": "divider"}],
        "else": [paragraph(json!([words("No")]))]}]);
    assert_eq!(plain_of(either.clone(), &variables, &json!({})), "No");
    assert_eq!(
        plain_of(either, &variables, &json!({"on": true})),
        "If\n\nAlso\n\nYes\n\n---"
    );
}

/// R28: a shape the profile does not have, at the member that is wrong.
#[test]
fn refused_shapes_each_at_its_node() {
    let none = schema(json!({}));
    for (blocks, field, code) in [
        (json!([]), "body/blocks", "minItems"),
        (json!([{"type": "table"}]), "body/blocks/0", "oneOf"),
        (json!([{"type": "html", "html": "<b>"}]), "body/blocks/0", "oneOf"),
        (
            json!([{"type": "heading", "level": 3, "content": []}]),
            "body/blocks/0/level",
            "maximum",
        ),
        (
            json!([paragraph(json!([{"type": "text", "text": "a", "color": "fg"}]))]),
            "body/blocks/0/content/0/color",
            "additionalProperties",
        ),
        (
            json!([{"type": "list", "items": [{"content": [{"type": "text", "text": ""}]}]}]),
            "body/blocks/0/items/0/content/0/text",
            "minLength",
        ),
        (
            json!([{"type": "image", "src": "https://example.com/a.png"}]),
            "body/blocks/0",
            "required",
        ),
        (
            json!([{"type": "if", "when": {"variable": "a", "equals": -1}, "then": [{"type": "logo"}]}]),
            "body/blocks/0/when/equals",
            "oneOf",
        ),
        (
            json!([{"type": "if", "when": {"variable": "a"}, "then": [{"type": "spacer"}]}]),
            "body/blocks/0/then/0",
            "oneOf",
        ),
        (
            json!([paragraph(json!([words("a\u{0}b")]))]),
            "body/blocks/0/content/0/text",
            "pattern",
        ),
    ] {
        let found = refusals(blocks.clone(), &none);
        assert!(
            found.contains(&(field.to_owned(), code.to_owned())),
            "{blocks}: {found:?}"
        );
        assert!(found.iter().all(|(at, _)| at.starts_with(field)), "{blocks}: {found:?}");
    }
    for body in [json!(null), json!([]), json!({}), json!({"blocks": "x"}), json!("x")] {
        assert!(compile(&body, &none).is_err(), "{body}");
    }
}

/// R28: 500 blocks and inlines and 8 levels, not one more; the error is at the node.
#[test]
fn a_mail_has_a_most_nodes_and_levels() {
    let none = schema(json!({"on": {"type": "boolean"}}));
    let many = |n: usize| Value::Array(vec![json!({"type": "divider"}); n]);
    assert!(compile(&json!({"blocks": many(MAX_NODES)}), &none).is_ok());
    let error = compile(&json!({"blocks": many(MAX_NODES + 1)}), &none)
        .unwrap_err()
        .remove(0);
    assert_eq!(error.code(), "messageBodyTooComplex");
    assert_eq!(error.field.as_deref(), Some("body/blocks/500"));
    assert_eq!(Value::Object(error.meta), json!({"reason": "nodes", "limit": 500}));
    let deep = |levels: usize| {
        (1..levels).fold(
            json!([{"type": "divider"}]),
            |inner, _| json!([{"type": "if", "when": {"variable": "on"}, "then": inner}]),
        )
    };
    assert!(compile(&json!({"blocks": deep(MAX_DEPTH)}), &none).is_ok());
    let error = compile(&json!({"blocks": deep(MAX_DEPTH + 1)}), &none)
        .unwrap_err()
        .remove(0);
    assert_eq!(Value::Object(error.meta), json!({"reason": "depth", "limit": 8}));
    assert_eq!(
        error.field,
        Some(format!("body/blocks/0{}", "/then/0".repeat(MAX_DEPTH)))
    );
}

/// The largest body a save takes renders within a send's seeded fuel, its costliest inline included.
#[test]
fn the_largest_body_renders_within_a_sends_fuel() {
    let variables = schema(json!({"a": {"type": "string"}, "b": {"type": "string"}}));
    let inline = json!({"type": "link", "text": {"variable": "a"}, "href": {"variable": "b"}});
    let blocks = json!([paragraph(Value::Array(vec![inline; MAX_NODES - 1]))]);
    draw(blocks, &variables, &json!({"a": "x", "b": "https://example.com/"}));
    let buttons = Value::Array(vec![
        json!({"type": "button", "label": "{{ a }}", "href": {"variable": "b"}});
        MAX_NODES
    ]);
    draw(buttons, &variables, &json!({"b": "https://example.com/"}));
}

/// R29: the names a mail may use, and what an absent value prints.
#[test]
fn a_name_is_a_declared_scalar_or_a_reserved_one() {
    let variables = schema(json!({
        "word": {"type": "string"}, "maybe": {"type": ["string", "null"]}, "n": {"type": "number"},
        "i": {"type": "integer"}, "on": {"type": "boolean"}, "who": {"type": "object"},
        "list": {"type": "array"}, "mixed": {"type": ["string", "number"]}, "open": {},
    }));
    let show = |name: &str| json!([paragraph(json!([{"type": "variable", "name": name}]))]);
    for name in [
        "word",
        "maybe",
        "n",
        "i",
        "on",
        "tenant.name",
        "tenant.brand.name",
        "tenant.appUrl",
        "recipient.email",
    ] {
        let sources = compile(&json!({"blocks": show(name)}), &variables).unwrap();
        render_sources(&sources, &json!({}), &Brand::default());
    }
    for name in [
        "nobody",
        "who",
        "who.name",
        "list",
        "mixed",
        "open",
        "tenant",
        "tenant.slug",
        "tenant.brand.logoUrl",
        "recipient",
    ] {
        assert_eq!(
            refusals(show(name), &variables),
            one("body/blocks/0/content/0/name", "undeclaredVariable"),
            "{name}"
        );
    }
    assert_eq!(
        refusals(
            json!([{"type": "if", "when": {"variable": "x"}, "then": [paragraph(json!([
                {"type": "link", "text": {"variable": "y"}, "href": "https://example.com/"}]))]}]),
            &variables
        ),
        [
            (
                "body/blocks/0/when/variable".to_owned(),
                "undeclaredVariable".to_owned()
            ),
            (
                "body/blocks/0/then/0/content/0/text/variable".to_owned(),
                "undeclaredVariable".to_owned()
            ),
        ]
    );
    let blocks = json!([paragraph(json!([
        {"type": "variable", "name": "tenant.brand.name", "fallback": "us"}, words("|"),
        {"type": "variable", "name": "word"}, words("|"), {"type": "variable", "name": "n"}, words("|"),
        {"type": "variable", "name": "recipient.email"},
    ]))]);
    assert_eq!(
        plain_of(blocks.clone(), &variables, &json!({"word": null, "n": 0})),
        "us||0|ada@example.com"
    );
    assert_eq!(
        plain_of(blocks, &variables, &json!({"word": "{{ n }}", "n": 1.5})),
        "us|{{ n }}|1.5|ada@example.com"
    );
}

/// R32: the addresses a mail may hold, and what is left without one.
#[test]
fn an_address_is_https_mailto_or_a_text_variable() {
    let variables = schema(json!({"to": {"type": "string"}, "n": {"type": "integer"}}));
    let button = |href: Value| json!([{"type": "button", "label": "Go", "href": href}]);
    for href in [
        json!("http://example.com/"),
        json!("javascript:alert(1)"),
        json!("JavaScript:alert(1)"),
        json!("data:text/html,x"),
        json!("//example.com/"),
        json!("/a"),
        json!("https://user@example.com/"),
        json!("https://user:pass@example.com/"),
        json!("https://"),
        json!("mailto:"),
        json!("{{ to }}"),
        json!({"variable": "n"}),
        json!({"variable": "nobody"}),
        json!({"variable": "tenant.name"}),
        json!({"variable": "recipient.email"}),
    ] {
        assert_eq!(
            refusals(button(href.clone()), &variables),
            one("body/blocks/0/href", "messageLinkInvalid"),
            "{href}"
        );
        let link = json!([paragraph(json!([{"type": "link", "text": "a", "href": href}]))]);
        assert_eq!(
            refusals(link, &variables),
            one("body/blocks/0/content/0/href", "messageLinkInvalid"),
            "{href}"
        );
    }
    for src in [
        "http://example.com/a.png",
        "https://u@example.com/a.png",
        "mailto:a@example.com",
        "data:image/png,x",
        "cid:a",
    ] {
        assert_eq!(
            refusals(json!([{"type": "image", "src": src, "alt": "a"}]), &variables),
            one("body/blocks/0/src", "messageLinkInvalid"),
            "{src}"
        );
    }
    // What is written is the address as it was read, so a `{` or a quote in it is no code either.
    let (html, text) = draw(
        button(json!("https://example.com/{{to}}?q={% if %}&a='\"<b>")),
        &variables,
        &json!({"to": "x"}),
    );
    let (_, links) = words_and_links(&html);
    assert_eq!(links.len(), 1);
    assert_eq!(text, format!("Go: {}", links[0]));
    assert!(
        links[0].starts_with("https://example.com/%7B%7Bto%7D%7D?q="),
        "{links:?}"
    );

    let sentence = json!([paragraph(
        json!([words("See "), {"type": "link", "text": "the page", "href": {"variable": "to"}}, words(".")])
    )]);
    for (values, plain, links) in [
        (
            json!({"to": "https://example.com/"}),
            "See the page (https://example.com/).",
            1,
        ),
        (json!({"to": ""}), "See the page.", 0),
        (json!({"to": null}), "See the page.", 0),
        (json!({}), "See the page.", 0),
    ] {
        let (html, text) = draw(sentence.clone(), &variables, &values);
        assert_eq!(text, plain);
        assert_eq!(words_and_links(&html).1.len(), links, "{values}");
        let (html, _) = draw(button(json!({"variable": "to"})), &variables, &values);
        assert_eq!(html.contains("Go"), links == 1, "{values}");
    }
    // A link that shows its address shows it once.
    let shown = json!([paragraph(
        json!([{"type": "link", "text": {"variable": "to"}, "href": {"variable": "to"}}])
    )]);
    assert_eq!(
        plain_of(shown, &variables, &json!({"to": "https://example.com/"})),
        "https://example.com/"
    );
}

/// R33: what holds, by type, and that an absent value is false and never fails.
#[test]
fn a_condition_tests_one_value() {
    let variables = schema(json!({"s": {"type": "string"}, "b": {"type": "boolean"}, "n": {"type": "number"}}));
    let holds = |when: Value, values: &Value| {
        let blocks = json!([{"type": "if", "when": when,
            "then": [paragraph(json!([words("yes")]))], "else": [paragraph(json!([words("no")]))]}]);
        match plain_of(blocks, &variables, values).trim_end() {
            "yes" => true,
            "no" => false,
            other => panic!("{other}"),
        }
    };
    for (when, values, expected) in [
        (json!({"variable": "s"}), json!({"s": "x"}), true),
        (json!({"variable": "s"}), json!({"s": ""}), false),
        (json!({"variable": "b"}), json!({"b": true}), true),
        (json!({"variable": "b"}), json!({"b": false}), false),
        (json!({"variable": "n"}), json!({"n": 0}), true),
        (json!({"variable": "n"}), json!({"n": -1}), true),
        (
            json!({"variable": "s", "equals": "a b-c_d.e"}),
            json!({"s": "a b-c_d.e"}),
            true,
        ),
        (json!({"variable": "s", "equals": "a"}), json!({"s": "A"}), false),
        (json!({"variable": "s", "equals": "1"}), json!({"s": "1"}), true),
        (json!({"variable": "b", "equals": false}), json!({"b": false}), true),
        (json!({"variable": "b", "equals": true}), json!({"b": false}), false),
        (json!({"variable": "n", "equals": 0}), json!({"n": 0}), true),
        (json!({"variable": "n", "equals": 0}), json!({"n": 1}), false),
        (json!({"variable": "n", "equals": -0.0}), json!({"n": 0}), true),
        (json!({"variable": "n", "equals": 1.5}), json!({"n": 1.5}), true),
        (json!({"variable": "n", "equals": 2.0}), json!({"n": 2}), true),
        (json!({"variable": "n", "equals": 1e-7}), json!({"n": 1e-7}), true),
        (json!({"variable": "n", "equals": 1e300}), json!({"n": 1e300}), true),
        (
            json!({"variable": "n", "equals": u64::MAX}),
            json!({"n": u64::MAX}),
            true,
        ),
    ] {
        assert_eq!(holds(when.clone(), &values), expected, "{when} {values}");
        for none in [json!({}), json!({"s": null, "b": null, "n": null})] {
            assert!(!holds(when.clone(), &none), "{when} {none}");
        }
    }
    // The engine holds `1 == true`, so a value of another type is refused rather than compared.
    for when in [
        json!({"variable": "n", "equals": true}),
        json!({"variable": "b", "equals": 1}),
        json!({"variable": "s", "equals": 1}),
        json!({"variable": "n", "equals": "1"}),
    ] {
        assert_eq!(
            refusals(
                json!([{"type": "if", "when": when, "then": [{"type": "logo"}]}]),
                &variables
            ),
            one("body/blocks/0/when/equals", "type"),
            "{when}"
        );
    }
}

/// An author's string: any characters, and much of what a template or a browser would act on.
fn author() -> impl Strategy<Value = String> {
    let piece = prop_oneof![
        3 => any::<char>().prop_filter("no stored JSON holds it", |c| *c != '\0').prop_map(String::from),
        4 => prop::sample::select(vec![
            "{", "}", "{{", "}}", "{%", "%}", "{#", "#}", "{%-", "-%}", "{{-", "-}}", "{{ tenant.name }}",
            "{% endif %}", "{% raw %}", "\\", "\\'", "\\u007b", "'", "\"", "`", "<", ">", "</a>", "<script>", "<!--",
            "-->", "]]>", "&", "&lt;", "&#123;", "&amp;amp;", "\r", "\n", "\r\n", "\t", " ", "\u{feff}", "\u{202e}",
        ])
        .prop_map(str::to_owned),
    ];
    prop::collection::vec(piece, 1..12).prop_map(|pieces| pieces.concat())
}

proptest! {
    /// R31: every author string comes back from the real renderer and an HTML reader as it was
    /// written, in both parts, and makes no tag of its own.
    #[test]
    fn author_text_is_never_code(
        written in author(), fallback in author(), label in author(), alt in author(), link in author(), item in author(),
    ) {
        let variables = schema(json!({"gone": {"type": "string"}}));
        let blocks = json!([
            paragraph(json!([{"type": "text", "text": written, "marks": ["bold"]}])),
            paragraph(json!([{"type": "variable", "name": "gone", "fallback": fallback}])),
            {"type": "button", "label": label, "href": "https://example.com/b"},
            {"type": "image", "src": "https://example.com/a.png", "alt": alt},
            paragraph(json!([{"type": "link", "text": link, "href": "https://example.com/l"}])),
            {"type": "list", "items": [{"content": [words(&item)]}]},
        ]);
        let (html, plain) = draw(blocks, &variables, &json!({}));
        prop_assert_eq!(
            plain,
            format!(
                "{written}\n\n{fallback}\n\n{label}: https://example.com/b\n\n{alt}\n\n\
                 {link} (https://example.com/l)\n\n- {item}"
            )
        );
        let read = read(&html);
        let texts: Vec<&str> = read
            .iter()
            .filter_map(|part| match part {
                Read::Text(text) => Some(text.as_str()),
                _ => None,
            })
            .collect();
        prop_assert_eq!(texts, [&written, &fallback, &label, &link, &item]);
        let alts: Vec<&str> = read
            .iter()
            .filter_map(|part| match part {
                Read::Open(tag, attributes) if tag == "img" => Some(attributes[1].1.as_str()),
                _ => None,
            })
            .collect();
        prop_assert_eq!(alts, [&alt]);
        let inside = read.iter().filter(|part| matches!(part, Read::Open(..))).count();
        // html, head, 2 meta, body, 2 × (table, tr, td); 4 p, strong, button and link a, img, ul, li.
        prop_assert_eq!(inside, 11 + 11);
    }
}

fn record(body: Value, subject: &str, properties: Value) -> crate::Record {
    json!({"key": "loan.reminder", "subject": subject, "body": body, "variables": schema(properties)})
        .as_object()
        .unwrap()
        .clone()
}

fn save(record: &crate::Record) -> Vec<(String, String)> {
    super::super::errors(record, &BTreeSet::new(), &BTreeSet::new(), 1_000_000)
        .into_iter()
        .map(|error| (error.field.unwrap(), error.code.unwrap()))
        .collect()
}

/// R35: a mail's body may hold a secret, as its HTML may; its subject and a channel part never.
#[test]
fn a_secret_stays_out_of_the_subject() {
    let link = json!({"link": {"type": "string", "x-kn-secret": true}});
    let body = json!({"blocks": [{"type": "button", "label": "Open", "href": {"variable": "link"}},
        paragraph(json!([{"type": "variable", "name": "link"}]))]});
    assert_eq!(save(&record(body.clone(), "Your link", link.clone())), []);
    assert_eq!(
        save(&record(body.clone(), "Your link {{ link }}", link.clone())),
        one("subject", "secretVariable")
    );
    let mut item = record(body.clone(), "Your link", link);
    item.insert("channels".into(), json!({"sms": {"text": "{{ link }}"}}));
    let catalog = super::super::ChannelCatalog::from([("sms".to_owned(), vec!["text".to_owned()])]);
    assert_eq!(
        super::super::channel_errors(&item, &catalog)[0].code(),
        "secretVariable"
    );
    // The floor of a packaged key holds for a body too.
    let open = record(body, "Hello", json!({"link": {"type": "string"}}));
    let errors = super::super::errors(&open, &BTreeSet::new(), &BTreeSet::from(["link".to_owned()]), 1_000_000);
    assert_eq!(errors.len(), 1);
    assert_eq!(errors[0].field.as_deref(), Some("variables"));
    assert_eq!(errors[0].code(), "secretVariable");
}

/// R27 and R30: one source, no plain part beside a body, and a made source under a written one's
/// size.
#[test]
fn a_template_has_one_source() {
    let body = json!({"blocks": [{"type": "logo"}]});
    let item = |members: Value| {
        let mut item = record(Value::Null, "Hi", json!({}));
        item.extend(members.as_object().unwrap().clone());
        save(&item)
    };
    assert_eq!(item(json!({"body": body})), []);
    assert_eq!(item(json!({"body": body, "html": null, "text": null})), []);
    assert_eq!(item(json!({"html": "<p>", "text": "x"})), []);
    assert_eq!(item(json!({})), one("body", "messageSourceRequired"));
    assert_eq!(
        item(json!({"body": body, "html": "<p>"})),
        one("body", "messageSourceRequired")
    );
    assert_eq!(
        item(json!({"body": body, "text": "x"})),
        one("text", "messageTextDerived")
    );
    let long = paragraph(Value::Array(vec![words(&"<".repeat(10_000)); 20]));
    assert_eq!(item(json!({"body": {"blocks": [long]}})), one("body", "maxBytes"));
}

/// The packaged mails that are designed (R40), read in place.
const PACKAGED: &str =
    include_str!("../../../../../../kn-protocol/modules/kn-notify/package/records/message-templates.json");
/// What they were in HTML.
const BEFORE: &str = include_str!("testdata/packaged-html.json");

/// Every value of `properties` a mail's conditions can tell apart, in every combination.
fn combinations(properties: &Map<String, Value>, required: &[&str]) -> Vec<Value> {
    let mut all = vec![Map::new()];
    for (name, property) in properties {
        let mut values: Vec<Option<Value>> = match (property.get("enum"), property["type"].as_str().unwrap()) {
            (Some(Value::Array(values)), _) => values.iter().cloned().map(Some).collect(),
            (_, "boolean") => vec![Some(json!(true)), Some(json!(false))],
            _ if name == "mode" => vec![Some(json!("read-write")), Some(json!("read-only"))],
            _ if name.ends_with("Url") || name == "address" => {
                vec![Some(json!(format!("https://example.com/{name}?a=1&b=2")))]
            }
            _ => vec![Some(json!(format!("<{name}> & more")))],
        };
        if !required.contains(&name.as_str()) {
            values.push(None);
        }
        all = all
            .into_iter()
            .flat_map(|chosen: Map<String, Value>| {
                values.iter().map(move |value| {
                    let mut chosen = chosen.clone();
                    if let Some(value) = value {
                        chosen.insert(name.clone(), value.clone());
                    }
                    chosen
                })
            })
            .collect();
    }
    all.into_iter().map(Value::Object).collect()
}

/// R40: each packaged mail says and links to what its HTML did, for every value its conditions tell
/// apart, with a brand and without one.
#[test]
fn packaged_mails_keep_their_html_words_links_and_conditions() {
    let before: Value = serde_json::from_str(BEFORE).unwrap();
    let packaged: Value = serde_json::from_str(PACKAGED).unwrap();
    let designed: Vec<&Value> = packaged["records"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|row| !row["body"].is_null())
        .collect();
    let keys = |rows: &[&Value]| -> BTreeSet<String> {
        rows.iter().map(|row| row["key"].as_str().unwrap().to_owned()).collect()
    };
    let was: Vec<&Value> = before["records"].as_array().unwrap().iter().collect();
    assert_eq!(keys(&designed), keys(&was));
    for (row, was) in designed.iter().flat_map(|row| {
        was.iter()
            .filter(|was| was["key"] == row["key"])
            .map(move |was| (row, was))
    }) {
        let key = row["key"].as_str().unwrap();
        let variables = &row["variables"];
        let sources = compile(&row["body"], variables).unwrap();
        // Two mails wrote "None" for a workspace without a brand name; they say its name now.
        // One failed without its optional address.
        let html = was["html"]
            .as_str()
            .unwrap()
            .replace("{{ tenant.brand.name }}", "{{ tenant.brand.name or tenant.name }}")
            .replace("{% if address %}", "{% if address|default(false) %}");
        let empty = Map::new();
        let properties = variables["properties"].as_object().unwrap_or(&empty);
        let required: Vec<&str> = variables["required"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .collect();
        for values in combinations(properties, &required) {
            for brand in [Brand::default(), branded()] {
                let now = render_sources(&sources, &values, &brand);
                let then = render_sources(
                    &Sources {
                        html: html.clone(),
                        text: String::new(),
                    },
                    &values,
                    &brand,
                );
                assert_eq!(
                    words_and_links(now.html.expose()),
                    words_and_links(then.html.expose()),
                    "{key} {values}"
                );
                let images = |html: &str| {
                    read(html)
                        .into_iter()
                        .filter(|part| matches!(part, Read::Open(tag, _) if tag == "img"))
                        .count()
                };
                assert_eq!(images(now.html.expose()), images(then.html.expose()), "{key}");
            }
        }
    }
}
