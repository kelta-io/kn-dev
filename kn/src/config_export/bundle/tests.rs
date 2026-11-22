#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use sha2::{Digest as _, Sha256};

use super::*;

const VECTORS: &str = include_str!("36-bundle-vectors.json");

fn file(path: &str, content: &str) -> TreeFile {
    TreeFile {
        path: path.to_owned(),
        content: content.to_owned(),
    }
}

fn manifest() -> Value {
    json!({"formatVersion": 1, "name": "crm", "version": "1.0.0", "title": "CRM", "requires": {}})
}

fn archive(files: &[TreeFile]) -> Vec<u8> {
    gzip(&tar(files)).unwrap()
}

fn sealed() -> Vec<TreeFile> {
    vec![
        file("bundle.json", &manifest_file(&manifest()).unwrap()),
        file("tree/config-tree.json", "{}"),
        file("tree/collections/k~accounts.json", "{}"),
    ]
}

/// kn-protocol's vectors fix the uncompressed tar a pack writes.
#[test]
fn tars_match_the_vectors() {
    let vectors: Value = serde_json::from_str(VECTORS).unwrap();
    for vector in vectors["tars"].as_array().unwrap() {
        let files: Vec<TreeFile> = vector["files"]
            .as_array()
            .unwrap()
            .iter()
            .map(|f| file(f["path"].as_str().unwrap(), f["content"].as_str().unwrap()))
            .collect();
        let bytes = tar(&files);
        assert_eq!(
            bytes.len() as u64,
            vector["bytes"].as_u64().unwrap(),
            "{}",
            vector["name"]
        );
        let hash: String = Sha256::digest(&bytes).iter().map(|b| format!("{b:02x}")).collect();
        assert_eq!(hash, vector["sha256"].as_str().unwrap(), "{}", vector["name"]);
    }
    let manifest_vector = &vectors["tars"][0]["files"][1];
    assert_eq!(
        manifest_file(&manifest()).unwrap(),
        manifest_vector["content"].as_str().unwrap()
    );
}

#[test]
fn a_pack_is_deterministic_and_reads_back() {
    assert_eq!(archive(&sealed()), archive(&sealed()));
    let mut files = sealed();
    files.push(file("tree/environments/e~default.json", "{}"));
    files.push(file("tree/environments/e~other.json", "{}"));
    files.push(file(
        "seed/accounts/k~acme.json",
        r#"{"key": "acme", "attributes": {"name": "Acme"}}"#,
    ));
    let read = unpack(&archive(&files), "environments/e~default.json", false).unwrap();
    let paths: Vec<&str> = read.files.iter().map(|f| f.path.as_str()).collect();
    assert_eq!(
        paths,
        [
            "collections/k~accounts.json",
            "config-tree.json",
            "environments/e~default.json"
        ]
    );
    assert_eq!(read.bundle["manifest"], manifest());
    assert_eq!(read.bundle["seed"][0]["collection"], "accounts");
    let unseeded = unpack(&archive(&files), "environments/e~default.json", true).unwrap();
    assert_eq!(unseeded.bundle["seed"], json!([]));
}

fn with_kind(mut block: [u8; BLOCK], kind: u8) -> [u8; BLOCK] {
    block[156] = kind;
    put(&mut block, 148, b"        ");
    let sum: u32 = block.iter().map(|b| u32::from(*b)).sum();
    put(&mut block, 148, format!("{sum:06o}\0 ").as_bytes());
    block
}

#[test]
fn rejects_links_and_traversal() {
    let mut link = with_kind(header("tree/collections/k~a.json", 0, b'0'), b'2').to_vec();
    link.resize(link.len() + 2 * BLOCK, 0);
    let refused = unpack(&gzip(&link).unwrap(), "environments/e~default.json", false);
    assert!(matches!(refused, Err(ConfigFailure::Local(d)) if d.contains("not a regular file")));
    for path in [
        "tree/../etc/passwd",
        "/etc/passwd",
        "other/file.json",
        "seed/accounts/../x.json",
    ] {
        let mut files = sealed();
        files.push(file(path, "{}"));
        assert!(
            unpack(&archive(&files), "environments/e~default.json", false).is_err(),
            "{path}"
        );
    }
    let mut twice = sealed();
    twice.push(file("tree/config-tree.json", "{}"));
    assert!(unpack(&archive(&twice), "environments/e~default.json", false).is_err());
}

/// A path no ustar name and prefix holds (an escaped key grows threefold) goes in a pax `path`
/// record and reads back whole; a pax header with another record, a global one, or one with no
/// entry after it is refused.
#[test]
fn a_long_path_goes_in_a_pax_header() {
    let long = format!("tree/profiles/k~{}ong.json", "%4C".repeat(40));
    let seed = format!("seed/accounts/k~{}.json", "a".repeat(179));
    let mut files = sealed();
    files.push(file(&long, r#"{"name": "x"}"#));
    files.push(file(
        &seed,
        &format!(r#"{{"key": "{}", "attributes": {{}}}}"#, "a".repeat(179)),
    ));
    let read = unpack(&archive(&files), "environments/e~default.json", false).unwrap();
    let paths: Vec<&str> = read.files.iter().map(|f| f.path.as_str()).collect();
    assert_eq!(
        paths,
        [
            "collections/k~accounts.json",
            "config-tree.json",
            &long["tree/".len()..]
        ]
    );
    assert_eq!(read.bundle["seed"][0]["key"], json!("a".repeat(179)));

    let bytes = tar(&files);
    let at = (0..bytes.len())
        .step_by(BLOCK)
        .find(|at| bytes[at + 156] == b'x')
        .unwrap();
    let swapped = |from: &str, to: &str| {
        let mut out = bytes.clone();
        let record = String::from_utf8(bytes[at + BLOCK..at + 2 * BLOCK].to_vec()).unwrap();
        let record = record.trim_end_matches('\0').replace(from, to);
        out[at + BLOCK..at + BLOCK + record.len()].copy_from_slice(record.as_bytes());
        out
    };
    let other = unpack(
        &gzip(&swapped(" path=", " size=")).unwrap(),
        "environments/e~default.json",
        false,
    );
    assert!(matches!(other, Err(ConfigFailure::Local(d)) if d.contains("pax")));
    let mut global = bytes.clone();
    let block: [u8; BLOCK] = bytes[at..at + BLOCK].try_into().unwrap();
    global[at..at + BLOCK].copy_from_slice(&with_kind(block, b'g'));
    let refused = unpack(&gzip(&global).unwrap(), "environments/e~default.json", false);
    assert!(matches!(refused, Err(ConfigFailure::Local(d)) if d.contains("not a regular file")));
    let mut dangling = bytes[at..at + 2 * BLOCK].to_vec();
    dangling.resize(dangling.len() + 2 * BLOCK, 0);
    let refused = unpack(&gzip(&dangling).unwrap(), "environments/e~default.json", false);
    assert!(matches!(refused, Err(ConfigFailure::Local(d)) if d.contains("not a ustar")));
}

#[test]
fn stops_a_gzip_bomb_early() {
    let zeros = vec![0_u8; usize::try_from(MAX_UNPACKED_BYTES).unwrap() + 4096];
    let bomb = gzip(&zeros).unwrap();
    assert!(bomb.len() < 1_000_000);
    let refused = unpack(&bomb, "environments/e~default.json", false);
    assert!(matches!(refused, Err(ConfigFailure::Local(d)) if d.contains("size limit")));
}

#[test]
fn manifest_is_closed() {
    let mut extra = manifest();
    extra["extra"] = json!(1);
    assert!(check_manifest(&extra).is_err());
    let mut name = manifest();
    name["name"] = json!("CRM");
    assert!(check_manifest(&name).is_err());
    assert!(check_manifest(&manifest()).is_ok());
    let mut files = sealed();
    files[0] = file("bundle.json", &manifest_file(&extra).unwrap());
    assert!(unpack(&archive(&files), "environments/e~default.json", false).is_err());
}

#[test]
fn a_bundle_tree_must_be_sealed() {
    let files: Vec<TreeFile> = sealed()
        .into_iter()
        .filter(|f| f.path != "tree/config-tree.json")
        .collect();
    assert!(unpack(&archive(&files), "environments/e~default.json", false).is_err());
}
