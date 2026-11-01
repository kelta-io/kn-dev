//! The one place a claim link or a client secret is written: a new file, created exclusively
//! with mode `0600`. It is removed again unless the caller keeps it after its transaction
//! committed, so a failed run leaves no file and no stored value without the other.

use std::fs::{File, OpenOptions};
use std::io::{self, Write as _};
use std::os::unix::fs::OpenOptionsExt as _;
use std::path::{Path, PathBuf};

use kn_config::Secret;

/// Why the file could not be created or written.
#[derive(Debug, thiserror::Error)]
pub enum OutFileError {
    /// The path exists (a file, a directory or a link): nothing is minted or stored.
    #[error("{} exists: give a path that does not exist yet", .0.display())]
    Exists(PathBuf),
    /// Creating or writing failed.
    #[error("{}: {source}", .path.display())]
    Io {
        /// The path.
        path: PathBuf,
        /// The cause.
        source: io::Error,
    },
}

/// A file this run created; dropped without [`OutFile::keep`], it is removed.
#[derive(Debug)]
pub struct OutFile {
    path: PathBuf,
    file: Option<File>,
    keep: bool,
}

impl OutFile {
    /// Creates `path` exclusively (`O_CREAT | O_EXCL`, so an existing link is refused too) with
    /// mode `0600`.
    pub fn create(path: &Path) -> Result<Self, OutFileError> {
        match OpenOptions::new().write(true).create_new(true).mode(0o600).open(path) {
            Ok(file) => Ok(Self {
                path: path.to_owned(),
                file: Some(file),
                keep: false,
            }),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => Err(OutFileError::Exists(path.to_owned())),
            Err(source) => Err(OutFileError::Io {
                path: path.to_owned(),
                source,
            }),
        }
    }

    /// Writes `value` and a newline, and syncs the file to disk.
    pub fn write(&mut self, value: &Secret<String>) -> Result<(), OutFileError> {
        let io = |source| OutFileError::Io {
            path: self.path.clone(),
            source,
        };
        let file = self
            .file
            .as_mut()
            .ok_or_else(|| io(io::Error::other("already closed")))?;
        file.write_all(value.expose().as_bytes()).map_err(io)?;
        file.write_all(b"\n").map_err(io)?;
        file.sync_all().map_err(io)
    }

    /// Keeps the file: the value it holds is committed.
    pub fn keep(mut self) {
        self.keep = true;
    }
}

impl Drop for OutFile {
    fn drop(&mut self) {
        drop(self.file.take());
        if !self.keep {
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use std::os::unix::fs::PermissionsExt as _;

    use super::*;
    use crate::testing::scratch_dir;

    #[test]
    fn a_new_file_is_0600_and_an_existing_one_is_refused() {
        let dir = scratch_dir();
        let path = dir.join("link");
        let mut file = OutFile::create(&path).unwrap();
        file.write(&Secret::new("value".to_owned())).unwrap();
        file.keep();
        let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "value\n");
        assert!(matches!(OutFile::create(&path), Err(OutFileError::Exists(_))));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "value\n", "left as it was");
    }

    #[test]
    fn a_file_not_kept_is_removed() {
        let dir = scratch_dir();
        let path = dir.join("link");
        let mut file = OutFile::create(&path).unwrap();
        file.write(&Secret::new("value".to_owned())).unwrap();
        drop(file);
        assert!(!path.exists());
    }

    #[test]
    fn a_symlink_is_refused() {
        let dir = scratch_dir();
        let target = dir.join("target");
        let link = dir.join("link");
        std::os::unix::fs::symlink(&target, &link).unwrap();
        assert!(matches!(OutFile::create(&link), Err(OutFileError::Exists(_))));
        assert!(!target.exists());
    }
}
