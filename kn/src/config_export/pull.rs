//! `kn config pull` (spec p2/37 R1–R3): makes a git checkout's managed paths equal the tenant's
//! export. It writes changed files, removes item and sidecar files the export lacks, replaces the
//! selected environment's overlay, and keeps every other overlay and every file outside the
//! managed paths. It writes no `config-tree.json`.
//!
//! It refuses a directory that is not a git work tree, uncommitted changes under the path, and a
//! symlink under it. It is not atomic: git is the recovery, and `git checkout` restores an
//! interrupted run. Every write is relative to a directory handle opened without following a
//! link (as `kn config export`'s). It never commits or pushes.
//!
//! Exit codes: `0` done, `2` usage, `1` every failure.

use std::collections::BTreeMap;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};
use std::time::Duration;

use clap::Args;
use core_config_tree::path;
use serde_json::json;

use super::{ConfigFailure, EXPORTS_PATH, MAX_RESPONSE_BYTES, checked, client};

const TREE_MANIFEST: &str = "config-tree.json";
const GIT_DIRECTORY: &str = ".git";
const ENVIRONMENTS: &str = "environments/";

/// `kn config pull`.
#[derive(Debug, Clone, PartialEq, Eq, Args)]
pub struct PullArgs {
    /// The tenant's base URL at the edge, `<origin>/<slug>`.
    #[arg(long)]
    pub base_url: String,
    /// The git checkout.
    #[arg(long)]
    pub checkout: PathBuf,
    /// The tree's directory inside the checkout.
    #[arg(long, default_value = ".")]
    pub path: String,
    /// The overlay this pull replaces; every other overlay is kept.
    #[arg(long)]
    pub environment: String,
    /// A private file holding the API token, instead of `KN_API_TOKEN`.
    #[arg(long)]
    pub token_file: Option<PathBuf>,
    /// The whole request's deadline.
    #[arg(long, default_value_t = 120, value_parser = clap::value_parser!(u64).range(1..=3600))]
    pub timeout_seconds: u64,
}

fn refused(detail: impl Into<String>) -> ConfigFailure {
    ConfigFailure::Local(detail.into())
}

pub(super) fn run(args: &PullArgs) -> ExitCode {
    match pull(args) {
        Ok(done) => {
            // The checkout is written: a closed stdout changes nothing about it.
            let _ = writeln!(
                std::io::stdout(),
                "pulled: {} written, {} removed, {} unchanged",
                done.written,
                done.removed,
                done.unchanged
            );
            ExitCode::SUCCESS
        }
        Err(failure) => {
            eprintln!("kn config pull: {failure}");
            ExitCode::FAILURE
        }
    }
}

#[derive(Debug, Default, PartialEq, Eq)]
struct Done {
    written: usize,
    removed: usize,
    unchanged: usize,
}

/// Whether `relative` is a path `pull` owns: an item, a sidecar, or the selected overlay.
fn managed(relative: &str, overlay: &str) -> bool {
    relative == overlay || path::parse_item(relative).is_ok() || path::sidecar_extension(relative).is_some()
}

fn git(checkout: &Path, args: &[&str]) -> Result<String, ConfigFailure> {
    let output = Command::new("git")
        .arg("-C")
        .arg(checkout)
        .args(args)
        .output()
        .map_err(|_| refused("git cannot be run"))?;
    if !output.status.success() {
        return Err(refused("the checkout is not a git work tree"));
    }
    String::from_utf8(output.stdout).map_err(|_| refused("git's answer is not UTF-8"))
}

fn pull(args: &PullArgs) -> Result<Done, ConfigFailure> {
    let overlay = path::environment(&args.environment).map_err(|_| refused("the environment is not a label"))?;
    if args.path != "." {
        path::check_relative(&args.path).map_err(|_| refused("the path is not a relative tree path"))?;
    }
    if git(&args.checkout, &["rev-parse", "--is-inside-work-tree"])?.trim() != "true" {
        return Err(refused("the checkout is not a git work tree"));
    }
    let dirty = git(
        &args.checkout,
        &["status", "--porcelain", "--untracked-files=all", "--", &args.path],
    )?;
    if !dirty.trim().is_empty() {
        return Err(refused("the checkout has uncommitted changes under the path"));
    }
    let root = args.checkout.join(&args.path);
    let existing = existing(&root)?;
    let token = client::token(args.token_file.as_deref())?;
    let call = client::Call {
        base: &args.base_url,
        path: EXPORTS_PATH,
        accepted: &[200],
        deadline: Duration::from_secs(args.timeout_seconds),
        limit: MAX_RESPONSE_BYTES,
    };
    let body = json!({"data": {"type": "config-exports", "attributes": {"environment": args.environment}}});
    let answer = client::post(call, &token, &body)?;
    let (files, _, _) = checked(&answer)?;
    let wanted: BTreeMap<String, String> = files
        .into_iter()
        .filter(|f| f.path != TREE_MANIFEST && (!f.path.starts_with(ENVIRONMENTS) || f.path == overlay))
        .map(|f| (f.path, f.content))
        .collect();
    let mut done = Done::default();
    let tree = handle::Tree::open(&root)?;
    for (relative, content) in &wanted {
        if existing
            .get(relative)
            .is_some_and(|current| current.as_deref() == Some(content.as_str()))
        {
            done.unchanged += 1;
        } else {
            tree.write(relative, content.as_bytes())?;
            done.written += 1;
        }
    }
    for relative in existing.keys() {
        if managed(relative, &overlay) && !wanted.contains_key(relative) {
            tree.remove(relative)?;
            done.removed += 1;
        }
    }
    Ok(done)
}

/// The regular files below `root` by relative path, with their text when it is UTF-8. A symlink,
/// or a file of another kind, refuses the pull.
fn existing(root: &Path) -> Result<BTreeMap<String, Option<String>>, ConfigFailure> {
    let unreadable = || refused("the checkout cannot be read");
    let mut files = BTreeMap::new();
    match std::fs::symlink_metadata(root) {
        Ok(meta) if meta.is_dir() => {}
        Ok(_) => return Err(refused("the path is not a directory")),
        // A first pull creates it.
        Err(_) => return Ok(files),
    }
    let mut pending: Vec<(PathBuf, String)> = vec![(root.to_owned(), String::new())];
    while let Some((directory, prefix)) = pending.pop() {
        for entry in std::fs::read_dir(&directory).map_err(|_| unreadable())? {
            let entry = entry.map_err(|_| unreadable())?;
            let name = entry.file_name();
            let name = name.to_str().ok_or_else(|| refused("a file name is not UTF-8"))?;
            if prefix.is_empty() && name == GIT_DIRECTORY {
                continue;
            }
            let relative = format!("{prefix}{name}");
            let kind = entry.file_type().map_err(|_| unreadable())?;
            if kind.is_symlink() {
                return Err(refused(format!("{relative} is a symlink")));
            } else if kind.is_dir() {
                pending.push((entry.path(), format!("{relative}/")));
            } else if kind.is_file() {
                files.insert(relative, std::fs::read_to_string(entry.path()).ok());
            } else {
                return Err(refused(format!("{relative} is not a regular file")));
            }
        }
    }
    Ok(files)
}

#[cfg(unix)]
mod handle {
    use std::fs::File;
    use std::io::Write as _;
    use std::os::fd::OwnedFd;
    use std::path::Path;

    use rustix::fs::{AtFlags, CWD, Mode, OFlags};
    use rustix::io::Errno;

    use super::{ConfigFailure, refused};

    fn directory_flags() -> OFlags {
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC
    }

    /// The tree's directory, held open: every write below it is relative to this handle.
    pub(super) struct Tree(OwnedFd);

    impl Tree {
        pub(super) fn open(root: &Path) -> Result<Self, ConfigFailure> {
            match rustix::fs::mkdir(root, Mode::from_raw_mode(0o755)) {
                Ok(()) | Err(Errno::EXIST) => {}
                Err(_) => return Err(refused("the path cannot be created")),
            }
            let fd = rustix::fs::openat(CWD, root, directory_flags(), Mode::empty())
                .map_err(|_| refused("the path cannot be opened"))?;
            Ok(Self(fd))
        }

        /// The directory holding `relative`, created as needed, and its leaf name.
        fn parent<'p>(&self, relative: &'p str, create: bool) -> Result<(OwnedFd, &'p str), ConfigFailure> {
            let failed = || refused(format!("{relative} cannot be reached without following a link"));
            let mut parts: Vec<&str> = relative.split('/').collect();
            let leaf = parts.pop().ok_or_else(failed)?;
            let mut directory = self.0.try_clone().map_err(|_| failed())?;
            for part in parts {
                if create {
                    match rustix::fs::mkdirat(&directory, part, Mode::from_raw_mode(0o755)) {
                        Ok(()) | Err(Errno::EXIST) => {}
                        Err(_) => return Err(failed()),
                    }
                }
                directory =
                    rustix::fs::openat(&directory, part, directory_flags(), Mode::empty()).map_err(|_| failed())?;
            }
            Ok((directory, leaf))
        }

        pub(super) fn write(&self, relative: &str, content: &[u8]) -> Result<(), ConfigFailure> {
            let (directory, leaf) = self.parent(relative, true)?;
            let flags = OFlags::WRONLY | OFlags::CREATE | OFlags::TRUNC | OFlags::NOFOLLOW | OFlags::CLOEXEC;
            let fd = rustix::fs::openat(&directory, leaf, flags, Mode::from_raw_mode(0o644))
                .map_err(|_| refused(format!("{relative} cannot be written")))?;
            File::from(fd)
                .write_all(content)
                .map_err(|_| refused(format!("{relative} cannot be written")))
        }

        pub(super) fn remove(&self, relative: &str) -> Result<(), ConfigFailure> {
            let (directory, leaf) = self.parent(relative, false)?;
            rustix::fs::unlinkat(&directory, leaf, AtFlags::empty())
                .map_err(|_| refused(format!("{relative} cannot be removed")))
        }
    }
}

#[cfg(not(unix))]
mod handle {
    use std::path::Path;

    use super::{ConfigFailure, refused};

    /// No safe handle-relative write exists here yet (p2/20 annex → Windows).
    pub(super) struct Tree;

    impl Tree {
        pub(super) fn open(_root: &Path) -> Result<Self, ConfigFailure> {
            Err(refused("this platform cannot write a checkout safely"))
        }

        pub(super) fn write(&self, _relative: &str, _content: &[u8]) -> Result<(), ConfigFailure> {
            Err(refused("this platform cannot write a checkout safely"))
        }

        pub(super) fn remove(&self, _relative: &str) -> Result<(), ConfigFailure> {
            Err(refused("this platform cannot write a checkout safely"))
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    #[test]
    fn pull_owns_items_sidecars_and_one_overlay() {
        let overlay = "environments/e~default.json";
        assert!(managed("collections/k~accounts.json", overlay));
        assert!(managed(overlay, overlay));
        assert!(!managed("environments/e~other.json", overlay));
        assert!(!managed("README.md", overlay));
        assert!(!managed("collections/notes.txt", overlay));
    }

    #[cfg(unix)]
    #[test]
    fn writes_and_removes_below_the_handle() {
        let root = std::env::temp_dir().join(format!("kn-pull-{}", uuid::Uuid::new_v4()));
        let tree = handle::Tree::open(&root).unwrap();
        tree.write("collections/k~a.json", b"{}\n").unwrap();
        assert_eq!(
            std::fs::read_to_string(root.join("collections/k~a.json")).unwrap(),
            "{}\n"
        );
        let found = existing(&root).unwrap();
        assert_eq!(found.get("collections/k~a.json"), Some(&Some("{}\n".to_owned())));
        tree.remove("collections/k~a.json").unwrap();
        assert!(!root.join("collections/k~a.json").exists());
        std::os::unix::fs::symlink("/etc", root.join("collections/link")).unwrap();
        assert!(tree.write("collections/link/x.json", b"x").is_err());
        assert!(existing(&root).is_err());
        std::fs::remove_dir_all(&root).unwrap();
    }
}
