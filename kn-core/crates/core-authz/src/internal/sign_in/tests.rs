#![allow(clippy::unwrap_used)]

use super::*;

fn row(key: &str, locale: &str, text: Value) -> MessageRow {
    (key.to_owned(), locale.to_owned(), text)
}

fn set(keys: &[&str]) -> BTreeSet<String> {
    keys.iter().map(|k| (*k).to_owned()).collect()
}

fn tags(list: &[&str]) -> Vec<String> {
    list.iter().map(|t| (*t).to_owned()).collect()
}

/// C9: each key is in the first requested locale that has a row (exact tag, then its language),
/// else `en`; a plural map is its `other`; `locale` is the first requested locale that matched.
#[test]
fn locales_fall_back_per_key_to_en() {
    let rows = vec![
        row("module.kn-identity.a", "en", json!("A")),
        row("module.kn-identity.a", "nl", json!("A-nl")),
        row("module.kn-identity.b", "en", json!("B")),
        row("module.kn-identity.b", "de_CH", json!("B-ch")),
        row("module.kn-identity.c", "en", json!({"one": "one C", "other": "C"})),
        row("module.kn-identity.c", "de", json!({"one": "ein C", "other": "C-de"})),
    ];
    let keys = set(&["module.kn-identity.a", "module.kn-identity.b", "module.kn-identity.c"]);
    let (locale, found) = messages(&rows, &keys, &tags(&["de-ch", "nl"]));
    assert_eq!(locale, "de-ch", "the first requested locale that matched any key");
    assert_eq!(
        found["module.kn-identity.a"], "A-nl",
        "a later requested locale before en"
    );
    assert_eq!(found["module.kn-identity.b"], "B-ch", "the exact tag, `_` read as `-`");
    assert_eq!(
        found["module.kn-identity.c"], "C-de",
        "the language of the tag, plural as other"
    );
    let (locale, found) = messages(&rows, &keys, &tags(&["fr"]));
    assert_eq!(locale, "en");
    assert_eq!(found["module.kn-identity.a"], "A");
    assert_eq!(found["module.kn-identity.c"], "C");
    let (locale, _) = messages(&rows, &keys, &tags(&["fr", "nl"]));
    assert_eq!(locale, "nl");

    assert_eq!(locales(None), Some(tags(&["en"])));
    assert_eq!(locales(Some("locales=")), Some(tags(&["en"])));
    assert_eq!(locales(Some("locales=de-ch,nl")), Some(tags(&["de-ch", "nl"])));
    for bad in [
        "locales=DE",
        "locales=de,de",
        "locales=de,,nl",
        "locales=a,b",
        "other=en",
        "locales=en&locales=nl",
        "locales=en-x,nl",
        "locales=aa,ab,ac,ad,ae,af,ag,ah,ai",
    ] {
        assert_eq!(locales(Some(bad)), None, "{bad}");
    }
    assert!(
        locales(Some("locales=aa,ab,ac,ad,ae,af,ag,ah")).is_some(),
        "eight locales are read"
    );
}

/// C7: only kn-identity's packaged keys and the label rows of the methods sent; no other key,
/// even when a row exists.
#[test]
fn only_packaged_and_label_keys_are_sent() {
    let methods = vec![json!({"name": "password"})];
    let keys = keys(
        [
            "module.kn-identity.sign-in.title".to_owned(),
            "module.kn-notify.subject".to_owned(),
            "nav.home".to_owned(),
        ],
        &methods,
    );
    assert_eq!(
        keys,
        set(&["label.auth-methods.password.label", "module.kn-identity.sign-in.title"])
    );
    let rows = vec![
        row("module.kn-identity.sign-in.title", "en", json!("Sign in")),
        row("label.auth-methods.password.label", "en", json!("Password")),
        row("label.auth-methods.sso.label", "en", json!("SSO")),
        row("nav.home", "en", json!("Home")),
        row("module.kn-notify.subject", "en", json!("Mail")),
    ];
    let (_, found) = messages(&rows, &keys, &tags(&["en"]));
    assert_eq!(
        found.keys().map(String::as_str).collect::<Vec<_>>(),
        ["label.auth-methods.password.label", "module.kn-identity.sign-in.title"]
    );
}

/// The answer is at most 256 KiB: messages that do not fit are left out, the rest is whole JSON.
#[test]
fn the_answer_is_capped() {
    let mut document = Map::new();
    document.insert("tenantId".into(), json!("00000000-0000-7000-8000-000000000001"));
    document.insert("seeded".into(), json!(true));
    let messages: BTreeMap<String, String> = (0..400)
        .map(|i| (format!("module.kn-identity.k{i:04}"), "x".repeat(1000)))
        .collect();
    let (answer, dropped) = answer(document.clone(), messages.clone(), MAX_ANSWER);
    let bytes = serde_json::to_vec(&answer).unwrap();
    assert!(bytes.len() <= MAX_ANSWER, "{} bytes", bytes.len());
    assert!(!dropped.is_empty());
    assert_eq!(answer["messages"].as_object().unwrap().len() + dropped.len(), 400);
    // Under the cap nothing is dropped.
    let few: BTreeMap<String, String> = messages.into_iter().take(10).collect();
    let (answer, dropped) = super::answer(document, few, MAX_ANSWER);
    assert!(dropped.is_empty());
    assert_eq!(answer["messages"].as_object().unwrap().len(), 10);
    // The cap counts JSON escapes.
    let mut small = Map::new();
    small.insert("a".into(), json!(1));
    let quoted: BTreeMap<String, String> = [("k".to_owned(), "\"".repeat(50))].into();
    let (answer, _) = super::answer(small, quoted, 80);
    assert!(serde_json::to_vec(&answer).unwrap().len() <= 80);
}

/// Kn-dev spec p9/08 R14, R18: `orgNode` is an optional UUID beside the list, each once.
#[test]
fn the_query_takes_an_optional_org_node() {
    let node = "019a3d6e-0000-7000-8000-000000000001";
    let (tags, found) = query_of(Some(&format!("locales=nl&orgNode={node}"))).unwrap();
    assert_eq!(tags, vec!["nl".to_owned()]);
    assert_eq!(found.map(|n| n.to_string()).as_deref(), Some(node));
    assert_eq!(
        query_of(Some(&format!("orgNode={node}"))).unwrap().0,
        vec!["en".to_owned()]
    );
    assert!(query_of(Some("orgNode=not-a-uuid")).is_none());
    assert!(query_of(Some(&format!("orgNode={node}&orgNode={node}"))).is_none());
    assert!(
        node_query(&format!("orgNode={node}"), "locales", true).is_none(),
        "locales required"
    );
    assert!(node_query("locales=en", "locales", true).is_some());
}
