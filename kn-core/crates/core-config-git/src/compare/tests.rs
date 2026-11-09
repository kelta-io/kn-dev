#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::sync::Arc;
use std::time::Duration;

use super::*;
use crate::client::{Client, Limits, TreeEntry};
use crate::testing::{self, FakeFile, FakeGitHub, TestClock};

const OVERLAY: &str = "environments/e~default.json";
const TOKEN: &str = "ghp_compare";

fn files(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
    pairs.iter().map(|(p, t)| ((*p).to_owned(), (*t).to_owned())).collect()
}

fn fake_with(pairs: &[(&str, &str)]) -> (Arc<FakeGitHub>, Client, String) {
    let clock = TestClock::new();
    let fake = FakeGitHub::new(&url::Url::parse(testing::API_BASE).unwrap(), clock.clone());
    fake.add_repository("acme", "config", pairs);
    fake.add_token("acme", "config", TOKEN, true);
    let client = testing::client_for(fake.clone(), clock, ("acme", "config"), TOKEN, Duration::from_secs(180)).unwrap();
    let root = fake.branch("acme", "config", "main").unwrap().tree;
    (fake, client, root)
}

/// `git hash-object` vectors, and the fake's tree and commit ids against `git write-tree` and
/// `git hash-object -t commit` on the same content.
#[test]
fn blob_ids_are_gits() {
    assert_eq!(blob_id(b""), "e69de29bb2d1d6434b8b29ae775ad8c2e48c5391");
    assert_eq!(blob_id(b"hello\n"), "ce013625030ba8dba906f756967f9e9ca394464a");
    assert_eq!(blob_id(b"{}\n"), "0967ef424bce6791893e9a57bb952f80fd536e93");
    assert_eq!(
        blob_id("{\n  \"name\": \"café\"\n}\n".as_bytes()),
        "ee5896a62ee24902b19e011da9c7af6bdd0c4384"
    );
    assert_eq!(blob_id(b"no newline"), "20cbb4d89224e1ed724b7feaf5c4f4479e25212a");

    let fake = FakeGitHub::new(&url::Url::parse(testing::API_BASE).unwrap(), TestClock::new());
    let head = fake.add_repository("acme", "vectors", &[("a/b.json", "x\n"), ("c.txt", "y\n")]);
    assert_eq!(head.as_deref(), Some("0340155fd3b03d757b27dd93923253749925104c"));
    assert_eq!(
        fake.branch("acme", "vectors", "main").unwrap().tree,
        "4ce7ccfe6782132c8b16513a148f4598f5baeda2"
    );
}

#[test]
fn files_for_drops_the_manifest_and_other_overlays() {
    let export = files(&[
        ("config-tree.json", "{}"),
        ("collections/k~a.json", "{}"),
        (OVERLAY, "{}"),
        ("environments/e~prod.json", "{}"),
        ("sidecars/s~x.js", "1"),
    ]);
    let kept: Vec<String> = files_for(export, OVERLAY).into_keys().collect();
    assert_eq!(kept, ["collections/k~a.json", OVERLAY, "sidecars/s~x.js"]);
}

#[test]
fn written_removed_unchanged_follow_managed_paths() {
    let export = files(&[
        ("collections/k~same.json", "same\n"),
        ("collections/k~changed.json", "new\n"),
        ("collections/k~added.json", "added\n"),
        (OVERLAY, "{}\n"),
    ]);
    let head: BTreeMap<String, String> = [
        ("collections/k~same.json", blob_id(b"same\n")),
        ("collections/k~changed.json", blob_id(b"old\n")),
        ("collections/k~gone.json", blob_id(b"gone\n")),
        ("sidecars/s~gone.js", blob_id(b"1")),
        ("environments/e~prod.json", blob_id(b"{}\n")),
        ("README.md", blob_id(b"# readme\n")),
        ("collections/notes.txt", blob_id(b"notes\n")),
    ]
    .into_iter()
    .map(|(p, s)| (p.to_owned(), s))
    .collect();
    let changes = compare(&export, &head, OVERLAY);
    let written: Vec<&str> = changes.written.iter().map(|(p, _)| p.as_str()).collect();
    assert_eq!(
        written,
        ["collections/k~added.json", "collections/k~changed.json", OVERLAY]
    );
    assert_eq!(changes.written[1].1, "new\n");
    assert_eq!(changes.removed, ["collections/k~gone.json", "sidecars/s~gone.js"]);
    assert_eq!(changes.unchanged, 1);
    assert_eq!(
        changes.counts(),
        Counts {
            written: 3,
            removed: 2,
            unchanged: 1
        }
    );
    assert!(!changes.is_empty());
    let none = compare(&BTreeMap::new(), &BTreeMap::new(), OVERLAY);
    assert!(none.is_empty());
    // A file's text never reaches a `Debug` output.
    assert!(!format!("{changes:?}").contains("new\n"));
}

#[tokio::test(start_paused = true)]
async fn a_missing_path_is_empty() {
    let (_fake, client, root) = fake_with(&[("other/k.json", "1"), ("config/kept.txt", "2")]);
    assert!(listing(&client, &root, "missing", 100).await.unwrap().is_empty());
    assert!(listing(&client, &root, "config/tenant", 100).await.unwrap().is_empty());
}

#[tokio::test(start_paused = true)]
async fn a_path_part_that_is_a_file_is_unsupported() {
    let (_fake, client, root) = fake_with(&[("config", "a file"), ("deep/config", "a file")]);
    assert_eq!(
        listing(&client, &root, "config", 100).await,
        Err(Code::GitTreeUnsupported)
    );
    assert_eq!(
        listing(&client, &root, "deep/config/tenant", 100).await,
        Err(Code::GitTreeUnsupported)
    );
}

#[tokio::test(start_paused = true)]
async fn symlinks_and_submodules_are_unsupported() {
    for special in [
        FakeFile::Symlink("../elsewhere".to_owned()),
        FakeFile::Submodule("0123456789abcdef0123456789abcdef01234567".to_owned()),
    ] {
        let (fake, client, _) = fake_with(&[("config/collections/k~a.json", "{}\n"), ("outside.txt", "1")]);
        fake.commit_as_someone_else("acme", "config", "main", &[("config/sub/link", Some(special.clone()))]);
        let root = fake.branch("acme", "config", "main").unwrap().tree;
        assert_eq!(
            listing(&client, &root, "config", 100).await,
            Err(Code::GitTreeUnsupported)
        );
        assert_eq!(listing(&client, &root, ".", 100).await, Err(Code::GitTreeUnsupported));
        // One outside the path does not matter.
        fake.commit_as_someone_else(
            "acme",
            "config",
            "main",
            &[("config/sub/link", None), ("elsewhere/link", Some(special))],
        );
        let root = fake.branch("acme", "config", "main").unwrap().tree;
        assert_eq!(listing(&client, &root, "config", 100).await.unwrap().len(), 1);
    }
}

#[tokio::test(start_paused = true)]
async fn any_truncated_or_oversized_listing_fails() {
    let (fake, client, root) = fake_with(&[("config/a/k~1.json", "1"), ("config/a/k~2.json", "2"), ("x", "3")]);
    assert_eq!(listing(&client, &root, "config/a", 100).await.unwrap().len(), 2);

    // Truncated on the walk's first part, and on the recursive listing.
    fake.truncate_trees(true);
    assert_eq!(
        listing(&client, &root, "config/a", 100).await,
        Err(Code::GitTreeTooLarge)
    );
    assert_eq!(listing(&client, &root, ".", 100).await, Err(Code::GitTreeTooLarge));
    fake.truncate_trees(false);

    // More entries than allowed: the recursive root listing has 5 (two trees, three files).
    assert_eq!(listing(&client, &root, ".", 4).await, Err(Code::GitTreeTooLarge));
    assert_eq!(listing(&client, &root, ".", 5).await.unwrap().len(), 3);

    // Over the response cap.
    let clock = TestClock::new();
    let small = Client::new(
        fake.clone(),
        clock,
        client.destination().clone(),
        kn_config::Secret::new(TOKEN.to_owned()),
        Limits {
            call_timeout: Duration::from_secs(15),
            max_response_bytes: 64,
        },
        tokio::time::Instant::now() + Duration::from_secs(60),
    )
    .unwrap();
    assert_eq!(listing(&small, &root, ".", 100).await, Err(Code::GitTreeTooLarge));
    assert_eq!(listing(&small, &root, "config", 100).await, Err(Code::GitTreeTooLarge));
}

#[tokio::test(start_paused = true)]
async fn dot_path_entries_are_relative() {
    let (_fake, client, root) = fake_with(&[("collections/k~a.json", "a\n"), ("README.md", "r\n")]);
    let head = listing(&client, &root, ".", 100).await.unwrap();
    let paths: Vec<&str> = head.keys().map(String::as_str).collect();
    assert_eq!(paths, ["README.md", "collections/k~a.json"]);
    assert_eq!(head["collections/k~a.json"], blob_id(b"a\n"));

    let (_fake, client, root) = fake_with(&[("tenants/dev/collections/k~a.json", "a\n")]);
    let head = listing(&client, &root, "tenants/dev", 100).await.unwrap();
    assert_eq!(head.keys().collect::<Vec<_>>(), ["collections/k~a.json"]);
}

#[test]
fn listings_with_unsafe_paths_are_unexpected() {
    let entry = |path: &str| TreeEntry {
        path: path.to_owned(),
        mode: Mode::File,
        sha: blob_id(b""),
    };
    for bad in ["", "a//b", "./a", "a/../b", "/a"] {
        let listing = Listing {
            truncated: false,
            entries: vec![entry(bad)],
        };
        assert_eq!(head_files(&listing, 10), Err(Code::UnexpectedAnswer), "{bad}");
    }
    let duplicate = Listing {
        truncated: false,
        entries: vec![entry("a"), entry("a")],
    };
    assert_eq!(head_files(&duplicate, 10), Err(Code::UnexpectedAnswer));
}
