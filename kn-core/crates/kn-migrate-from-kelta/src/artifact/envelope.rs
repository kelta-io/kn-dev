//! Bounded frame envelope for the operator's one-purpose artifact key. AWS-LC AES-256-GCM
//! authenticates each frame against the format, random run id and ordinal. The authenticated
//! final manifest is mandatory so a valid prefix or reordered/truncated file cannot verify.

use std::collections::BTreeSet;
use std::fs::{File, OpenOptions};
use std::io::{Read, Write};
use std::path::Path;

use aws_lc_rs::aead::{AES_256_GCM, Aad, LessSafeKey, NONCE_LEN, Nonce, UnboundKey};
use aws_lc_rs::rand;
use kn_config::Secret;
use uuid::Uuid;
use zeroize::Zeroizing;

use crate::report::Blocker;

const MAGIC: &[u8; 7] = b"KNMIG\0\x01";
const MAX_FRAME: usize = 4 * 1024 * 1024;
/// The file is read frame by frame; the bound only refuses an absurd one.
const MAX_FILE: u64 = 64 * 1024 * 1024 * 1024;
const EXPORT: &str = "ARTIFACT_EXPORT_FAILED";
const INTEGRITY: &str = "ARTIFACT_INTEGRITY_FAILED";

struct Cipher {
    key: LessSafeKey,
    run_id: Uuid,
    ordinal: u64,
    nonces: BTreeSet<[u8; NONCE_LEN]>,
}

impl Cipher {
    fn new(key: &Secret<[u8; 32]>, run_id: Uuid, code: &'static str) -> Result<Self, Blocker> {
        let key = UnboundKey::new(&AES_256_GCM, key.expose()).map_err(|_| Blocker::new(code))?;
        Ok(Self {
            key: LessSafeKey::new(key),
            run_id,
            ordinal: 0,
            nonces: BTreeSet::new(),
        })
    }

    fn aad(&mut self) -> Vec<u8> {
        let mut aad = MAGIC.to_vec();
        aad.extend_from_slice(self.run_id.as_bytes());
        aad.extend_from_slice(&self.ordinal.to_be_bytes());
        self.ordinal += 1;
        aad
    }

    fn nonce(&mut self) -> Result<[u8; NONCE_LEN], Blocker> {
        let mut nonce = [0_u8; NONCE_LEN];
        rand::fill(&mut nonce).map_err(|_| Blocker::new(EXPORT))?;
        if !self.nonces.insert(nonce) {
            return Err(Blocker::new(EXPORT));
        }
        Ok(nonce)
    }
}

pub(super) struct Writer {
    file: File,
    cipher: Cipher,
    length: u64,
}

impl Writer {
    #[cfg(unix)]
    pub(super) fn create(path: &Path, key: &Secret<[u8; 32]>, run_id: Uuid) -> Result<Self, Blocker> {
        use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
        let parent = path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .ok_or_else(|| Blocker::new(EXPORT))?;
        let metadata = parent.metadata().map_err(|_| Blocker::new(EXPORT))?;
        if !metadata.is_dir() || metadata.mode() & 0o077 != 0 {
            return Err(Blocker::new(EXPORT));
        }
        // Never overwrite or follow an existing symlink. An interrupted write leaves only an
        // incomplete, encrypted file whose final manifest cannot verify.
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(path)
            .map_err(|_| Blocker::new(EXPORT))?;
        file.write_all(MAGIC)
            .and_then(|()| file.write_all(run_id.as_bytes()))
            .map_err(|_| Blocker::new(EXPORT))?;
        Ok(Self {
            file,
            cipher: Cipher::new(key, run_id, EXPORT)?,
            length: (MAGIC.len() + 16) as u64,
        })
    }

    #[cfg(not(unix))]
    pub(super) fn create(_path: &Path, _key: &Secret<[u8; 32]>, _run_id: Uuid) -> Result<Self, Blocker> {
        Err(Blocker::new(EXPORT))
    }

    pub(super) fn frame(&mut self, mut bytes: Zeroizing<Vec<u8>>) -> Result<(), Blocker> {
        if bytes.len() > MAX_FRAME {
            return Err(Blocker::new("SYNTHETIC_ARTIFACT_LIMIT"));
        }
        let nonce = self.cipher.nonce()?;
        let aad = self.cipher.aad();
        let tag = self
            .cipher
            .key
            .seal_in_place_separate_tag(
                Nonce::assume_unique_for_key(nonce),
                Aad::from(&aad),
                bytes.as_mut_slice(),
            )
            .map_err(|_| Blocker::new(EXPORT))?;
        let ciphertext_len = bytes.len() + tag.as_ref().len();
        self.length += (NONCE_LEN + 4 + ciphertext_len) as u64;
        if self.length > MAX_FILE {
            return Err(Blocker::new("SYNTHETIC_ARTIFACT_LIMIT"));
        }
        let length = u32::try_from(ciphertext_len).map_err(|_| Blocker::new(EXPORT))?;
        self.file
            .write_all(&length.to_be_bytes())
            .and_then(|()| self.file.write_all(&nonce))
            .and_then(|()| self.file.write_all(bytes.as_ref()))
            .and_then(|()| self.file.write_all(tag.as_ref()))
            .map_err(|_| Blocker::new(EXPORT))
    }

    pub(super) fn finish(self) -> Result<(), Blocker> {
        self.file.sync_all().map_err(|_| Blocker::new(EXPORT))
    }
}

pub(super) struct Reader {
    file: File,
    cipher: Cipher,
}

impl Reader {
    #[cfg(unix)]
    pub(super) fn open(path: &Path, key: &Secret<[u8; 32]>) -> Result<Self, Blocker> {
        use std::os::unix::fs::MetadataExt;
        let mut file = File::open(path).map_err(|_| Blocker::new(INTEGRITY))?;
        let metadata = file.metadata().map_err(|_| Blocker::new(INTEGRITY))?;
        if !metadata.is_file() || metadata.mode() & 0o077 != 0 || metadata.len() > MAX_FILE {
            return Err(Blocker::new(INTEGRITY));
        }
        let mut magic = [0_u8; MAGIC.len()];
        let mut run_id = [0_u8; 16];
        file.read_exact(&mut magic)
            .and_then(|()| file.read_exact(&mut run_id))
            .map_err(|_| Blocker::new(INTEGRITY))?;
        if &magic != MAGIC {
            return Err(Blocker::new(INTEGRITY));
        }
        Ok(Self {
            file,
            cipher: Cipher::new(key, Uuid::from_bytes(run_id), INTEGRITY)?,
        })
    }
    #[cfg(not(unix))]
    pub(super) fn open(_path: &Path, _key: &Secret<[u8; 32]>) -> Result<Self, Blocker> {
        Err(Blocker::new(INTEGRITY))
    }

    pub(super) fn run_id(&self) -> Uuid {
        self.cipher.run_id
    }

    pub(super) fn frame(&mut self) -> Result<Option<Zeroizing<Vec<u8>>>, Blocker> {
        let mut length = [0_u8; 4];
        if self.file.read(&mut length[..1]).map_err(|_| Blocker::new(INTEGRITY))? == 0 {
            return Ok(None);
        }
        self.file
            .read_exact(&mut length[1..])
            .map_err(|_| Blocker::new(INTEGRITY))?;
        let length = u32::from_be_bytes(length) as usize;
        if !(16..=MAX_FRAME + 16).contains(&length) {
            return Err(Blocker::new(INTEGRITY));
        }
        let mut nonce = [0_u8; NONCE_LEN];
        let mut bytes = Zeroizing::new(vec![0_u8; length]);
        self.file
            .read_exact(&mut nonce)
            .and_then(|()| self.file.read_exact(&mut bytes))
            .map_err(|_| Blocker::new(INTEGRITY))?;
        if !self.cipher.nonces.insert(nonce) {
            return Err(Blocker::new(INTEGRITY));
        }
        let aad = self.cipher.aad();
        let plaintext = self
            .cipher
            .key
            .open_in_place(Nonce::assume_unique_for_key(nonce), Aad::from(&aad), &mut bytes)
            .map_err(|_| Blocker::new(INTEGRITY))?;
        let plain_len = plaintext.len();
        bytes.truncate(plain_len);
        Ok(Some(bytes))
    }
}
