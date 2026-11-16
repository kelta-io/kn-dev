//! The frame document of one component of an isolated version (kn-dev spec p4/14 C5, Annex A):
//! a fixed template core owns, with no value but the file paths, their SRI digests and the
//! component key, each checked against its grammar before it is written, so none needs escaping.
//! kn-protocol's `schemas/ui/isolated-frame-vectors.json` fixes the bytes (its
//! `scripts/isolated-frame.mjs` is the reference generator).
//!
//! The document holds one inline import map whose `integrity` member pins every file (RFC 8785
//! canonical JSON) and one module script of the expose's entry with its `integrity` attribute. It
//! has no other inline script, no event handler, no `base`, no `meta` refresh and nothing a module
//! wrote. Core answers it with `Kn-Script-Hashes: '<sha256 of the import map>'`, which the edge
//! puts in the `isolated-ui` profile's `{scriptHashes}`.

use base64::Engine as _;
use serde_json::Value;
use sha2::{Digest as _, Sha256};

/// One frame document.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Frame {
    /// The document's bytes (UTF-8, `\n` line breaks, one final `\n`).
    pub document: String,
    /// The inline import map's text.
    pub import_map: String,
    /// The `Kn-Script-Hashes` value: `'sha256-<base64>'`, quotes included.
    pub script_hashes: String,
    /// Lowercase hex SHA-256 of the document: its strong `ETag`.
    pub sha256: String,
}

/// Why a version's frame cannot be written: some value is off its grammar.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error("the frame document of {0} cannot be written: a value is off its grammar")]
pub struct OffGrammar(pub String);

/// The tenant slug grammar.
pub fn slug_ok(slug: &str) -> bool {
    let bytes = slug.as_bytes();
    (3..=63).contains(&bytes.len())
        && bytes[0].is_ascii_lowercase()
        && matches!(bytes[bytes.len() - 1], b'a'..=b'z' | b'0'..=b'9')
        && bytes
            .iter()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || *b == b'-')
}

/// The component key grammar (spec p2/09), at most 100 characters, under `<module_id>.`.
pub fn key_ok(key: &str, module_id: &str) -> bool {
    let segment_ok = |segment: &str| {
        let bytes = segment.as_bytes();
        !bytes.is_empty()
            && bytes[0].is_ascii_lowercase()
            && bytes
                .iter()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || *b == b'-')
    };
    key.len() <= 100
        && key.split('.').count() >= 2
        && key.split('.').all(segment_ok)
        && key.strip_prefix(module_id).is_some_and(|rest| rest.starts_with('.'))
}

/// Annex A's `{asset}`: `assets/` and one or more `/`-separated segments of spec p4/01 C6's
/// grammar (`[A-Za-z0-9._-]+`, never `.` or `..`), ending in `.js`.
pub fn asset_ok(path: &str) -> bool {
    let Some(rest) = path.strip_prefix("assets/") else {
        return false;
    };
    path.ends_with(".js")
        && rest.split('/').all(|segment| {
            !segment.is_empty()
                && segment != "."
                && segment != ".."
                && segment
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
        })
}

/// `sha256-` and 43 base64 characters and `=`.
pub fn sri_ok(sri: &str) -> bool {
    sri.strip_prefix("sha256-").is_some_and(|rest| {
        rest.len() == 44
            && rest.ends_with('=')
            && rest[..43]
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'/'))
    })
}

/// `/{slug}/module-ui/{module_id}/{ui_sha256}/`.
pub fn base(slug: &str, module_id: &str, ui_sha256: &str) -> Option<String> {
    (slug_ok(slug) && crate::ui_files::module_id_ok(module_id) && crate::ui_files::digest_ok(ui_sha256))
        .then(|| format!("/{slug}/module-ui/{module_id}/{ui_sha256}/"))
}

fn hex(bytes: &[u8]) -> String {
    crate::hex(bytes)
}

/// The frame document of block `key` of the stored UI manifest `manifest`, for the install of
/// `module_id` with UI digest `ui_sha256` in tenant `slug` (Annex A).
pub fn document(
    slug: &str,
    module_id: &str,
    ui_sha256: &str,
    key: &str,
    manifest: &Value,
) -> Result<Frame, OffGrammar> {
    let off = || OffGrammar(key.to_owned());
    let base = base(slug, module_id, ui_sha256).ok_or_else(off)?;
    if !key_ok(key, module_id) {
        return Err(off());
    }
    let expose = manifest.pointer(&format!("/exposes/{}", key.replace('~', "~0").replace('/', "~1")));
    let expose = expose
        .filter(|e| e.get("kind").and_then(Value::as_str) == Some("block"))
        .ok_or_else(off)?;
    let empty = serde_json::Map::new();
    let files = manifest.get("files").and_then(Value::as_object).unwrap_or(&empty);
    // RFC 8785 sorts members by their UTF-16 code units; every path is ASCII, so byte order.
    let mut paths: Vec<&String> = files.keys().collect();
    paths.sort_by(|a, b| a.as_bytes().cmp(b.as_bytes()));
    let mut members = Vec::with_capacity(paths.len());
    for path in paths {
        let sri = files.get(path.as_str()).and_then(Value::as_str).unwrap_or_default();
        if !asset_ok(path) || !sri_ok(sri) {
            return Err(off());
        }
        members.push(format!("\"{base}{path}\":\"{sri}\""));
    }
    let entry = expose.get("file").and_then(Value::as_str).unwrap_or_default();
    let entry_sri = files.get(entry).and_then(Value::as_str).ok_or_else(off)?;
    let import_map = format!("{{\"integrity\":{{{}}}}}", members.join(","));
    let script_hashes = format!(
        "'sha256-{}'",
        base64::engine::general_purpose::STANDARD.encode(Sha256::digest(import_map.as_bytes()))
    );
    let document = [
        "<!doctype html>".to_owned(),
        "<html lang=\"en\">".to_owned(),
        "<head>".to_owned(),
        "<meta charset=\"utf-8\">".to_owned(),
        "<meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">".to_owned(),
        "<meta name=\"color-scheme\" content=\"light dark\">".to_owned(),
        format!("<meta name=\"kn-module-component\" content=\"{key}\">"),
        format!("<script type=\"importmap\">{import_map}</script>"),
        format!("<script type=\"module\" src=\"{base}{entry}\" integrity=\"{entry_sri}\"></script>"),
        "</head>".to_owned(),
        "<body><div id=\"kn-module-root\"></div></body>".to_owned(),
        "</html>".to_owned(),
        String::new(),
    ]
    .join("\n");
    let sha256 = hex(&Sha256::digest(document.as_bytes()));
    Ok(Frame {
        document,
        import_map,
        script_hashes,
        sha256,
    })
}

/// The frame's file name under the version's path: `frames/<key>.html` (a key needs no
/// percent-encoding: its grammar is `[a-z0-9.-]`).
pub fn file_name(key: &str) -> String {
    format!("frames/{key}.html")
}

#[cfg(test)]
mod tests {
    use super::*;

    const VECTORS: &str = include_str!("../../../../schemas/ui/isolated-frame-vectors.json");

    fn vectors() -> Vec<Value> {
        let document: Value = serde_json::from_str(VECTORS).unwrap();
        document["vectors"].as_array().unwrap().clone()
    }

    /// C5: byte for byte kn-protocol's vectors: the document, its path, the import map, the
    /// script hash and the ETag.
    #[test]
    fn document_is_the_template() {
        let all = vectors();
        assert!(all.len() >= 3);
        for vector in all {
            let manifest: Value = serde_json::from_str(vector["manifestText"].as_str().unwrap()).unwrap();
            let (slug, module, sha) = (
                vector["slug"].as_str().unwrap(),
                vector["moduleId"].as_str().unwrap(),
                vector["uiSha256"].as_str().unwrap(),
            );
            assert_eq!(
                hex(&Sha256::digest(vector["manifestText"].as_str().unwrap().as_bytes())),
                sha
            );
            for frame in vector["frames"].as_array().unwrap() {
                let key = frame["key"].as_str().unwrap();
                let written = document(slug, module, sha, key, &manifest).unwrap();
                assert_eq!(written.document, frame["document"].as_str().unwrap(), "{key}");
                assert_eq!(written.import_map, frame["importMap"].as_str().unwrap());
                assert_eq!(written.script_hashes, frame["scriptHashes"].as_str().unwrap());
                assert_eq!(format!("\"{}\"", written.sha256), frame["etag"].as_str().unwrap());
                assert_eq!(
                    format!("{}{}", base(slug, module, sha).unwrap(), file_name(key)),
                    frame["path"].as_str().unwrap()
                );
            }
        }
    }

    /// Every listed file is pinned in the import map under its full path, and the entry carries its
    /// own `integrity`.
    #[test]
    fn import_map_pins_every_asset() {
        for vector in vectors() {
            let manifest: Value = serde_json::from_str(vector["manifestText"].as_str().unwrap()).unwrap();
            let base = base(
                vector["slug"].as_str().unwrap(),
                vector["moduleId"].as_str().unwrap(),
                vector["uiSha256"].as_str().unwrap(),
            )
            .unwrap();
            for frame in vector["frames"].as_array().unwrap() {
                let key = frame["key"].as_str().unwrap();
                let written = document(
                    vector["slug"].as_str().unwrap(),
                    vector["moduleId"].as_str().unwrap(),
                    vector["uiSha256"].as_str().unwrap(),
                    key,
                    &manifest,
                )
                .unwrap();
                let map: Value = serde_json::from_str(&written.import_map).unwrap();
                let integrity = map["integrity"].as_object().unwrap();
                let files = manifest["files"].as_object().unwrap();
                assert_eq!(integrity.len(), files.len());
                for (path, sri) in files {
                    assert_eq!(integrity[&format!("{base}{path}")], *sri);
                }
                let entry = manifest["exposes"][key]["file"].as_str().unwrap();
                assert!(written.document.contains(&format!(
                    "src=\"{base}{entry}\" integrity=\"{}\"",
                    files[entry].as_str().unwrap()
                )));
            }
        }
    }

    /// `Kn-Script-Hashes` is the SHA-256 of exactly the import map text the document holds.
    #[test]
    fn script_hash_header_matches_the_import_map() {
        let vector = &vectors()[0];
        let manifest: Value = serde_json::from_str(vector["manifestText"].as_str().unwrap()).unwrap();
        let key = vector["frames"][0]["key"].as_str().unwrap();
        let written = document(
            vector["slug"].as_str().unwrap(),
            vector["moduleId"].as_str().unwrap(),
            vector["uiSha256"].as_str().unwrap(),
            key,
            &manifest,
        )
        .unwrap();
        let inline = written
            .document
            .split("<script type=\"importmap\">")
            .nth(1)
            .and_then(|rest| rest.split("</script>").next())
            .unwrap();
        assert_eq!(inline, written.import_map);
        let expected = format!(
            "'sha256-{}'",
            base64::engine::general_purpose::STANDARD.encode(Sha256::digest(inline.as_bytes()))
        );
        assert_eq!(written.script_hashes, expected);
        assert_eq!(written.document.matches("<script").count(), 2);
    }

    /// Nothing a module wrote reaches the document: a manifest member that is not a path, a
    /// digest or the key is never written, and a value off its grammar refuses the frame.
    #[test]
    fn no_module_text_in_the_document() {
        let sri = format!("sha256-{}=", "A".repeat(43));
        let manifest = serde_json::json!({
            "name": "<script>alert(1)</script>",
            "version": "1.0.0\"><img onerror=x>",
            "exposes": {"acc-x.chart": {"kind": "block", "file": "assets/a.js", "export": "</script><script>x()", "imports": []}},
            "files": {"assets/a.js": sri},
        });
        let sha = "a".repeat(64);
        let written = document("acme", "acc-x", &sha, "acc-x.chart", &manifest).unwrap();
        for text in ["alert", "onerror", "img", "x()", "Chart"] {
            assert!(!written.document.contains(text), "{text}");
        }
        assert!(!written.document.contains("<base") && !written.document.contains("http-equiv"));
        // Off-grammar values refuse the frame.
        let off = |manifest: Value| document("acme", "acc-x", &sha, "acc-x.chart", &manifest).is_err();
        assert!(off(
            serde_json::json!({"exposes": {"acc-x.chart": {"kind": "block", "file": "assets/a.js"}},
            "files": {"assets/a.js": "sha256-\"><script>"}})
        ));
        assert!(off(
            serde_json::json!({"exposes": {"acc-x.chart": {"kind": "block", "file": "assets/a.js"}},
            "files": {"assets/a.js": sri, "assets/../x.js": sri}})
        ));
        assert!(off(
            serde_json::json!({"exposes": {"acc-x.chart": {"kind": "block", "file": "assets/b.js"}},
            "files": {"assets/a.js": sri}})
        ));
        assert!(off(
            serde_json::json!({"exposes": {"acc-x.chart": {"kind": "action", "file": "assets/a.js"}},
            "files": {"assets/a.js": sri}})
        ));
        assert!(document("Acme", "acc-x", &sha, "acc-x.chart", &manifest).is_err());
        assert!(document("acme", "acc-x", &sha, "acc-y.chart", &manifest).is_err());
        assert!(document("acme", "acc-x", "zz", "acc-x.chart", &manifest).is_err());
    }
}
