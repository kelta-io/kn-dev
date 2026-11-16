//! The framed hashes (spec p2/20 → canonical digest; annex §4): unsigned 64-bit big-endian
//! lengths and exact bytes under an ASCII domain, so no two inputs share a frame.

use std::fmt::Write as _;

use sha2::{Digest, Sha256};

use crate::TreeError;

const TREE_DOMAIN: &[u8] = b"kn-config-tree\0v1\0";
const SIDECAR_DOMAIN: &[u8] = b"kn-config-sidecar\0v1\0";

fn hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        let _ = write!(out, "{byte:02x}");
    }
    out
}

fn length(hash: &mut Sha256, n: usize) -> Result<(), TreeError> {
    let n = u64::try_from(n).map_err(|_| TreeError::Invalid("a length does not fit 64 bits"))?;
    hash.update(n.to_be_bytes());
    Ok(())
}

/// The lower-case hex digest of a file set: `(path, content)` pairs, which must already be in
/// ascending unsigned path-byte order with no duplicate.
pub fn file_set<'a>(files: impl ExactSizeIterator<Item = (&'a str, &'a [u8])>) -> Result<String, TreeError> {
    let mut hash = Sha256::new();
    hash.update(TREE_DOMAIN);
    length(&mut hash, files.len())?;
    let mut last: Option<&str> = None;
    for (path, content) in files {
        if last.is_some_and(|before| before.as_bytes() >= path.as_bytes()) {
            return Err(TreeError::Invalid("file paths are not strictly sorted"));
        }
        last = Some(path);
        length(&mut hash, path.len())?;
        hash.update(path.as_bytes());
        length(&mut hash, content.len())?;
        hash.update(content);
    }
    Ok(hex(&hash.finalize()))
}

/// The lower-case hex name hash of a sidecar: its `(type, key, pointer)`.
pub fn sidecar(kind: &str, key: &str, pointer: &str) -> Result<String, TreeError> {
    let mut hash = Sha256::new();
    hash.update(SIDECAR_DOMAIN);
    for field in [kind, key, pointer] {
        length(&mut hash, field.len())?;
        hash.update(field.as_bytes());
    }
    Ok(hex(&hash.finalize()))
}
