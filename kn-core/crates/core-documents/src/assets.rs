//! The save check of `document-assets` (kn-dev spec p6/12 C9): the images templates show by key.
//!
//! `content` is standard base64. The check decodes it, at most `documents.assets.max-bytes`
//! decoded (`documentAssetTooLarge`), sniffs the bytes (a PNG or JPEG signature, as kn-files
//! sniffs, spec p6/04 C10), refuses anything else, SVG included, and a `mediaType` the bytes
//! disagree with (`documentAssetType`), and reads the image header to refuse one wider or taller
//! than [`MAX_PIXELS`] pixels (`documentAssetTooLarge`): 64 MiB decoded as RGBA, a quarter of the
//! default render memory.

use std::collections::{BTreeMap, BTreeSet};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use core_metadata::hooks::{HookContext, StoredRead, ValidatorHook};
use core_metadata::store::{self, Record, Tx};
use core_metadata::{FieldError, WriteError};
use core_model::{Collection, SystemCollectionRegistry};
use futures::FutureExt as _;
use futures::future::BoxFuture;
use kn_settings::Settings;
use serde_json::{Map, Value, json};

/// The config type.
pub const ASSETS: &str = "document-assets";
/// The validator binding name.
pub const NAME: &str = "document-asset";
/// `400`: bytes that are no PNG or JPEG, or disagree with `mediaType`.
pub const ASSET_TYPE: &str = "documentAssetType";
/// `400`: an image past the pixel bound or the byte limit; `meta.limit`.
pub const ASSET_TOO_LARGE: &str = "documentAssetTooLarge";
/// `documents.assets.max-bytes`.
pub const MAX_BYTES: &str = "documents.assets.max-bytes";
/// The seeded `documents.assets.max-bytes`.
pub const MAX_BYTES_DEFAULT: u64 = 1_048_576;
/// The widest and tallest image, in pixels.
pub const MAX_PIXELS: u32 = 4096;

/// An image format the renderer takes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    /// `image/png`.
    Png,
    /// `image/jpeg`.
    Jpeg,
}

impl Format {
    /// Its media type.
    pub fn media_type(self) -> &'static str {
        match self {
            Format::Png => "image/png",
            Format::Jpeg => "image/jpeg",
        }
    }
}

/// The format and pixel size of `bytes`, read from their signature and header; `None` when
/// they are no PNG or JPEG this check can read.
pub fn sniff(bytes: &[u8]) -> Option<(Format, u32, u32)> {
    const PNG: [u8; 8] = [0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a];
    if bytes.starts_with(&PNG) {
        // The first chunk is IHDR: length, type, width, height (big-endian).
        if bytes.len() < 24 || &bytes[12..16] != b"IHDR" {
            return None;
        }
        let width = u32::from_be_bytes(bytes[16..20].try_into().ok()?);
        let height = u32::from_be_bytes(bytes[20..24].try_into().ok()?);
        return Some((Format::Png, width, height));
    }
    if bytes.starts_with(&[0xff, 0xd8, 0xff]) {
        let (width, height) = jpeg_size(bytes)?;
        return Some((Format::Jpeg, width, height));
    }
    None
}

/// A JPEG's size from its first start-of-frame marker.
fn jpeg_size(bytes: &[u8]) -> Option<(u32, u32)> {
    let mut at = 2;
    while at + 4 <= bytes.len() {
        if bytes[at] != 0xff {
            return None;
        }
        let marker = bytes[at + 1];
        // Fill bytes before a marker.
        if marker == 0xff {
            at += 1;
            continue;
        }
        // Markers with no length: TEM, RSTn.
        if marker == 0x01 || (0xd0..=0xd7).contains(&marker) {
            at += 2;
            continue;
        }
        let length = usize::from(u16::from_be_bytes([bytes[at + 2], bytes[at + 3]]));
        if length < 2 {
            return None;
        }
        // SOF0–SOF15 but DHT (C4), JPG (C8) and DAC (CC).
        if (0xc0..=0xcf).contains(&marker) && !matches!(marker, 0xc4 | 0xc8 | 0xcc) {
            let frame = bytes.get(at + 4..at + 9)?;
            let height = u32::from(u16::from_be_bytes([frame[1], frame[2]]));
            let width = u32::from(u16::from_be_bytes([frame[3], frame[4]]));
            return Some((width, height));
        }
        // Start of scan or end of image before a frame: no size.
        if marker == 0xda || marker == 0xd9 {
            return None;
        }
        at += 2 + length;
    }
    None
}

fn too_large(message: impl Into<String>, limit: u64) -> FieldError {
    let mut meta = Map::new();
    meta.insert("limit".into(), json!(limit));
    FieldError::new("content", ASSET_TOO_LARGE, message).with_meta(meta)
}

/// The decoded size of an item's `content`: its base64 length's decoded length.
pub fn decoded_len(content: &str) -> u64 {
    let padding = content.bytes().rev().take_while(|b| *b == b'=').count() as u64;
    (content.len() as u64 / 4 * 3).saturating_sub(padding)
}

/// Every problem of one asset item, `max_bytes` its `documents.assets.max-bytes`.
pub fn problems(item: &Map<String, Value>, max_bytes: u64) -> Vec<FieldError> {
    let Some(content) = item.get("content").and_then(Value::as_str) else {
        return Vec::new();
    };
    // Checked on the encoded length first, so a huge value is never decoded.
    if decoded_len(content) > max_bytes {
        return vec![too_large(
            format!("The image is larger than {max_bytes} bytes"),
            max_bytes,
        )];
    }
    let Ok(bytes) = STANDARD.decode(content) else {
        return vec![FieldError::new("content", "format", "content is no standard base64")];
    };
    let Some((format, width, height)) = sniff(&bytes) else {
        return vec![FieldError::new(
            "content",
            ASSET_TYPE,
            "A document asset is a PNG or JPEG image",
        )];
    };
    let mut errors = Vec::new();
    if item.get("mediaType").and_then(Value::as_str) != Some(format.media_type()) {
        errors.push(FieldError::new(
            "content",
            ASSET_TYPE,
            format!("The bytes are {}, not the mediaType", format.media_type()),
        ));
    }
    if width == 0 || height == 0 || width > MAX_PIXELS || height > MAX_PIXELS {
        errors.push(too_large(
            format!("The image is {width} by {height} pixels; at most {MAX_PIXELS} by {MAX_PIXELS}"),
            u64::from(MAX_PIXELS),
        ));
    }
    errors
}

/// The decoded sizes of the assets `keys` names in `tx`'s tenant; `None` for a key no item has.
///
/// # Errors
/// A database error.
pub async fn sizes(
    registry: &SystemCollectionRegistry,
    tx: &mut Tx<'_, '_>,
    keys: &BTreeSet<String>,
) -> Result<BTreeMap<String, Option<u64>>, WriteError> {
    let mut sizes = BTreeMap::new();
    if keys.is_empty() {
        return Ok(sizes);
    }
    let assets = registry
        .get(ASSETS)
        .ok_or_else(|| WriteError::Internal("the document-assets collection is missing".into()))?;
    for key in keys {
        let found = store::find_by(tx, assets, "key", &json!(key)).await?;
        let size = found
            .first()
            .and_then(|row| row.get("content"))
            .and_then(Value::as_str)
            .map(decoded_len);
        sizes.insert(key.clone(), size);
    }
    Ok(sizes)
}

/// The save check of `document-assets`.
pub struct Rules(Settings);

impl std::fmt::Debug for Rules {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Rules").finish_non_exhaustive()
    }
}

impl Rules {
    /// The check, reading `settings`.
    pub fn new(settings: &Settings) -> Self {
        Self(settings.clone())
    }
}

impl ValidatorHook for Rules {
    fn validate<'a>(
        &'a self,
        _context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        _before: Option<&'a Record>,
        after: &'a Record,
    ) -> BoxFuture<'a, Result<Vec<FieldError>, WriteError>> {
        async move {
            let tenant = tx
                .tenant()
                .ok_or_else(|| WriteError::Internal("a document asset is written for a tenant".into()))?;
            let view = self
                .0
                .tenant(tenant)
                .await
                .map_err(|e| WriteError::Internal(e.to_string()))?;
            Ok(problems(after, view.u64_or(MAX_BYTES, MAX_BYTES_DEFAULT)))
        }
        .boxed()
    }

    fn reads(&self, _collection: &Collection) -> Vec<StoredRead> {
        Vec::new()
    }
}

#[cfg(test)]
mod tests;
