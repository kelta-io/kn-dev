//! Portable paths (spec p2/20 → Proposed version 1 tree; annex §4).
//!
//! An item is `<type>/k~<key>.json`, or `<type>/k~<chunk>/…/k~<chunk>/item.json` when its encoded
//! key needs more than one 180-byte chunk. The key encoding keeps lower-case ASCII, digits, `_`
//! and `-` and writes every other UTF-8 byte as upper-case `%HH`, with no Unicode normalization.
//! Every chunk is prefixed, so no chunk is a Windows device alias, and a key is never hashed or
//! truncated. Two different keys never share a path, even after case folding.

use crate::TreeError;
use crate::digest;

/// The most ASCII bytes of one key chunk.
pub const CHUNK_BYTES: usize = 180;
/// The most key chunks of one item.
pub const MAX_CHUNKS: usize = 64;
/// The most bytes of one relative path.
pub const MAX_PATH_BYTES: usize = 8192;
/// The most bytes of a type or environment label.
pub const MAX_NAME_BYTES: usize = 63;

/// The manifest's path: an export carries it, a checkout never holds it (spec p2/37 R1).
pub const TREE_MANIFEST: &str = crate::tree::MANIFEST_PATH;
/// The directory of every environment overlay, with its `/`.
pub const ENVIRONMENTS_DIR: &str = "environments/";

const ITEM_LEAF: &str = "item.json";
const KEY_PREFIX: &str = "k~";
const ENVIRONMENTS: &str = "environments";
const SIDECARS: &str = "sidecars";

fn literal(byte: u8) -> bool {
    byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_' || byte == b'-'
}

fn device_alias(name: &str) -> bool {
    matches!(name, "con" | "prn" | "aux" | "nul")
        || ["com", "lpt"].iter().any(|device| {
            name.strip_prefix(device)
                .is_some_and(|rest| rest.len() == 1 && rest.as_bytes()[0].is_ascii_digit())
        })
}

/// Checks a type name: the registered lower-case grammar, at most 63 bytes, neither a device
/// alias nor a directory the format reserves.
pub fn check_type(kind: &str) -> Result<(), TreeError> {
    let bytes = kind.as_bytes();
    let grammar = bytes.first().is_some_and(u8::is_ascii_lowercase)
        && bytes
            .iter()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || *b == b'-');
    if !grammar || bytes.len() > MAX_NAME_BYTES {
        return Err(TreeError::Path("a type name is not portable"));
    }
    if device_alias(kind) || kind == ENVIRONMENTS || kind == SIDECARS {
        return Err(TreeError::Path("a type name is reserved"));
    }
    Ok(())
}

/// Checks an environment label: `^[a-z][a-z0-9-]{0,62}$`.
pub fn check_label(label: &str) -> Result<(), TreeError> {
    let bytes = label.as_bytes();
    let grammar = bytes.first().is_some_and(u8::is_ascii_lowercase)
        && bytes
            .iter()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || *b == b'-');
    if grammar && bytes.len() <= MAX_NAME_BYTES {
        Ok(())
    } else {
        Err(TreeError::Path("an environment label is not portable"))
    }
}

/// Checks a sidecar extension: `^[a-z0-9]{1,12}$`.
pub fn check_extension(extension: &str) -> Result<(), TreeError> {
    let bytes = extension.as_bytes();
    if (1..=12).contains(&bytes.len()) && bytes.iter().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit()) {
        Ok(())
    } else {
        Err(TreeError::Path("a sidecar extension is not portable"))
    }
}

/// `key`'s encoded tokens, whole in maximal chunks of at most [`CHUNK_BYTES`].
fn chunks(key: &str) -> Vec<String> {
    let mut chunks = vec![String::new()];
    for byte in key.as_bytes() {
        let token = if literal(*byte) {
            char::from(*byte).to_string()
        } else {
            format!("%{byte:02X}")
        };
        let full = chunks.last().is_some_and(|last| last.len() + token.len() > CHUNK_BYTES);
        if full {
            chunks.push(String::new());
        }
        if let Some(last) = chunks.last_mut() {
            last.push_str(&token);
        }
    }
    chunks
}

/// The path of item `(kind, key)`.
pub fn item(kind: &str, key: &str) -> Result<String, TreeError> {
    check_type(kind)?;
    if key.is_empty() {
        return Err(TreeError::Path("an item key is empty"));
    }
    let chunks = chunks(key);
    if chunks.len() > MAX_CHUNKS {
        return Err(TreeError::Path("an item key needs too many chunks"));
    }
    let path = match chunks.as_slice() {
        [only] => format!("{kind}/{KEY_PREFIX}{only}.json"),
        many => {
            let directories: Vec<String> = many.iter().map(|c| format!("{KEY_PREFIX}{c}")).collect();
            format!("{kind}/{}/{ITEM_LEAF}", directories.join("/"))
        }
    };
    if path.len() > MAX_PATH_BYTES {
        return Err(TreeError::Path("an item path is too long"));
    }
    Ok(path)
}

/// The `(type, key)` of item path `path`: the one spelling [`item`] writes, nothing else.
pub fn parse_item(path: &str) -> Result<(String, String), TreeError> {
    let refused = || TreeError::Path("not a canonical item path");
    let (kind, rest) = path.split_once('/').ok_or_else(refused)?;
    let encoded: String = match rest.strip_suffix(&format!("/{ITEM_LEAF}")) {
        Some(directories) => directories
            .split('/')
            .map(|c| c.strip_prefix(KEY_PREFIX).ok_or_else(refused))
            .collect::<Result<Vec<_>, _>>()?
            .concat(),
        None => rest
            .strip_prefix(KEY_PREFIX)
            .and_then(|r| r.strip_suffix(".json"))
            .ok_or_else(refused)?
            .to_owned(),
    };
    let key = decode(&encoded).ok_or_else(refused)?;
    if item(kind, &key)? == path {
        Ok((kind.to_owned(), key))
    } else {
        Err(refused())
    }
}

/// Decodes `encoded` once; `None` for a malformed escape or malformed UTF-8.
fn decode(encoded: &str) -> Option<String> {
    let bytes = encoded.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while let Some(byte) = bytes.get(i) {
        if *byte == b'%' {
            let digits = std::str::from_utf8(bytes.get(i + 1..i + 3)?).ok()?;
            out.push(u8::from_str_radix(digits, 16).ok()?);
            i += 3;
        } else {
            out.push(*byte);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

/// The overlay of environment `label`.
pub fn environment(label: &str) -> Result<String, TreeError> {
    check_label(label)?;
    Ok(format!("{ENVIRONMENTS}/e~{label}.json"))
}

/// The sidecar of the string at `pointer` of item `(kind, key)`.
pub fn sidecar(kind: &str, key: &str, pointer: &str, extension: &str) -> Result<String, TreeError> {
    check_extension(extension)?;
    Ok(format!(
        "{SIDECARS}/s~{}.{extension}",
        digest::sidecar(kind, key, pointer)?
    ))
}

/// The extension of sidecar path `path`.
pub fn sidecar_extension(path: &str) -> Option<&str> {
    let name = path.strip_prefix(SIDECARS)?.strip_prefix("/s~")?;
    name.rsplit_once('.').map(|(_, extension)| extension)
}

/// Whether a checkout path below the tree's directory is one a writer of the checkout owns (spec
/// p2/37 R2, p3/15 C5): an item file, a sidecar, or `overlay`, the selected environment's overlay.
/// Every other file, other environments' overlays included, belongs to the repository. `kn config
/// pull` and the git connector both decide with this one function.
pub fn managed(relative: &str, overlay: &str) -> bool {
    relative == overlay || parse_item(relative).is_ok() || sidecar_extension(relative).is_some()
}

/// Checks a relative path of a received file set: portable ASCII, at most [`MAX_PATH_BYTES`],
/// no empty, `.` or `..` component and no backslash.
pub fn check_relative(path: &str) -> Result<(), TreeError> {
    let portable = path
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'%' | b'~' | b'.' | b'/' | b'-'));
    if path.is_empty() || path.len() > MAX_PATH_BYTES || !portable {
        return Err(TreeError::Path("a file path is not portable"));
    }
    if path.split('/').any(|c| c.is_empty() || c == "." || c == "..") {
        return Err(TreeError::Path("a file path leaves the tree"));
    }
    Ok(())
}

#[cfg(test)]
mod tests;
