#![allow(clippy::unwrap_used)]

use serde_json::json;

use super::*;
use crate::FLOW_PARAMETERS_INVALID;

/// A tool shaped like kn-notify's `notify.email`: a key member and its variables member.
fn tools() -> BTreeMap<String, Tool> {
    let tool = Tool {
        kind: "module".into(),
        input_schema: Some(json!({"type": "object", "properties": {
            "to": {"type": "string"},
            "templateKey": {"type": "string", "x-kn-widget": TEMPLATE_KEY},
            "variables": {"type": "object", "x-kn-widget": TEMPLATE_VARIABLES, TEMPLATE_FROM: "templateKey"},
        }})),
        ..Tool::default()
    };
    BTreeMap::from([("mail.send".to_owned(), tool)])
}

fn variant(locale: &str, variables: Value) -> Variant {
    Variant {
        locale: locale.into(),
        variables: Some(variables),
    }
}

/// `case.opened` with an `en` variant that needs `number` and a `de` one that needs `nummer`.
fn templates() -> BTreeMap<String, Template> {
    let template = Template {
        variants: vec![
            variant(
                "en",
                json!({"type": "object", "properties": {"number": {"type": "string", "maxLength": 5}},
                    "required": ["number"]}),
            ),
            variant(
                "de",
                json!({"type": "object", "properties": {"nummer": {"type": "string"}}, "required": ["nummer"]}),
            ),
        ],
        secret: false,
    };
    let secret = Template {
        variants: vec![variant(
            "en",
            json!({"type": "object", "properties": {"link": {"type": "string", "x-kn-secret": true}}}),
        )],
        secret: true,
    };
    BTreeMap::from([("case.opened".to_owned(), template), ("user.invite".to_owned(), secret)])
}

/// A one-state flow mailing with `parameters`.
fn mail(parameters: Value) -> Value {
    json!({"startAt": "Mail", "states": {"Mail": {"type": "task", "tool": "mail.send",
        "parameters": parameters, "end": true}}})
}

fn en() -> Vec<String> {
    lookup_order("en_US", "en")
}

/// `(pointer, constraint)` of each problem.
fn found(definition: &Value, order: &[String]) -> Vec<(String, String)> {
    problems(definition, &tools(), &templates(), order)
        .into_iter()
        .map(|problem| {
            assert_eq!(problem.code, FLOW_PARAMETERS_INVALID);
            let constraint = problem.meta["constraint"].as_str().unwrap().to_owned();
            (problem.pointer, constraint)
        })
        .collect()
}

const KEY: &str = "/states/Mail/parameters/templateKey";
const VARIABLES: &str = "/states/Mail/parameters/variables";

/// C8: a literal key no variant has is refused at its pointer, as is a key with a secret
/// variable (C7); an existing key is read.
#[test]
fn unknown_key_is_refused_at_its_pointer() {
    let unknown = mail(json!({"to": "a@example.com", "templateKey": "case.closed"}));
    assert_eq!(found(&unknown, &en()), [(KEY.to_owned(), TEMPLATE_UNKNOWN.to_owned())]);
    let problem = problems(&unknown, &tools(), &templates(), &en()).remove(0);
    assert!(problem.message.contains("case.closed"), "{}", problem.message);
    let secret = mail(json!({"to": "a@example.com", "templateKey": "user.invite", "variables": {"link": "x"}}));
    assert_eq!(found(&secret, &en()), [(KEY.to_owned(), SECRET_VARIABLE.to_owned())]);
    let known = mail(json!({"to": "a@example.com", "templateKey": "case.opened", "variables": {"number": "C-1"}}));
    assert_eq!(found(&known, &en()), []);
    assert_eq!(
        literal_keys(&unknown, &tools()),
        BTreeSet::from(["case.closed".to_owned()])
    );
}

/// C8: a variable the variant does not declare is refused at its member, a missing required one
/// at the variables member, a refused literal at its value; a `.$` member counts as given.
#[test]
fn undeclared_and_missing_variables_are_refused() {
    let undeclared = mail(json!({"templateKey": "case.opened", "variables": {"number": "C-1", "bogus": "x"}}));
    assert_eq!(
        found(&undeclared, &en()),
        [(format!("{VARIABLES}/bogus"), UNDECLARED_VARIABLE.to_owned())]
    );
    let undeclared_dynamic = mail(json!({"templateKey": "case.opened",
        "variables": {"number": "C-1", "bogus.$": "$.input.x"}}));
    assert_eq!(
        found(&undeclared_dynamic, &en()),
        [(format!("{VARIABLES}/bogus.$"), UNDECLARED_VARIABLE.to_owned())]
    );
    for missing in [
        mail(json!({"templateKey": "case.opened", "variables": {}})),
        mail(json!({"templateKey": "case.opened"})),
    ] {
        let problems = problems(&missing, &tools(), &templates(), &en());
        assert_eq!(problems.len(), 1, "{problems:?}");
        assert_eq!(problems[0].pointer, VARIABLES);
        assert_eq!(problems[0].meta["constraint"], "required");
        assert!(problems[0].message.contains("'number'"), "{}", problems[0].message);
    }
    let refused = mail(json!({"templateKey": "case.opened", "variables": {"number": "C-123456"}}));
    assert_eq!(
        found(&refused, &en()),
        [(format!("{VARIABLES}/number"), "maxLength".to_owned())]
    );
    let given_dynamic = mail(json!({"templateKey": "case.opened", "variables": {"number.$": "$.input.n"}}));
    assert_eq!(found(&given_dynamic, &en()), []);
}

/// C8: a dynamic key, and a dynamic variables member, are checked when the step runs.
#[test]
fn a_dynamic_key_is_not_checked() {
    let dynamic = mail(json!({"templateKey.$": "$.input.key", "variables": {"bogus": "x"}}));
    assert_eq!(found(&dynamic, &en()), []);
    assert!(literal_keys(&dynamic, &tools()).is_empty());
    let dynamic_variables = mail(json!({"templateKey": "case.opened", "variables.$": "$.input.variables"}));
    assert_eq!(found(&dynamic_variables, &en()), []);
    // A tool without the widgets names no template.
    let mut plain = tools();
    plain.get_mut("mail.send").unwrap().input_schema = Some(json!({"type": "object"}));
    let literal = mail(json!({"templateKey": "case.closed"}));
    assert!(problems(&literal, &plain, &templates(), &en()).is_empty());
}

/// C8: the variables are checked against the variant the tenant's default locale chooses (spec
/// p2/07 without a send locale: the tag, its language, the module's default); with none in that
/// lookup, they are checked when the step runs.
#[test]
fn the_default_locale_variant_is_the_one_checked() {
    assert_eq!(lookup_order("de_CH", "en"), ["de-ch", "de", "en"]);
    assert_eq!(lookup_order("EN", "en"), ["en"]);
    assert_eq!(lookup_order("not a tag", "en"), ["en"]);
    let german = mail(json!({"templateKey": "case.opened", "variables": {"nummer": "C-1"}}));
    assert_eq!(found(&german, &lookup_order("de_CH", "en")), []);
    assert_eq!(
        found(&german, &en()),
        [
            (VARIABLES.to_owned(), "required".to_owned()),
            (format!("{VARIABLES}/nummer"), UNDECLARED_VARIABLE.to_owned()),
        ]
    );
    let template = &templates()["case.opened"];
    assert_eq!(
        choose(template, &lookup_order("fr", "de_DE")).map(|v| v.locale.as_str()),
        None,
        "de-de is not de"
    );
    assert_eq!(
        found(&german, &lookup_order("fr", "pt")),
        [],
        "no variant in the lookup"
    );
    // Inside a map's iterator and a parallel's branch too.
    let nested = json!({"startAt": "Each", "states": {"Each": {"type": "map", "end": true, "iterator": {
        "startAt": "Mail", "states": {"Mail": {"type": "task", "tool": "mail.send", "end": true,
            "parameters": {"templateKey": "case.closed"}}}}}}});
    assert_eq!(
        found(&nested, &en()),
        [(
            "/states/Each/iterator/states/Mail/parameters/templateKey".to_owned(),
            TEMPLATE_UNKNOWN.to_owned()
        )]
    );
}
