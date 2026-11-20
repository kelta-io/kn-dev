//! Publication of a verified file set (spec p2/20 annex → Publication): a private sibling
//! container, the tree inside it, one exclusive move. Every step is relative to a directory
//! handle held since the start, so a process racing on the path names can make the move fail,
//! never redirect it. An existing destination is never replaced, merged or removed.
//!
//! Linux and macOS use rustix's `renameat_with(NOREPLACE)`. There is no safe handle-relative
//! exclusive directory move on Windows yet (annex → Windows): it refuses, and refuses a
//! filesystem without the primitive the same way; nothing falls back to a plain rename.

use std::path::Path;

use core_config_tree::TreeFile;

/// Why a tree was not published.
#[derive(Debug, thiserror::Error)]
pub enum PublishError {
    /// The destination's name is taken.
    #[error("the destination exists")]
    Exists,
    /// The output path has no directory and file name.
    #[error("the output path is not a new directory's path")]
    BadPath,
    /// This platform or filesystem has no exclusive move.
    #[error("this platform or filesystem cannot publish exclusively")]
    Unsupported,
    /// A step failed; the destination is untouched.
    #[error("the tree could not be written: {0}")]
    Write(&'static str),
    /// The move happened, then its durability could not be confirmed. The tree is complete.
    #[error("the tree is published, but its durability is uncertain")]
    Uncertain,
    /// The private stage could not be removed; it holds no substitute's data.
    #[error("the private stage could not be removed")]
    Residue,
}

#[cfg(unix)]
pub(super) use unix::Destination;

#[cfg(not(unix))]
pub(super) use unsupported::Destination;

#[cfg(unix)]
mod unix {
    use std::ffi::{OsStr, OsString};
    use std::os::fd::OwnedFd;
    use std::os::unix::ffi::OsStrExt as _;

    use rustix::fs::{AtFlags, CWD, Mode, OFlags, RenameFlags};
    use rustix::io::Errno;

    use super::{Path, PublishError, TreeFile};

    const LEAF: &str = "tree";
    const PRIVATE_DIRECTORY: rustix::fs::RawMode = 0o700;
    const PRIVATE_FILE: rustix::fs::RawMode = 0o600;

    fn directory_flags() -> OFlags {
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC
    }

    /// A destination whose parent is held open.
    #[derive(Debug)]
    pub(in super::super) struct Destination {
        parent: OwnedFd,
        leaf: OsString,
    }

    /// A private container, by its identity in the parent.
    struct Stage<'d> {
        destination: &'d Destination,
        name: String,
        container: OwnedFd,
        identity: (u64, u64),
        /// Everything created below the container, parents first.
        created: Vec<(String, bool)>,
    }

    impl Destination {
        /// Holds the parent of `output`, refusing a name already taken (a symlink included), so a
        /// doomed export asks the API nothing. The move decides; this is the early answer.
        pub(in super::super) fn open(output: &Path) -> Result<Self, PublishError> {
            let leaf = output.file_name().ok_or(PublishError::BadPath)?.to_owned();
            let parent = match output.parent() {
                Some(parent) if !parent.as_os_str().is_empty() => parent,
                _ => Path::new("."),
            };
            let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC;
            let parent = rustix::fs::openat(CWD, parent, flags, Mode::empty())
                .map_err(|_| PublishError::Write("the parent directory cannot be opened"))?;
            match rustix::fs::statat(&parent, leaf.as_os_str(), AtFlags::SYMLINK_NOFOLLOW) {
                Err(Errno::NOENT) => Ok(Self { parent, leaf }),
                Ok(_) => Err(PublishError::Exists),
                Err(_) => Err(PublishError::Write("the destination cannot be checked")),
            }
        }

        /// Writes `files` in a private stage and moves the complete tree into place.
        pub(in super::super) fn publish(&self, files: &[TreeFile]) -> Result<(), PublishError> {
            let mut stage = self.stage()?;
            let written = stage.write(files);
            let moved = written.and_then(|()| stage.publish());
            match moved {
                Ok(()) => {
                    stage.created.clear();
                    let durable = rustix::fs::fsync(&self.parent);
                    stage.remove()?;
                    durable.map_err(|_| PublishError::Uncertain)
                }
                Err(error) => {
                    stage.remove()?;
                    Err(error)
                }
            }
        }

        fn stage(&self) -> Result<Stage<'_>, PublishError> {
            let name = format!(".kn-export-{}", uuid::Uuid::new_v4().simple());
            let failed = |_| PublishError::Write("the private stage cannot be created");
            rustix::fs::mkdirat(&self.parent, name.as_str(), Mode::from_raw_mode(PRIVATE_DIRECTORY)).map_err(failed)?;
            let container =
                rustix::fs::openat(&self.parent, name.as_str(), directory_flags(), Mode::empty()).map_err(failed)?;
            let stat = rustix::fs::fstat(&container).map_err(failed)?;
            let identity = (stat.st_dev as u64, stat.st_ino as u64);
            Ok(Stage {
                destination: self,
                name,
                container,
                identity,
                created: Vec::new(),
            })
        }
    }

    impl Stage<'_> {
        fn mkdir(&mut self, relative: &str) -> Result<(), PublishError> {
            match rustix::fs::mkdirat(&self.container, relative, Mode::from_raw_mode(PRIVATE_DIRECTORY)) {
                Ok(()) => {
                    self.created.push((relative.to_owned(), true));
                    Ok(())
                }
                Err(Errno::EXIST) if self.created.iter().any(|(path, dir)| *dir && path == relative) => Ok(()),
                Err(_) => Err(PublishError::Write("a directory cannot be created")),
            }
        }

        fn write(&mut self, files: &[TreeFile]) -> Result<(), PublishError> {
            self.mkdir(LEAF)?;
            for file in files {
                let mut at = LEAF.to_owned();
                let mut parts = file.path.split('/').peekable();
                while let Some(part) = parts.next() {
                    at.push('/');
                    at.push_str(part);
                    if parts.peek().is_some() {
                        self.mkdir(&at)?;
                    }
                }
                self.file(&at, &file.content)?;
            }
            let directories: Vec<String> = self
                .created
                .iter()
                .filter(|(_, directory)| *directory)
                .map(|(path, _)| path.clone())
                .collect();
            for directory in directories {
                let opened = rustix::fs::openat(&self.container, directory.as_str(), directory_flags(), Mode::empty())
                    .map_err(|_| PublishError::Write("a directory cannot be opened"))?;
                sync(&opened)?;
            }
            sync(&self.container)
        }

        fn file(&mut self, relative: &str, content: &str) -> Result<(), PublishError> {
            let flags = OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC;
            let opened = rustix::fs::openat(&self.container, relative, flags, Mode::from_raw_mode(PRIVATE_FILE))
                .map_err(|_| PublishError::Write("a file cannot be created"))?;
            self.created.push((relative.to_owned(), false));
            let mut rest = content.as_bytes();
            while !rest.is_empty() {
                let written =
                    rustix::io::write(&opened, rest).map_err(|_| PublishError::Write("a file cannot be written"))?;
                rest = &rest[written..];
            }
            sync(&opened)
        }

        /// The one exclusive move, from the held container into the held parent.
        fn publish(&self) -> Result<(), PublishError> {
            let leaf: &OsStr = self.destination.leaf.as_os_str();
            match rustix::fs::renameat_with(
                &self.container,
                LEAF,
                &self.destination.parent,
                leaf.as_bytes(),
                RenameFlags::NOREPLACE,
            ) {
                Ok(()) => Ok(()),
                Err(Errno::EXIST | Errno::NOTEMPTY) => Err(PublishError::Exists),
                Err(Errno::NOSYS | Errno::INVAL | Errno::NOTSUP) => Err(PublishError::Unsupported),
                Err(_) => Err(PublishError::Write("the tree cannot be moved into place")),
            }
        }

        /// Removes what this stage made, by handle, and the container only if the name is still
        /// it: a substitute stays.
        fn remove(&mut self) -> Result<(), PublishError> {
            for (path, directory) in self.created.drain(..).rev() {
                let flags = if directory {
                    AtFlags::REMOVEDIR
                } else {
                    AtFlags::empty()
                };
                rustix::fs::unlinkat(&self.container, path.as_str(), flags).map_err(|_| PublishError::Residue)?;
            }
            let parent = &self.destination.parent;
            let named = rustix::fs::statat(parent, self.name.as_str(), AtFlags::SYMLINK_NOFOLLOW)
                .map_err(|_| PublishError::Residue)?;
            if (named.st_dev as u64, named.st_ino as u64) != self.identity {
                return Err(PublishError::Residue);
            }
            rustix::fs::unlinkat(parent, self.name.as_str(), AtFlags::REMOVEDIR).map_err(|_| PublishError::Residue)
        }
    }

    /// `fsync`, where the filesystem has it for this kind of file.
    fn sync(fd: &OwnedFd) -> Result<(), PublishError> {
        match rustix::fs::fsync(fd) {
            Ok(()) | Err(Errno::INVAL | Errno::NOTSUP) => Ok(()),
            Err(_) => Err(PublishError::Write("a file cannot be flushed")),
        }
    }
}

#[cfg(not(unix))]
mod unsupported {
    use super::{Path, PublishError, TreeFile};

    /// No safe exclusive move here yet.
    #[derive(Debug)]
    pub(in super::super) struct Destination;

    impl Destination {
        pub(in super::super) fn open(_: &Path) -> Result<Self, PublishError> {
            Err(PublishError::Unsupported)
        }

        pub(in super::super) fn publish(&self, _: &[TreeFile]) -> Result<(), PublishError> {
            Err(PublishError::Unsupported)
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    #![allow(clippy::unwrap_used)]

    use std::os::unix::fs::{PermissionsExt as _, symlink};

    use super::*;

    fn dir(name: &str) -> std::path::PathBuf {
        let root = std::env::temp_dir().join(format!("kn-publish-{name}-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir(&root).unwrap();
        root
    }

    fn files() -> Vec<TreeFile> {
        ["config-tree.json", "profiles/a.json", "profiles/b/c.json"]
            .map(|path| TreeFile {
                path: path.to_owned(),
                content: format!("{path}\r\n"),
            })
            .to_vec()
    }

    fn names(at: &Path) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(at)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    #[test]
    fn a_tree_is_published_whole_and_private_and_leaves_no_stage() {
        let root = dir("whole");
        let output = root.join("tree");
        Destination::open(&output).unwrap().publish(&files()).unwrap();
        assert_eq!(names(&root), ["tree"]);
        assert_eq!(
            std::fs::read(output.join("profiles/b/c.json")).unwrap(),
            b"profiles/b/c.json\r\n"
        );
        let mode = std::fs::metadata(output.join("config-tree.json"))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_name_already_taken_is_refused_early() {
        let root = dir("taken");
        std::fs::create_dir(root.join("tree")).unwrap();
        assert!(matches!(
            Destination::open(&root.join("tree")),
            Err(PublishError::Exists)
        ));
        let target = dir("target");
        symlink(&target, root.join("link")).unwrap();
        assert!(matches!(
            Destination::open(&root.join("link")),
            Err(PublishError::Exists)
        ));
        std::fs::remove_dir_all(root).unwrap();
        std::fs::remove_dir_all(target).unwrap();
    }

    /// A contender creates the name after the early check: the move refuses, its files survive,
    /// and the stage goes.
    #[test]
    fn a_contender_keeps_the_name_it_won() {
        let root = dir("race");
        let output = root.join("tree");
        let destination = Destination::open(&output).unwrap();
        std::fs::create_dir(&output).unwrap();
        std::fs::write(output.join("sentinel"), "theirs").unwrap();
        assert!(matches!(destination.publish(&files()), Err(PublishError::Exists)));
        assert_eq!(names(&root), ["tree"]);
        assert_eq!(names(&output), ["sentinel"]);
        std::fs::remove_dir_all(root).unwrap();
    }

    /// A symlink swapped in after the check is never followed.
    #[test]
    fn a_late_symlink_cannot_redirect_the_tree() {
        let root = dir("swap");
        let target = dir("swap-target");
        let output = root.join("tree");
        let destination = Destination::open(&output).unwrap();
        symlink(&target, &output).unwrap();
        assert!(matches!(destination.publish(&files()), Err(PublishError::Exists)));
        assert!(names(&target).is_empty());
        std::fs::remove_dir_all(root).unwrap();
        std::fs::remove_dir_all(target).unwrap();
    }

    #[test]
    fn two_publishers_have_one_winner() {
        let root = dir("two");
        let output = root.join("tree");
        let results: Vec<_> = std::thread::scope(|scope| {
            let spawned: Vec<_> = (0..2)
                .map(|_| {
                    let output = &output;
                    scope.spawn(move || Destination::open(output).and_then(|d| d.publish(&files())))
                })
                .collect();
            spawned.into_iter().map(|h| h.join().unwrap()).collect()
        });
        assert_eq!(results.iter().filter(|r| r.is_ok()).count(), 1);
        assert_eq!(names(&root), ["tree"]);
        std::fs::remove_dir_all(root).unwrap();
    }
}
