//! The directory side of `kn config plan`: what a tree sends, and the private plan file (spec
//! p2/31 R46).

use std::fs::{self, File};
use std::io::{Read as _, Write as _};
use std::path::{Path, PathBuf};

use core_config_tree::{TreeFile, path};

use crate::config_export::{ConfigFailure, MAX_RESPONSE_BYTES};

const ENVIRONMENTS: &str = "environments/";
/// A checkout's own metadata, beside the tree.
const GIT_DIRECTORY: &str = ".git";

fn refused(detail: impl Into<String>) -> ConfigFailure {
    ConfigFailure::Local(detail.into())
}

/// The tree below `dir`: every regular file, except the overlays of other environments. A symlink
/// anywhere refuses the whole tree, so nothing outside `dir` is ever read.
pub(super) fn read(dir: &Path, environment: &str) -> Result<Vec<TreeFile>, ConfigFailure> {
    let overlay = path::environment(environment).map_err(|_| refused("the environment is not a label"))?;
    let root = fs::symlink_metadata(dir).map_err(|_| refused("the directory cannot be read"))?;
    if !root.is_dir() {
        return Err(refused("the tree's directory is not a directory"));
    }
    let mut files = Vec::new();
    let mut total = 0_usize;
    let mut pending: Vec<(PathBuf, String)> = vec![(dir.to_owned(), String::new())];
    while let Some((directory, prefix)) = pending.pop() {
        let entries = fs::read_dir(&directory).map_err(|_| refused("the directory cannot be read"))?;
        for entry in entries {
            let entry = entry.map_err(|_| refused("the directory cannot be read"))?;
            let name = entry.file_name();
            let name = name.to_str().ok_or_else(|| refused("a file name is not UTF-8"))?;
            if prefix.is_empty() && name == GIT_DIRECTORY {
                continue;
            }
            let relative = format!("{prefix}{name}");
            let kind = entry.file_type().map_err(|_| refused("the directory cannot be read"))?;
            if kind.is_symlink() {
                return Err(refused(format!("{relative} is a symlink")));
            } else if kind.is_dir() {
                pending.push((entry.path(), format!("{relative}/")));
            } else if !kind.is_file() {
                return Err(refused(format!("{relative} is not a regular file")));
            } else if !relative.starts_with(ENVIRONMENTS) || relative == overlay {
                path::check_relative(&relative).map_err(|_| refused(format!("{relative} is not a tree path")))?;
                let content = read_file(&entry.path(), &relative)?;
                total += content.len();
                if total > MAX_RESPONSE_BYTES {
                    return Err(refused("the tree is too large"));
                }
                files.push(TreeFile {
                    path: relative,
                    content,
                });
            }
        }
    }
    files.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(files)
}

fn read_file(file: &Path, name: &str) -> Result<String, ConfigFailure> {
    let unreadable = || refused(format!("{name} cannot be read as UTF-8"));
    let mut content = String::new();
    open_no_follow(file)
        .map_err(|_| unreadable())?
        .read_to_string(&mut content)
        .map_err(|_| unreadable())?;
    Ok(content)
}

#[cfg(unix)]
fn open_no_follow(file: &Path) -> std::io::Result<File> {
    use std::os::unix::fs::OpenOptionsExt as _;

    fs::OpenOptions::new()
        .read(true)
        .custom_flags(rustix::fs::OFlags::NOFOLLOW.bits() as i32)
        .open(file)
}

#[cfg(not(unix))]
fn open_no_follow(file: &Path) -> std::io::Result<File> {
    File::open(file)
}

/// Writes `bytes` to `out`, private from the first byte: a new `0600` file beside it, moved over.
#[cfg(unix)]
pub(super) fn write_private(out: &Path, bytes: &[u8]) -> Result<(), ConfigFailure> {
    use std::os::unix::fs::OpenOptionsExt as _;

    let unwritable = || refused("the plan file cannot be written");
    let name = out.file_name().and_then(|n| n.to_str()).ok_or_else(unwritable)?;
    let staged = out.with_file_name(format!(".{name}.{}", uuid::Uuid::new_v4()));
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&staged)
        .map_err(|_| unwritable())?;
    let written = file
        .write_all(bytes)
        .and_then(|()| file.sync_all())
        .and_then(|()| fs::rename(&staged, out));
    if written.is_err() {
        // The stage holds the plan; nothing else names it.
        let _ = fs::remove_file(&staged);
        return Err(unwritable());
    }
    Ok(())
}

#[cfg(not(unix))]
pub(super) fn write_private(_: &Path, _: &[u8]) -> Result<(), ConfigFailure> {
    Err(refused("a private plan file is not supported on this platform"))
}
