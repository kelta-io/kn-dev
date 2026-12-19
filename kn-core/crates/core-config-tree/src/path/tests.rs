#![allow(clippy::unwrap_used)]

use serde_json::Value;

use super::*;

fn vectors() -> Value {
    serde_json::from_str(include_str!("../../../../schemas/config/20-export-codec-vectors.json")).unwrap()
}

/// The published paths, in both directions.
#[test]
fn published_paths() {
    let vectors = vectors();
    for case in vectors["paths"].as_array().unwrap() {
        let (kind, key) = (case["type"].as_str().unwrap(), case["key"].as_str().unwrap());
        let expected = case["path"].as_str().unwrap();
        assert_eq!(item(kind, key).unwrap(), expected);
        let old = case["legacyPath"].as_str().unwrap_or(expected);
        assert_eq!(legacy_item(kind, key).unwrap(), old);
        assert_eq!(parse_item(old).unwrap(), (kind.to_owned(), key.to_owned()));
        assert_eq!(parse_item(expected).unwrap(), (kind.to_owned(), key.to_owned()));
    }
}

#[test]
fn readable_paths_and_legacy_paths_round_trip() {
    for (key, expected) in [
        ("agreements.company", "k~agreements.company.json"),
        ("ARRAY", "k~ARRAY~1f.json"),
        ("acceptedAt", "k~acceptedAt~100.json"),
        ("a:B", "k~a%3AB~2.json"),
        ("%2E", "k~%252E~1.json"),
        ("..", "k~...json"),
        ("con", "k~con.json"),
    ] {
        let expected = format!("fields/{expected}");
        assert_eq!(item("fields", key).unwrap(), expected);
        let id = ("fields".to_owned(), key.to_owned());
        assert_eq!(parse_item(&expected).unwrap(), id);
        assert_eq!(parse_item(&legacy_item("fields", key).unwrap()).unwrap(), id);
    }
    for invalid in [
        "fields/k~ARRAY.json",
        "fields/k~ARRAY~1e.json",
        "fields/k~array~1f.json",
    ] {
        assert!(parse_item(invalid).is_err());
    }
}

/// Every chunk is prefixed, so a device name in a later chunk is no alias, and a maximal
/// chunk never splits an escape.
#[test]
fn later_chunks_keep_their_prefix_and_escapes_stay_whole() {
    let key = format!("{}con", "a".repeat(CHUNK_BYTES));
    assert!(item("profiles", &key).unwrap().ends_with("/k~con/item.json"));
    let split = format!("{}A", "a".repeat(CHUNK_BYTES - 2));
    let path = item("profiles", &split).unwrap();
    assert!(path.ends_with("/k~%41/item.json"), "{path}");
    assert_eq!(parse_item(&path).unwrap().1, split);
}

/// 255 four-byte scalars: the published recipe's exact byte counts, reversible, no hash.
#[test]
fn the_longest_profile_key_is_reversible() {
    let key = "😀".repeat(255);
    let path = item("profiles", &key).unwrap();
    assert_eq!(path.len(), 3129);
    assert_eq!(path.matches("k~").count(), 17);
    assert_eq!(parse_item(&path).unwrap().1, key);
}

/// Keys that differ only by case, composition or a double escape keep distinct paths.
#[test]
fn no_collisions() {
    let keys = [
        "a", "A", "ab", "Ab", "aB", "AB", "é", "e\u{301}", "%41", "%2541", "a.b", "a%2Eb",
    ];
    let paths: std::collections::BTreeSet<String> = keys
        .iter()
        .map(|k| item("t", k).unwrap().to_ascii_lowercase())
        .collect();
    assert_eq!(paths.len(), keys.len());
}

#[test]
fn noncanonical_spellings_are_refused() {
    let long = "a".repeat(CHUNK_BYTES);
    for path in [
        "profiles/k~%61.json",    // an escaped literal
        "profiles/k~%4a.json",    // a lower-case escape
        "profiles/k~%4.json",     // a split escape
        "profiles/k~%FF.json",    // malformed UTF-8
        "profiles/abc.json",      // no prefix
        "profiles/k~a/item.json", // one chunk spelled as many
        "con/k~a.json",           // a device alias
        "sidecars/k~a.json",      // a reserved directory
    ] {
        assert!(parse_item(path).is_err(), "{path}");
    }
    assert!(
        parse_item(&format!("profiles/k~{long}/con/item.json")).is_err(),
        "unprefixed later chunk"
    );
    assert!(
        parse_item(&format!("profiles/k~{}/k~b/item.json", &long[1..])).is_err(),
        "a short early chunk"
    );
}

#[test]
fn bounds() {
    assert!(item("t", &"😀".repeat(64 * 15 + 1)).is_err(), "more than 64 chunks");
    assert!(item("t", "").is_err());
    assert!(check_label("a").is_ok());
    assert!(check_label(&"a".repeat(63)).is_ok());
    for label in ["", "A", "1a", "a\n", "../x", &"a".repeat(64)] {
        assert!(check_label(label).is_err(), "{label:?}");
    }
    assert!(check_extension("html").is_ok());
    for extension in ["", "HTML", "a.b", "abcdefghijklm"] {
        assert!(check_extension(extension).is_err(), "{extension:?}");
    }
    for path in ["", "/a", "a/../b", "a/./b", "a//b", "a\\b", "a b", "é"] {
        assert!(check_relative(path).is_err(), "{path:?}");
    }
}

#[test]
fn sidecar_names_follow_the_published_hash() {
    let vectors: Value =
        serde_json::from_str(include_str!("../../../../schemas/config/20-sidecar-hash-vectors.json")).unwrap();
    for case in vectors["vectors"].as_array().unwrap() {
        let (kind, key, pointer) = (
            case["type"].as_str().unwrap(),
            case["key"].as_str().unwrap(),
            case["pointer"].as_str().unwrap(),
        );
        let expected = format!("sidecars/s~{}.txt", case["sha256"].as_str().unwrap());
        assert_eq!(sidecar(kind, key, pointer, "txt").unwrap(), expected);
        assert_eq!(sidecar_extension(&expected), Some("txt"));
    }
}

#[test]
fn file_set_digest_follows_the_published_frames() {
    let vectors = vectors();
    for case in vectors["digestFraming"]["vectors"].as_array().unwrap() {
        let files: Vec<(&str, &str)> = case["files"]
            .as_array()
            .unwrap()
            .iter()
            .map(|f| (f["path"].as_str().unwrap(), f["content"].as_str().unwrap()))
            .collect();
        let digest = crate::digest::file_set(files.iter().map(|(p, c)| (*p, c.as_bytes()))).unwrap();
        assert_eq!(digest, case["sha256"].as_str().unwrap(), "{}", case["name"]);
    }
    let unsorted = [("b", b"".as_slice()), ("a", b"".as_slice())];
    assert!(crate::digest::file_set(unsorted.into_iter()).is_err());
    let duplicate = [("a", b"".as_slice()), ("a", b"".as_slice())];
    assert!(crate::digest::file_set(duplicate.into_iter()).is_err());
}

/// `kn config pull`'s vectors (its test `pull_owns_items_sidecars_and_one_overlay`), plus a sidecar
/// and the manifest: the git connector and `pull` own the same paths.
#[test]
fn managed_matches_pull() {
    let overlay = "environments/e~default.json";
    assert!(managed("collections/k~accounts.json", overlay));
    assert!(managed(overlay, overlay));
    assert!(!managed("environments/e~other.json", overlay));
    assert!(!managed("README.md", overlay));
    assert!(!managed("collections/notes.txt", overlay));
    let side = sidecar("flows", "a", "/definition/script", "js").unwrap();
    assert!(managed(&side, overlay));
    assert!(!managed(TREE_MANIFEST, overlay));
    assert!(environment("default").unwrap().starts_with(ENVIRONMENTS_DIR));
}
