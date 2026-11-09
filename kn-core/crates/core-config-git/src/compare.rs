//! What a push or a drift run compares (spec p3/15 C5): the export's files against the base head's
//! listing under the tree's path, by git's blob ids, under `kn config pull`'s managed paths
//! ([`core_config_tree::path::managed`]). No file content is downloaded.

use std::collections::BTreeMap;

use aws_lc_rs::digest;
use core_config_tree::path;
use serde::Serialize;

use crate::Code;
use crate::client::{Client, Listing, Mode};

/// Git's object id of `kind` with `content`: SHA-1 over `<kind> <length>\0<content>`, in hex.
pub(crate) fn object_id(kind: &str, content: &[u8]) -> String {
    let mut context = digest::Context::new(&digest::SHA1_FOR_LEGACY_USE_ONLY);
    context.update(format!("{kind} {}\0", content.len()).as_bytes());
    context.update(content);
    hex(context.finish().as_ref())
}

pub(crate) fn hex(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        out.push(char::from(DIGITS[usize::from(byte >> 4)]));
        out.push(char::from(DIGITS[usize::from(byte & 0x0f)]));
    }
    out
}

/// Git's blob id of a file with `bytes`, as `git hash-object` prints it.
pub fn blob_id(bytes: &[u8]) -> String {
    object_id("blob", bytes)
}

/// The export files a checkout holds (spec p2/37 R1, R2): every file but `config-tree.json` and
/// the overlays of environments other than `overlay`.
pub fn files_for(export: BTreeMap<String, String>, overlay: &str) -> BTreeMap<String, String> {
    export
        .into_iter()
        .filter(|(relative, _)| {
            relative != path::TREE_MANIFEST && (!relative.starts_with(path::ENVIRONMENTS_DIR) || relative == overlay)
        })
        .collect()
}

/// What a save would change.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Counts {
    /// Files the head lacks or holds with another blob id.
    pub written: usize,
    /// Managed paths the head has and the export lacks.
    pub removed: usize,
    /// Files the head holds as they are.
    pub unchanged: usize,
}

/// The comparison's result, relative to the tree's path.
#[derive(Clone, PartialEq, Eq)]
pub struct Changes {
    /// Each written file and its exact text.
    pub written: Vec<(String, String)>,
    /// Each removed file.
    pub removed: Vec<String>,
    /// How many files are unchanged.
    pub unchanged: usize,
}

impl std::fmt::Debug for Changes {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Changes")
            .field("counts", &self.counts())
            .finish_non_exhaustive()
    }
}

impl Changes {
    /// The counts.
    pub fn counts(&self) -> Counts {
        Counts {
            written: self.written.len(),
            removed: self.removed.len(),
            unchanged: self.unchanged,
        }
    }

    /// Nothing to write or remove.
    pub fn is_empty(&self) -> bool {
        self.written.is_empty() && self.removed.is_empty()
    }
}

/// Compares `files` (after [`files_for`]) with `head` (path to blob id, from [`listing`]): a file
/// is written when the head lacks it or its blob id differs, removed when the head has a managed
/// path the export lacks, else unchanged.
pub fn compare(files: &BTreeMap<String, String>, head: &BTreeMap<String, String>, overlay: &str) -> Changes {
    let mut changes = Changes {
        written: Vec::new(),
        removed: Vec::new(),
        unchanged: 0,
    };
    for (relative, text) in files {
        if head.get(relative).is_some_and(|sha| *sha == blob_id(text.as_bytes())) {
            changes.unchanged += 1;
        } else {
            changes.written.push((relative.clone(), text.clone()));
        }
    }
    for relative in head.keys() {
        if path::managed(relative, overlay) && !files.contains_key(relative) {
            changes.removed.push(relative.clone());
        }
    }
    changes
}

/// Refuses a listing that is cut short or too long.
fn bounded(listing: &Listing, max_entries: usize) -> Result<(), Code> {
    if listing.truncated || listing.entries.len() > max_entries {
        Err(Code::GitTreeTooLarge)
    } else {
        Ok(())
    }
}

/// The files of a recursive listing by path: `GIT_TREE_TOO_LARGE` for a truncated listing or one
/// with more than `max_entries` entries, `GIT_TREE_UNSUPPORTED` for any symlink or submodule,
/// `UNEXPECTED_ANSWER` for a path with an empty, `.` or `..` part or a duplicate path. Trees are
/// skipped: a path is a file's.
pub fn head_files(listing: &Listing, max_entries: usize) -> Result<BTreeMap<String, String>, Code> {
    bounded(listing, max_entries)?;
    let mut files = BTreeMap::new();
    for entry in &listing.entries {
        if entry
            .path
            .split('/')
            .any(|part| part.is_empty() || part == "." || part == "..")
        {
            return Err(Code::UnexpectedAnswer);
        }
        match entry.mode {
            Mode::Symlink | Mode::Submodule => return Err(Code::GitTreeUnsupported),
            Mode::Tree => {}
            Mode::File | Mode::Executable => {
                if files.insert(entry.path.clone(), entry.sha.clone()).is_some() {
                    return Err(Code::UnexpectedAnswer);
                }
            }
        }
    }
    Ok(files)
}

/// The base head's files under `tree_path` (C5), relative to it, by blob id: from the root tree
/// one path part at a time, then the subtree with `recursive=1`; `.` lists the root recursively.
/// A part the head lacks means an empty listing; a part that is not a tree is
/// `GIT_TREE_UNSUPPORTED`; every listing is bounded as [`head_files`] says.
pub async fn listing(
    client: &Client,
    root_tree: &str,
    tree_path: &str,
    max_entries: usize,
) -> Result<BTreeMap<String, String>, Code> {
    // The setting's grammar makes the path `.` or a relative tree path.
    if tree_path != "." && path::check_relative(tree_path).is_err() {
        return Err(Code::InternalError);
    }
    let mut current = root_tree.to_owned();
    if tree_path != "." {
        for part in tree_path.split('/') {
            let level = client.tree(&current, false).await?;
            bounded(&level, max_entries)?;
            let Some(entry) = level.entries.iter().find(|entry| entry.path == part) else {
                return Ok(BTreeMap::new());
            };
            if entry.mode != Mode::Tree {
                return Err(Code::GitTreeUnsupported);
            }
            current.clone_from(&entry.sha);
        }
    }
    head_files(&client.tree(&current, true).await?, max_entries)
}

#[cfg(test)]
mod tests;
