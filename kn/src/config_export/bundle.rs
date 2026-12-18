//! Bundles (spec p2/36; kn-protocol `schemas/config/bundle.v1.schema.json`, README → Bundles):
//! `kn config bundle pack` writes one, and `kn config plan` and `apply --bundle` read one into the
//! `files` and `bundle` members of a request. The server never receives an archive.
//!
//! A bundle is a gzip-compressed POSIX ustar of regular files only: `bundle.json`, a sealed tree
//! under `tree/` and seed records under `seed/<collection>/k~<key>.json`. A pack is
//! deterministic: entries sorted by path bytes, mode 0644, uid, gid and mtime zero, gzip with no
//! name, time zero and OS 255. kn-protocol's vectors fix the uncompressed tar. A path no ustar
//! name and prefix can hold comes in a pax extended header (type `x`) before its entry, whose one
//! record is `path`.
//!
//! Reading stops at the first entry that is not a regular file, a path outside those three
//! places, a duplicate, or past [`MAX_FILES`] entries or [`MAX_UNPACKED_BYTES`] unpacked bytes,
//! before more is decompressed.

use std::collections::BTreeSet;
use std::fs;
use std::io::{Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::Args;
use core_config_tree::{TreeFile, path};
use flate2::{Compression, GzBuilder, read::GzDecoder};
use serde_json::{Map, Value, json};

use super::ConfigFailure;

/// `bundle.max-unpacked-bytes`'s default: the client cannot read platform settings unsigned.
pub(super) const MAX_UNPACKED_BYTES: u64 = 33_554_432;
/// `bundle.max-files`'s default.
pub(super) const MAX_FILES: usize = 40_000;
/// The archive itself is never larger than what it unpacks to, give or take the gzip frame.
const MAX_ARCHIVE_BYTES: u64 = MAX_UNPACKED_BYTES + 65_536;

const MANIFEST: &str = "bundle.json";
const TREE: &str = "tree/";
const SEED: &str = "seed/";
const TREE_MANIFEST: &str = "config-tree.json";
const GIT_DIRECTORY: &str = ".git";
const BLOCK: usize = 512;
/// The name of a pax extended header a pack writes.
const PAX_NAME: &str = "PaxHeader";
/// The largest pax extended header a reader takes: one `path` record of a long path.
const MAX_PAX_BYTES: usize = 8_192 + 32;

fn refused(detail: impl Into<String>) -> ConfigFailure {
    ConfigFailure::Local(detail.into())
}

/// `kn config bundle …`.
#[derive(Debug, Clone, PartialEq, Eq, clap::Subcommand)]
pub enum BundleCommand {
    /// Pack an exported tree and its `seed/` folder into a bundle, deterministically.
    Pack(PackArgs),
}

/// `kn config bundle pack`.
#[derive(Debug, Clone, PartialEq, Eq, Args)]
pub struct PackArgs {
    /// A sealed tree (`kn config export`), with seed records in its `seed/` folder.
    #[arg(long)]
    pub dir: PathBuf,
    /// The bundle's name: provenance `bundle:<name>`.
    #[arg(long)]
    pub name: String,
    /// The bundle's semantic version.
    #[arg(long)]
    pub version: String,
    /// The title; the name when omitted.
    #[arg(long)]
    pub title: Option<String>,
    /// A description.
    #[arg(long)]
    pub description: Option<String>,
    /// The platform version requirement, as Cargo reads one.
    #[arg(long)]
    pub requires_platform: Option<String>,
    /// A bundle that must be installed first, `NAME=VERSION`.
    #[arg(long = "requires-bundle", value_parser = parse_required)]
    pub requires_bundles: Vec<(String, String)>,
    /// The bundle file to create; it must not exist.
    #[arg(long)]
    pub out: PathBuf,
}

fn parse_required(value: &str) -> Result<(String, String), String> {
    match value.split_once('=') {
        Some((name, version)) if !name.is_empty() && !version.is_empty() => Ok((name.to_owned(), version.to_owned())),
        _ => Err("expected NAME=VERSION".to_owned()),
    }
}

impl BundleCommand {
    pub(super) fn run(&self) -> ExitCode {
        match self {
            Self::Pack(args) => match pack(args) {
                Ok(entries) => {
                    // The file is written: a closed stdout changes nothing about it.
                    let _ = writeln!(std::io::stdout(), "packed {entries} files to {}", args.out.display());
                    ExitCode::SUCCESS
                }
                Err(failure) => {
                    eprintln!("kn config bundle pack: {failure}");
                    ExitCode::FAILURE
                }
            },
        }
    }
}

/// `value` with every object's members in key order, whatever map serde_json was built with.
fn canonical(value: &Value) -> Value {
    match value {
        Value::Object(map) => {
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort();
            let mut sorted = Map::new();
            for key in keys {
                if let Some(member) = map.get(key) {
                    sorted.insert(key.clone(), canonical(member));
                }
            }
            Value::Object(sorted)
        }
        Value::Array(items) => Value::Array(items.iter().map(canonical).collect()),
        other => other.clone(),
    }
}

/// `bundle.json` as a pack writes it: canonical pretty JSON and a final newline.
pub(super) fn manifest_file(manifest: &Value) -> Result<String, ConfigFailure> {
    let text =
        serde_json::to_string_pretty(&canonical(manifest)).map_err(|_| refused("the manifest does not serialize"))?;
    Ok(format!("{text}\n"))
}

fn manifest_of(args: &PackArgs) -> Value {
    let mut requires = Map::new();
    if let Some(platform) = &args.requires_platform {
        requires.insert("platform".to_owned(), json!(platform));
    }
    if !args.requires_bundles.is_empty() {
        let bundles: Vec<Value> = args
            .requires_bundles
            .iter()
            .map(|(name, version)| json!({"name": name, "version": version}))
            .collect();
        requires.insert("bundles".to_owned(), json!(bundles));
    }
    let mut manifest = json!({
        "formatVersion": 1,
        "name": args.name,
        "version": args.version,
        "title": args.title.as_deref().unwrap_or(&args.name),
        "requires": requires,
    });
    if let Some(description) = &args.description {
        manifest["description"] = json!(description);
    }
    manifest
}

fn pack(args: &PackArgs) -> Result<usize, ConfigFailure> {
    let manifest = manifest_of(args);
    check_manifest(&manifest)?;
    let mut files = vec![TreeFile {
        path: MANIFEST.to_owned(),
        content: manifest_file(&manifest)?,
    }];
    let mut sealed = false;
    for file in walk(&args.dir)? {
        if let Some(rest) = file.path.strip_prefix(SEED) {
            seed_record(rest, &file.content)?;
            files.push(file);
        } else {
            sealed |= file.path == TREE_MANIFEST;
            path::check_relative(&file.path).map_err(|_| refused(format!("{} is not a tree path", file.path)))?;
            files.push(TreeFile {
                path: format!("{TREE}{}", file.path),
                content: file.content,
            });
        }
    }
    if !sealed {
        return Err(refused(format!(
            "the directory holds no {TREE_MANIFEST}: pack an exported, sealed tree"
        )));
    }
    if files.len() > MAX_FILES {
        return Err(refused("the bundle holds too many files"));
    }
    let archive = gzip(&tar(&files))?;
    write_new(&args.out, &archive)?;
    Ok(files.len())
}

/// The regular files below `dir`, relative, sorted; a symlink or any other kind refuses.
fn walk(dir: &Path) -> Result<Vec<TreeFile>, ConfigFailure> {
    let unreadable = || refused("the directory cannot be read");
    let root = fs::symlink_metadata(dir).map_err(|_| unreadable())?;
    if !root.is_dir() {
        return Err(refused("the directory is not a directory"));
    }
    let mut files = Vec::new();
    let mut total = 0_u64;
    let mut pending: Vec<(PathBuf, String)> = vec![(dir.to_owned(), String::new())];
    while let Some((directory, prefix)) = pending.pop() {
        for entry in fs::read_dir(&directory).map_err(|_| unreadable())? {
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
            } else if !kind.is_file() {
                return Err(refused(format!("{relative} is not a regular file")));
            } else {
                let content =
                    fs::read_to_string(entry.path()).map_err(|_| refused(format!("{relative} is not UTF-8")))?;
                total += content.len() as u64;
                if total > MAX_UNPACKED_BYTES || files.len() >= MAX_FILES {
                    return Err(refused("the directory is too large for a bundle"));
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

fn write_new(out: &Path, bytes: &[u8]) -> Result<(), ConfigFailure> {
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(out)
        .map_err(|_| refused("the bundle file exists or cannot be created"))?;
    file.write_all(bytes)
        .and_then(|()| file.sync_all())
        .map_err(|_| refused("the bundle file cannot be written"))
}

// ---- The container ---------------------------------------------------------------------------

fn octal(block: &mut [u8], at: usize, width: usize, value: u64) {
    let text = format!("{value:0digits$o}\0", digits = width - 1);
    if let Some(field) = block.get_mut(at..at + width) {
        field.copy_from_slice(text.as_bytes());
    }
}

fn put(block: &mut [u8], at: usize, bytes: &[u8]) {
    if let Some(field) = block.get_mut(at..at + bytes.len()) {
        field.copy_from_slice(bytes);
    }
}

/// The ustar prefix and name of `bytes`, or `None` when no split at a `/` fits.
fn split(bytes: &[u8]) -> Option<(&[u8], &[u8])> {
    if bytes.len() <= 100 {
        return Some((&[][..], bytes));
    }
    let window = bytes.get(..bytes.len().min(156)).unwrap_or(bytes);
    let cut = window.iter().rposition(|b| *b == b'/').filter(|c| *c > 0)?;
    if bytes.len() - cut - 1 > 100 {
        return None;
    }
    Some((
        bytes.get(..cut).unwrap_or_default(),
        bytes.get(cut + 1..).unwrap_or_default(),
    ))
}

/// The pax record `<length> path=<path>\n`, its length counting itself.
fn pax_path(path: &str) -> Vec<u8> {
    let base = " path=".len() + path.len() + 1;
    let mut length = base + 1;
    while length.to_string().len() + base != length {
        length += 1;
    }
    format!("{length} path={path}\n").into_bytes()
}

fn header(name: &str, size: usize, kind: u8) -> [u8; BLOCK] {
    let bytes = name.as_bytes();
    // A path no split holds keeps its first 100 bytes here; its pax record has it whole.
    let (prefix, leaf) = split(bytes).unwrap_or((&[][..], bytes.get(..100).unwrap_or(bytes)));
    let mut block = [0_u8; BLOCK];
    put(&mut block, 0, leaf);
    octal(&mut block, 100, 8, 0o644);
    octal(&mut block, 108, 8, 0);
    octal(&mut block, 116, 8, 0);
    octal(&mut block, 124, 12, size as u64);
    octal(&mut block, 136, 12, 0);
    put(&mut block, 148, b"        ");
    put(&mut block, 156, &[kind]);
    put(&mut block, 257, b"ustar\0");
    put(&mut block, 263, b"00");
    octal(&mut block, 329, 8, 0);
    octal(&mut block, 337, 8, 0);
    put(&mut block, 345, prefix);
    let sum: u32 = block.iter().map(|b| u32::from(*b)).sum();
    put(&mut block, 148, format!("{sum:06o}\0 ").as_bytes());
    block
}

/// The ustar a pack writes before gzip: regular files sorted by path bytes, two zero blocks; a
/// path longer than ustar holds gets a pax `path` record before its entry.
pub(super) fn tar(files: &[TreeFile]) -> Vec<u8> {
    let mut sorted: Vec<&TreeFile> = files.iter().collect();
    sorted.sort_by(|a, b| a.path.as_bytes().cmp(b.path.as_bytes()));
    let mut out = Vec::new();
    fn entry(out: &mut Vec<u8>, name: &str, kind: u8, content: &[u8]) {
        out.extend_from_slice(&header(name, content.len(), kind));
        out.extend_from_slice(content);
        out.resize(out.len() + (BLOCK - content.len() % BLOCK) % BLOCK, 0);
    }
    for file in sorted {
        if split(file.path.as_bytes()).is_none() {
            entry(&mut out, PAX_NAME, b'x', &pax_path(&file.path));
        }
        entry(&mut out, &file.path, b'0', file.content.as_bytes());
    }
    out.resize(out.len() + 2 * BLOCK, 0);
    out
}

fn gzip(tar: &[u8]) -> Result<Vec<u8>, ConfigFailure> {
    let failed = |_| refused("the bundle cannot be compressed");
    let mut encoder = GzBuilder::new()
        .mtime(0)
        .operating_system(255)
        .write(Vec::new(), Compression::default());
    encoder.write_all(tar).map_err(failed)?;
    encoder.finish().map_err(failed)
}

fn field(block: &[u8], at: usize, width: usize) -> &[u8] {
    let raw = block.get(at..at + width).unwrap_or_default();
    let end = raw.iter().position(|b| *b == 0).unwrap_or(raw.len());
    raw.get(..end).unwrap_or_default()
}

fn parse_octal(raw: &[u8]) -> Option<u64> {
    let text = std::str::from_utf8(raw).ok()?.trim_matches(|c| c == ' ' || c == '\0');
    u64::from_str_radix(text, 8).ok()
}

/// The path of a pax extended header's records: `path` is the one record a bundle may hold.
fn pax_records(content: &[u8]) -> Result<String, ConfigFailure> {
    let bad = || refused("the bundle has an unsupported pax header");
    let mut path = None;
    let mut rest = content;
    while !rest.is_empty() {
        // A record is `<length> <key>=<value>\n`, its decimal length counting every byte of it.
        let space = rest.iter().position(|b| *b == b' ').ok_or_else(bad)?;
        let digits = std::str::from_utf8(rest.get(..space).unwrap_or_default()).map_err(|_| bad())?;
        if digits.is_empty() || digits.len() > 6 || digits.starts_with('0') {
            return Err(bad());
        }
        let length: usize = digits.parse().map_err(|_| bad())?;
        let record = rest
            .get(..length)
            .filter(|r| r.last() == Some(&b'\n'))
            .ok_or_else(bad)?;
        let pair = record.get(space + 1..length - 1).ok_or_else(bad)?;
        let value = pair.strip_prefix(b"path=").ok_or_else(bad)?;
        if path.is_some() {
            return Err(bad());
        }
        path = Some(String::from_utf8(value.to_vec()).map_err(|_| bad())?);
        rest = rest.get(length..).unwrap_or_default();
    }
    path.filter(|p| !p.is_empty()).ok_or_else(bad)
}

/// The regular files of an uncompressed ustar, refusing every other kind of entry.
fn untar(bytes: &[u8]) -> Result<Vec<(String, Vec<u8>)>, ConfigFailure> {
    let malformed = || refused("the bundle is not a ustar archive");
    let mut entries = Vec::new();
    let mut pax: Option<String> = None;
    let mut at = 0;
    loop {
        let block = bytes.get(at..at + BLOCK).ok_or_else(malformed)?;
        if block.iter().all(|b| *b == 0) {
            if pax.is_some() {
                return Err(malformed());
            }
            return Ok(entries);
        }
        let stored = parse_octal(field(block, 148, 8)).ok_or_else(malformed)?;
        let sum: u64 = block
            .iter()
            .enumerate()
            .map(|(i, b)| if (148..156).contains(&i) { 32 } else { u64::from(*b) })
            .sum();
        if stored != sum || field(block, 257, 6) != b"ustar" {
            return Err(malformed());
        }
        let kind = block.get(156).copied().unwrap_or(0);
        let size =
            usize::try_from(parse_octal(field(block, 124, 12)).ok_or_else(malformed)?).map_err(|_| malformed())?;
        let start = at + BLOCK;
        let content = bytes.get(start..start + size).ok_or_else(malformed)?;
        if kind == b'x' {
            // A pax extended header: its `path` names the next entry, a regular file.
            if pax.is_some() || size > MAX_PAX_BYTES {
                return Err(malformed());
            }
            pax = Some(pax_records(content)?);
            at = start + size.div_ceil(BLOCK) * BLOCK;
            continue;
        }
        let name = match pax.take() {
            Some(path) => path,
            None => {
                let name = String::from_utf8(field(block, 0, 100).to_vec()).map_err(|_| malformed())?;
                let prefix = String::from_utf8(field(block, 345, 155).to_vec()).map_err(|_| malformed())?;
                if prefix.is_empty() {
                    name
                } else {
                    format!("{prefix}/{name}")
                }
            }
        };
        if kind != b'0' && kind != 0 {
            return Err(refused(format!("{name} is not a regular file")));
        }
        entries.push((name, content.to_vec()));
        if entries.len() > MAX_FILES {
            return Err(refused("the bundle holds too many files"));
        }
        at = start + size.div_ceil(BLOCK) * BLOCK;
    }
}

/// Decompresses at most [`MAX_UNPACKED_BYTES`]: a larger stream stops there.
fn gunzip(archive: &[u8]) -> Result<Vec<u8>, ConfigFailure> {
    let mut out = Vec::new();
    GzDecoder::new(archive)
        .take(MAX_UNPACKED_BYTES + 1)
        .read_to_end(&mut out)
        .map_err(|_| refused("the bundle is not gzip"))?;
    if out.len() as u64 > MAX_UNPACKED_BYTES {
        return Err(refused("the bundle unpacks past its size limit"));
    }
    Ok(out)
}

// ---- Reading ---------------------------------------------------------------------------------

/// What a request sends of a bundle.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Read {
    /// The tree's files, `tree/` stripped.
    pub files: Vec<TreeFile>,
    /// The `bundle` member: `{manifest, seed}`.
    pub bundle: Value,
}

/// The manifest's closed shape (R2): the server checks it again.
fn check_manifest(manifest: &Value) -> Result<(), ConfigFailure> {
    let object = manifest
        .as_object()
        .ok_or_else(|| refused("bundle.json is not an object"))?;
    let known = ["formatVersion", "name", "version", "title", "description", "requires"];
    if let Some(unknown) = object.keys().find(|k| !known.contains(&k.as_str())) {
        return Err(refused(format!("bundle.json has the unknown member {unknown}")));
    }
    let name_ok = manifest["name"].as_str().is_some_and(|name| {
        let mut chars = name.chars();
        chars.next().is_some_and(|c| c.is_ascii_lowercase())
            && name.len() <= 63
            && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
    });
    if manifest["formatVersion"] != 1
        || !name_ok
        || !manifest["version"].is_string()
        || !manifest["requires"].is_object()
    {
        return Err(refused("bundle.json is not a version 1 manifest"));
    }
    Ok(())
}

/// One seed file, `<collection>/k~<key>.json` below `seed/`, as a request's seed record.
fn seed_record(relative: &str, content: &str) -> Result<Value, ConfigFailure> {
    let bad = || refused(format!("seed/{relative} is not a seed record"));
    let (collection, file) = relative.split_once('/').ok_or_else(bad)?;
    let key = file
        .strip_prefix("k~")
        .and_then(|f| f.strip_suffix(".json"))
        .ok_or_else(bad)?;
    let collection_ok = collection.chars().next().is_some_and(|c| c.is_ascii_lowercase())
        && collection.len() <= 63
        && collection
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '-');
    let key_ok = key
        .chars()
        .next()
        .is_some_and(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
        && key.len() <= 180
        && key
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_');
    if !collection_ok || !key_ok {
        return Err(bad());
    }
    let Ok(Value::Object(mut record)) = serde_json::from_str::<Value>(content) else {
        return Err(bad());
    };
    if record
        .keys()
        .any(|k| !["key", "attributes", "relationships"].contains(&k.as_str()))
        || record.get("key").and_then(Value::as_str) != Some(key)
        || !record.get("attributes").is_some_and(Value::is_object)
    {
        return Err(bad());
    }
    record.insert("collection".to_owned(), json!(collection));
    Ok(Value::Object(record))
}

/// Reads bundle file `file` for environment `environment`: the tree with only that overlay, and
/// the seed records unless `no_seed`.
pub(super) fn read(file: &Path, environment: &str, no_seed: bool) -> Result<Read, ConfigFailure> {
    let overlay = path::environment(environment).map_err(|_| refused("the environment is not a label"))?;
    let unreadable = || refused("the bundle file cannot be read");
    let size = fs::symlink_metadata(file).map_err(|_| unreadable())?;
    if !size.is_file() || size.len() > MAX_ARCHIVE_BYTES {
        return Err(refused("the bundle file is not a regular file of a bundle's size"));
    }
    let archive = fs::read(file).map_err(|_| unreadable())?;
    unpack(&archive, &overlay, no_seed)
}

/// The request members of an archive's bytes (see [`read`]).
pub(super) fn unpack(archive: &[u8], overlay: &str, no_seed: bool) -> Result<Read, ConfigFailure> {
    let mut seen = BTreeSet::new();
    let mut manifest = None;
    let mut files = Vec::new();
    let mut seed = Vec::new();
    for (name, bytes) in untar(&gunzip(archive)?)? {
        if !seen.insert(name.clone()) {
            return Err(refused(format!("{name} is in the bundle twice")));
        }
        let content = String::from_utf8(bytes).map_err(|_| refused(format!("{name} is not UTF-8")))?;
        if name == MANIFEST {
            manifest = Some(serde_json::from_str::<Value>(&content).map_err(|_| refused("bundle.json is not JSON"))?);
        } else if let Some(relative) = name.strip_prefix(TREE) {
            path::check_relative(relative).map_err(|_| refused(format!("{name} leaves the tree")))?;
            if !relative.starts_with("environments/") || relative == overlay {
                files.push(TreeFile {
                    path: relative.to_owned(),
                    content,
                });
            }
        } else if let Some(relative) = name.strip_prefix(SEED) {
            path::check_relative(relative).map_err(|_| refused(format!("{name} leaves the bundle")))?;
            let record = seed_record(relative, &content)?;
            if !no_seed {
                seed.push(record);
            }
        } else {
            return Err(refused(format!("{name} has no place in a bundle")));
        }
    }
    let manifest = manifest.ok_or_else(|| refused("the bundle has no bundle.json"))?;
    check_manifest(&manifest)?;
    if !files.iter().any(|f| f.path == TREE_MANIFEST) {
        return Err(refused("the bundle's tree is not sealed"));
    }
    files.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(Read {
        files,
        bundle: json!({"manifest": manifest, "seed": seed}),
    })
}

#[cfg(test)]
mod tests;
