//! The save check of `document-templates` (kn-dev spec p6/12 C5, C6), on every write path
//! (create, update, revert, plan apply, bundle and package apply), as a core-metadata validator.
//!
//! The check reads the full collection metadata, never the saving admin's view of it, so two
//! admins with different field visibility save the same template alike. In order:
//!
//! 1. **The shape**: each `JSON` attribute against kn-protocol's `document-template.v1` (a write
//!    through the API checks no `JSON` field's `schema`, so the save check does).
//! 2. **The root collection**: a tenant's own collection of kind `data`
//!    (`documentCollectionNotAllowed`); an unknown name is the reference guard's `reference`.
//! 3. **The size**: at most `documents.templates.max-blocks` nodes and depth 16
//!    (`documentTooComplex`, `meta.reason` `blocks` or `depth`); a `grid`'s rows and cells are nodes
//!    too (spec p6/18 R10).
//!    **The grids** (spec p6/18 R2): each one's cells, spans counted, cover its columns exactly
//!    (`documentGridInvalid`, `meta.reason` `gap`, `overlap` or `span`).
//! 4. **Every path** (C5): each hop a to-one reference field or a to-many inverse name; outside a
//!    table every hop is to-one, a table's `source` ends in exactly one to-many hop, and a cell's
//!    path starts at the row and is to-one only (`documentPathUnknown`, `documentPathNotAllowed`);
//!    at most `query.include.max-depth` hops and `query.include.max-paths` include paths.
//! 5. **Every value**: a `field` inline's type is mergeable (`documentFieldNotMergeable`; an
//!    encrypted field, or a formula or rollup whose dependencies reach one, with `meta.reason`
//!    `protected`), its `format` fits the type (`documentFormatInvalid`), a `richText` path is a
//!    `RICH_TEXT` field, and each condition's operator applies to its field
//!    (`documentConditionInvalid`), a `checkbox`'s `when` included.
//! 6. **The assets** (C9): each key names a `document-assets` item (`reference`), at most
//!    `documents.templates.max-assets` distinct ones whose decoded bytes total at most
//!    `documents.templates.max-asset-bytes`; and the render input (the template, its assets, its
//!    fonts and `documents.max-data-bytes`) fits `wasm.render.max-input-bytes` (`inputBytes`).
//!
//! Every error points at the offending member (`/data/attributes/body/0/content/1/path`).

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use core_catalogs::StorageType;
use core_catalogs::filter::Operator;
use core_metadata::hooks::{DeleteGuard, HookContext, HooksBuilder, StoredRead, ValidatorHook};
use core_metadata::store::{self, Record, Tx};
use core_metadata::{FieldError, WriteError};
use core_model::{Collection, Field, SystemCollectionRegistry, ToMany};
use futures::FutureExt as _;
use futures::future::BoxFuture;
use kn_settings::{Settings, View};
use serde_json::{Map, Value, json};

use crate::assets;

/// The config type.
pub const TEMPLATES: &str = "document-templates";
/// The validator binding name.
pub const NAME: &str = "document-template";
/// kn-protocol's template schema.
pub const SCHEMA: &str = "https://schemas.kelta.io/kn-protocol/schemas/documents/document-template.v1.schema.json";

/// `400`: a path names no field or relationship.
pub const PATH_UNKNOWN: &str = "documentPathUnknown";
/// `400`: a to-many hop outside a table, a cell path that is not to-one, a source that does not
/// end in one to-many hop, or a path past the include limits.
pub const PATH_NOT_ALLOWED: &str = "documentPathNotAllowed";
/// `400`: a field whose type or protection no document may show.
pub const FIELD_NOT_MERGEABLE: &str = "documentFieldNotMergeable";
/// `400`: a `format` that does not fit the field's type.
pub const FORMAT_INVALID: &str = "documentFormatInvalid";
/// `400`: a condition operator or operand that does not fit the field's type.
pub const CONDITION_INVALID: &str = "documentConditionInvalid";
/// `400`: past a size limit; `meta.reason` and `meta.limit`.
pub const TOO_COMPLEX: &str = "documentTooComplex";
/// `400`: a root collection that is not a tenant collection of kind `data`.
pub const COLLECTION_NOT_ALLOWED: &str = "documentCollectionNotAllowed";
/// `400`: a grid whose cells do not cover its columns exactly; `meta.reason` (spec p6/18 R2).
pub const GRID_INVALID: &str = "documentGridInvalid";
/// The reference guard's code: an asset key that names no item.
pub const REFERENCE: &str = "reference";

/// `documents.templates.max-blocks`.
pub const MAX_BLOCKS: &str = "documents.templates.max-blocks";
/// `documents.templates.max-assets`.
pub const MAX_ASSETS: &str = "documents.templates.max-assets";
/// `documents.templates.max-asset-bytes`.
pub const MAX_ASSET_BYTES: &str = "documents.templates.max-asset-bytes";
/// `documents.max-data-bytes`.
pub const MAX_DATA_BYTES: &str = "documents.max-data-bytes";
/// `query.include.max-depth` (spec p2/03).
pub const INCLUDE_MAX_DEPTH: &str = "query.include.max-depth";
/// `query.include.max-paths` (spec p2/03).
pub const INCLUDE_MAX_PATHS: &str = "query.include.max-paths";
/// The deepest block tree (C6).
pub const MAX_DEPTH: usize = 16;
/// The render request's fixed overhead past the template, its assets, its fonts and its data:
/// the WIT records' framing and the resolved page setup (C6 `inputBytes`).
pub const REQUEST_OVERHEAD_BYTES: u64 = 65_536;

/// The `JSON` attributes and where kn-protocol's schema defines each.
const SHAPES: [(&str, &str); 9] = [
    ("fileName", "#/$defs/fileName"),
    ("locale", "#/$defs/locale"),
    ("timeZone", "#/$defs/timeZone"),
    ("page", "#/$defs/page"),
    ("style", "#/$defs/style"),
    ("header", "#/$defs/blocks"),
    ("footer", "#/$defs/blocks"),
    ("firstPage", "#/$defs/firstPage"),
    ("body", "#/properties/body"),
];

/// The field types no document shows (C6).
pub(crate) const NOT_MERGEABLE: [&str; 4] = ["JSON", "ARRAY", "GEOLOCATION", "ENTITLEMENTS"];

/// The limits one check reads, from the tenant's settings.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    /// `documents.templates.max-blocks`.
    pub max_blocks: u64,
    /// `documents.templates.max-assets`.
    pub max_assets: u64,
    /// `documents.templates.max-asset-bytes`.
    pub max_asset_bytes: u64,
    /// `query.include.max-depth`.
    pub include_depth: u64,
    /// `query.include.max-paths`.
    pub include_paths: u64,
    /// `documents.max-data-bytes`.
    pub max_data_bytes: u64,
    /// `wasm.render.max-input-bytes`.
    pub max_input_bytes: u64,
}

impl Default for Limits {
    /// The seeded defaults.
    fn default() -> Self {
        Self {
            max_blocks: 2000,
            max_assets: 20,
            max_asset_bytes: 8_388_608,
            include_depth: 3,
            include_paths: 10,
            max_data_bytes: 4_194_304,
            max_input_bytes: 16_777_216,
        }
    }
}

impl Limits {
    /// The limits of `view`, each falling back to its seeded default.
    pub fn of(view: &View) -> Self {
        let d = Self::default();
        Self {
            max_blocks: view.u64_or(MAX_BLOCKS, d.max_blocks),
            max_assets: view.u64_or(MAX_ASSETS, d.max_assets),
            max_asset_bytes: view.u64_or(MAX_ASSET_BYTES, d.max_asset_bytes),
            include_depth: view.u64_or(INCLUDE_MAX_DEPTH, d.include_depth),
            include_paths: view.u64_or(INCLUDE_MAX_PATHS, d.include_paths),
            max_data_bytes: view.u64_or(MAX_DATA_BYTES, d.max_data_bytes),
            max_input_bytes: crate::settings::render(view).max_input_bytes,
        }
    }
}

// ---- The tenant's collections ----------------------------------------------------------------

/// The collections a template's paths may reach: the tenant's own (the root's candidates) and
/// the system collections (a `createdBy` hop reaches `users`), with every to-many relationship.
#[derive(Clone, Debug, Default)]
pub struct Model {
    collections: BTreeMap<String, Collection>,
    own: BTreeSet<String>,
    to_many: BTreeMap<String, Vec<ToMany>>,
}

impl Model {
    /// A model of `own` (the tenant's collections) beside `system`'s.
    pub fn new(system: &SystemCollectionRegistry, own: Vec<Collection>) -> Self {
        let mut collections: BTreeMap<String, Collection> = system
            .collections()
            .iter()
            .map(|c| (c.name().to_owned(), c.clone()))
            .collect();
        let names: BTreeSet<String> = own.iter().map(|c| c.name().to_owned()).collect();
        for collection in own {
            collections.insert(collection.name().to_owned(), collection);
        }
        let to_many = collections
            .keys()
            .map(|name| {
                let mut relations = core_model::registry::to_many_of(name, collections.values());
                relations.extend(collections[name].to_many.iter().cloned());
                relations.sort_by(|a, b| a.name.cmp(&b.name));
                relations.dedup_by(|a, b| a.name == b.name);
                (name.clone(), relations)
            })
            .collect();
        Self {
            collections,
            own: names,
            to_many,
        }
    }

    /// The tenant's collections in `tx`, resolved against `system`.
    ///
    /// # Errors
    /// A database error, or a definition that does not resolve.
    pub async fn load(system: &SystemCollectionRegistry, tx: &mut Tx<'_, '_>) -> Result<Self, WriteError> {
        let Tx::Tenant(tenant) = tx else {
            return Err(WriteError::Internal(
                "a document template is written in a tenant transaction".into(),
            ));
        };
        let own = core_storage::definition::load_all(tenant)
            .await?
            .iter()
            .map(|c| {
                c.resolve(system)
                    .map_err(|problems| WriteError::Internal(problems.join("; ")))
            })
            .collect::<Result<Vec<_>, _>>()?;
        Ok(Self::new(system, own))
    }

    /// The collection `name`.
    pub fn get(&self, name: &str) -> Option<&Collection> {
        self.collections.get(name)
    }

    /// Whether `name` is one of the tenant's own collections (kind `data`).
    pub fn is_own(&self, name: &str) -> bool {
        self.own.contains(name)
    }

    fn to_many(&self, collection: &str, name: &str) -> Option<&ToMany> {
        self.to_many.get(collection)?.iter().find(|r| r.name == name)
    }
}

// ---- The tree walk ---------------------------------------------------------------------------

/// Where a path starts.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Start {
    /// The template's root record.
    Root,
    /// A table's row: the table's `source` pointer.
    Row(String),
}

/// What a path is used for.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Use {
    /// A `field` inline, with how it is shown.
    Field(Shown),
    /// A `richText` block.
    RichText,
    /// A condition leaf, with its operator and operand.
    Condition(String, Option<Value>),
    /// A table's `source`.
    Source,
    /// A table's `sort` path.
    Sort,
    /// A `locale` or `timeZone` field source.
    Setting,
}

/// How a value is shown: its `value-format.v1` and, for a boolean, its two words (spec p8/45 R16, R18).
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Shown {
    pub(crate) format: Option<Value>,
    pub(crate) labels: Option<Value>,
}

impl Shown {
    /// The `format` and `labels` of `node`, an inline or a form's field.
    pub(crate) fn of(node: &Value) -> Self {
        Self {
            format: node.get("format").cloned(),
            labels: node.get("labels").cloned(),
        }
    }
}

/// One path the template names.
#[derive(Clone, Debug)]
pub(crate) struct PathUse {
    /// The JSON pointer of the path value, under `/data/attributes`.
    pub(crate) pointer: String,
    pub(crate) path: String,
    pub(crate) start: Start,
    pub(crate) used: Use,
}

/// What a walk of the item finds.
#[derive(Clone, Debug, Default)]
struct Walked {
    nodes: u64,
    depth: usize,
    paths: Vec<PathUse>,
    /// `(pointer, key)` of every `image` block.
    assets: Vec<(String, String)>,
    /// `(pointer, format)` of every `generatedAt` inline that has one.
    generated: Vec<(String, Value)>,
    /// `(pointer, reason)` of the first cell or row of each grid that does not fit (p6/18 R2).
    grids: Vec<(String, &'static str)>,
}

impl Walked {
    fn of(item: &Map<String, Value>) -> Self {
        let mut walked = Self::default();
        for region in ["header", "body", "footer"] {
            if let Some(blocks) = item.get(region) {
                walked.blocks(blocks, region, &Start::Root, 1);
            }
        }
        if let Some(inlines) = item.get("fileName") {
            walked.inlines(inlines, "fileName", &Start::Root, 1);
        }
        for setting in ["locale", "timeZone"] {
            let Some(source) = item.get(setting) else { continue };
            if source.get("source").and_then(Value::as_str) == Some("field")
                && let Some(path) = source.get("field").and_then(Value::as_str)
            {
                walked.path(&format!("{setting}/field"), path, &Start::Root, Use::Setting);
            }
        }
        walked
    }

    fn node(&mut self, depth: usize) {
        self.nodes += 1;
        self.depth = self.depth.max(depth);
    }

    fn path(&mut self, pointer: &str, path: &str, start: &Start, used: Use) {
        self.paths.push(PathUse {
            pointer: pointer.to_owned(),
            path: path.to_owned(),
            start: start.clone(),
            used,
        });
    }

    fn blocks(&mut self, blocks: &Value, at: &str, start: &Start, depth: usize) {
        let Some(list) = blocks.as_array() else { return };
        for (index, block) in list.iter().enumerate() {
            self.block(block, &format!("{at}/{index}"), start, depth);
        }
    }

    fn inlines(&mut self, inlines: &Value, at: &str, start: &Start, depth: usize) {
        let Some(list) = inlines.as_array() else { return };
        for (index, inline) in list.iter().enumerate() {
            let at = format!("{at}/{index}");
            self.node(depth);
            match inline.get("type").and_then(Value::as_str) {
                Some("field") => {
                    if let Some(path) = inline.get("path").and_then(Value::as_str) {
                        self.path(&format!("{at}/path"), path, start, Use::Field(Shown::of(inline)));
                    }
                }
                Some("generatedAt") => {
                    if let Some(format) = inline.get("format") {
                        self.generated.push((format!("{at}/format"), format.clone()));
                    }
                }
                Some("checkbox") => {
                    if let Some(when) = inline.get("when") {
                        self.condition(when, &format!("{at}/when"), start, depth + 1);
                    }
                }
                _ => {}
            }
        }
    }

    fn condition(&mut self, condition: &Value, at: &str, start: &Start, depth: usize) {
        self.node(depth);
        for group in ["all", "any"] {
            if let Some(list) = condition.get(group).and_then(Value::as_array) {
                for (index, child) in list.iter().enumerate() {
                    self.condition(child, &format!("{at}/{group}/{index}"), start, depth + 1);
                }
                return;
            }
        }
        if let Some(child) = condition.get("not") {
            self.condition(child, &format!("{at}/not"), start, depth + 1);
            return;
        }
        if let (Some(path), Some(op)) = (
            condition.get("path").and_then(Value::as_str),
            condition.get("op").and_then(Value::as_str),
        ) {
            let used = Use::Condition(op.to_owned(), condition.get("value").cloned());
            self.path(&format!("{at}/path"), path, start, used);
        }
    }

    fn block(&mut self, block: &Value, at: &str, start: &Start, depth: usize) {
        self.node(depth);
        let child = depth + 1;
        match block.get("type").and_then(Value::as_str) {
            Some("heading" | "paragraph") => {
                if let Some(content) = block.get("content") {
                    self.inlines(content, &format!("{at}/content"), start, child);
                }
            }
            Some("list") => {
                for (index, item) in block
                    .get("items")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                    .enumerate()
                {
                    if let Some(content) = item.get("content") {
                        self.inlines(content, &format!("{at}/items/{index}/content"), start, child);
                    }
                }
            }
            Some("fields") => {
                for (index, row) in block
                    .get("rows")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                    .enumerate()
                {
                    for part in ["label", "value"] {
                        if let Some(inlines) = row.get(part) {
                            self.inlines(inlines, &format!("{at}/rows/{index}/{part}"), start, child);
                        }
                    }
                }
            }
            Some("table") => self.table(block, at, start, child),
            Some("grid") => self.grid(block, at, start, child),
            Some("columns") => {
                for (index, column) in block
                    .get("columns")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                    .enumerate()
                {
                    if let Some(blocks) = column.get("blocks") {
                        self.blocks(blocks, &format!("{at}/columns/{index}/blocks"), start, child);
                    }
                }
            }
            Some("image") => {
                if let Some(key) = block.get("asset").and_then(Value::as_str) {
                    self.assets.push((format!("{at}/asset"), key.to_owned()));
                }
            }
            Some("richText") => {
                if let Some(path) = block.get("path").and_then(Value::as_str) {
                    self.path(&format!("{at}/path"), path, start, Use::RichText);
                }
            }
            Some("if") => {
                if let Some(when) = block.get("when") {
                    self.condition(when, &format!("{at}/when"), start, child);
                }
                for branch in ["then", "else"] {
                    if let Some(blocks) = block.get(branch) {
                        self.blocks(blocks, &format!("{at}/{branch}"), start, child);
                    }
                }
            }
            _ => {}
        }
    }

    /// A static grid (spec p6/18): its rows and cells are nodes, and a cell's blocks start where
    /// the grid does.
    fn grid(&mut self, block: &Value, at: &str, start: &Start, depth: usize) {
        if let Some((pointer, reason)) = uncovered(block) {
            self.grids.push((format!("{at}{pointer}"), reason));
        }
        for (r, row) in members(block, "rows").enumerate() {
            self.node(depth);
            for (c, cell) in members(row, "cells").enumerate() {
                self.node(depth + 1);
                if let Some(blocks) = cell.get("blocks") {
                    self.blocks(blocks, &format!("{at}/rows/{r}/cells/{c}/blocks"), start, depth + 2);
                }
            }
        }
    }

    fn table(&mut self, block: &Value, at: &str, start: &Start, depth: usize) {
        let source_at = format!("{at}/source");
        if let Some(source) = block.get("source").and_then(Value::as_str) {
            self.path(&source_at, source, start, Use::Source);
        }
        let row = Start::Row(source_at);
        for (index, column) in block
            .get("columns")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .enumerate()
        {
            if let Some(header) = column.get("header") {
                self.inlines(header, &format!("{at}/columns/{index}/header"), start, depth);
            }
            if let Some(cell) = column.get("cell") {
                self.inlines(cell, &format!("{at}/columns/{index}/cell"), &row, depth);
            }
        }
        for (index, sort) in block
            .get("sort")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .enumerate()
        {
            if let Some(path) = sort.get("path").and_then(Value::as_str) {
                self.path(&format!("{at}/sort/{index}/path"), path, &row, Use::Sort);
            }
        }
        if let Some(condition) = block.get("where") {
            self.condition(condition, &format!("{at}/where"), &row, depth);
        }
        if let Some(empty) = block.get("empty") {
            self.inlines(empty, &format!("{at}/empty"), start, depth);
        }
        // Footer rows hold root fields such as totals (C12).
        for (r, footer) in block
            .get("footer")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .enumerate()
        {
            for (c, cell) in footer
                .get("cells")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .enumerate()
            {
                if let Some(content) = cell.get("content") {
                    self.inlines(content, &format!("{at}/footer/{r}/cells/{c}/content"), start, depth);
                }
            }
        }
    }
}

/// The items of `value`'s array `name`.
fn members<'v>(value: &'v Value, name: &str) -> impl Iterator<Item = &'v Value> {
    value.get(name).and_then(Value::as_array).into_iter().flatten()
}

/// Where a grid's cells do not cover its columns exactly, and why (spec p6/18 R2). Each cell
/// takes the first columns of its row that no cell above spans into, as the renderer places it.
fn uncovered(grid: &Value) -> Option<(String, &'static str)> {
    let columns = members(grid, "columns").count();
    let rows = members(grid, "rows").count();
    let mut covered = vec![vec![false; columns]; rows];
    for (y, row) in members(grid, "rows").enumerate() {
        for (i, cell) in members(row, "cells").enumerate() {
            let span = |name: &str| {
                let span = cell.get(name).and_then(Value::as_u64).unwrap_or(1);
                usize::try_from(span).unwrap_or(usize::MAX)
            };
            let (across, down) = (span("colSpan"), span("rowSpan"));
            let at = || format!("/rows/{y}/cells/{i}");
            let Some(x) = covered[y].iter().position(|taken| !taken) else {
                return Some((at(), "span"));
            };
            if across > columns - x || down > rows - y {
                return Some((at(), "span"));
            }
            let area = &mut covered[y..y + down];
            if area.iter().any(|row| row[x..x + across].contains(&true)) {
                return Some((at(), "overlap"));
            }
            for row in area {
                row[x..x + across].fill(true);
            }
        }
        if covered[y].contains(&false) {
            return Some((format!("/rows/{y}/cells"), "gap"));
        }
    }
    None
}

// ---- The checks ------------------------------------------------------------------------------

pub(crate) fn error(pointer: &str, code: &str, message: impl Into<String>) -> FieldError {
    FieldError::new(pointer, code, message)
}

pub(crate) fn too_complex(pointer: &str, reason: &str, limit: u64) -> FieldError {
    let mut meta = Map::new();
    meta.insert("reason".into(), json!(reason));
    meta.insert("limit".into(), json!(limit));
    error(
        pointer,
        TOO_COMPLEX,
        format!("The template is past its {reason} limit of {limit}"),
    )
    .with_meta(meta)
}

/// How a path ended.
pub(crate) enum End<'m> {
    /// At a field of a collection.
    Field(&'m Collection, &'m Field),
    /// At a to-one relationship (a reference field) with nothing after it.
    ToOne(&'m Collection, &'m Field),
    /// At a to-many relationship: its child collection.
    ToMany(&'m Collection),
}

/// A resolved path: where it ends and its hops (the include path's segments).
pub(crate) struct Resolved<'m> {
    pub(crate) end: End<'m>,
    pub(crate) hops: Vec<String>,
    /// `(collection, field)` of every field the path reads: each to-one hop's reference field,
    /// a to-many hop's child reference field, and the end.
    pub(crate) fields: Vec<(String, String)>,
}

/// Walks `path` from `start`. A to-many hop anywhere but the last segment is refused; whether
/// a to-many end is allowed is the caller's (only a table's `source` ends in one).
pub(crate) fn resolve<'m>(
    model: &'m Model,
    start: &'m Collection,
    path: &str,
) -> Result<Resolved<'m>, (&'static str, String)> {
    let segments: Vec<&str> = path.split('.').collect();
    let mut collection = start;
    let mut hops = Vec::new();
    let mut fields = Vec::new();
    for (index, segment) in segments.iter().enumerate() {
        let last = index + 1 == segments.len();
        if let Some(field) = collection.own_field(segment).filter(|f| !f.spec.server_only) {
            fields.push((collection.name().to_owned(), field.name().to_owned()));
            let target = field
                .relationship()
                .and(field.spec.reference.as_ref())
                .and_then(|r| r.collection.as_deref());
            match target {
                Some(_) if last => {
                    return Ok(Resolved {
                        end: End::ToOne(collection, field),
                        hops,
                        fields,
                    });
                }
                Some(target) => {
                    let Some(next) = model.get(target) else {
                        return Err((
                            PATH_UNKNOWN,
                            format!("'{segment}' reaches '{target}', which is not readable"),
                        ));
                    };
                    hops.push((*segment).to_owned());
                    collection = next;
                }
                None if last => {
                    return Ok(Resolved {
                        end: End::Field(collection, field),
                        hops,
                        fields,
                    });
                }
                None => {
                    return Err((
                        PATH_UNKNOWN,
                        format!("'{segment}' of '{}' is no relationship", collection.name()),
                    ));
                }
            }
        } else if let Some(relation) = model.to_many(collection.name(), segment) {
            let Some(child) = model.get(&relation.child) else {
                return Err((PATH_UNKNOWN, format!("'{segment}' reaches no readable collection")));
            };
            hops.push((*segment).to_owned());
            fields.push((relation.child.clone(), relation.field.clone()));
            if !last {
                return Err((
                    PATH_NOT_ALLOWED,
                    format!("'{segment}' is a to-many relationship: only a table's source may end in one"),
                ));
            }
            return Ok(Resolved {
                end: End::ToMany(child),
                hops,
                fields,
            });
        } else {
            return Err((
                PATH_UNKNOWN,
                format!("'{segment}' is no field or relationship of '{}'", collection.name()),
            ));
        }
    }
    Err((PATH_UNKNOWN, "an empty path".to_owned()))
}

/// Whether a document may never show `field` of `collection`: encrypted, secret, server-only, a
/// companion of an encrypted field, or a formula or rollup whose dependencies reach one (C6).
pub(crate) fn protected(model: &Model, collection: &Collection, field: &Field) -> bool {
    reaches(model, collection, field, |field| encrypted(field) || secret(field))
}

/// Whether a value of `field` is stored encrypted.
pub(crate) fn encrypted(field: &Field) -> bool {
    field.spec.encrypted
}

/// Whether a value of `field` is never served at all.
pub(crate) fn secret(field: &Field) -> bool {
    field.spec.server_only || field.spec.classification == Some(core_model::Classification::Secret)
}

/// Whether `field` of `collection` is, or is made from, a field `holds` is true for: itself, the
/// field it is a companion of, or a formula's or rollup's dependencies.
pub(crate) fn reaches(
    model: &Model,
    collection: &Collection,
    field: &Field,
    holds: impl Fn(&Field) -> bool + Copy,
) -> bool {
    let plain = |collection: &Collection, field: &Field| {
        holds(field)
            || field
                .companion_of
                .as_deref()
                .and_then(|owner| collection.field(owner))
                .is_some_and(holds)
    };
    if plain(collection, field) {
        return true;
    }
    if field.spec.formula.is_some() {
        let limits = core_formula::Limits {
            max_expression_bytes: 1_048_576,
            max_nesting: 512,
            ..core_formula::Limits::default()
        };
        // A formula that does not compile reads as protected: a save never trusts it. The others
        // compile without it (a collection compiles all or nothing).
        let plan = match core_metadata::formulas::CollectionFormulas::compile(collection, limits) {
            Ok(plan) => plan,
            Err(problems) => {
                if problems.iter().any(|p| p.field == field.name()) {
                    return true;
                }
                let mut rest = collection.clone();
                rest.fields.retain(|f| !problems.iter().any(|p| p.field == f.name()));
                match core_metadata::formulas::CollectionFormulas::compile(&rest, limits) {
                    Ok(plan) => plan,
                    Err(_) => return true,
                }
            }
        };
        return plan
            .closure_of(field.name())
            .iter()
            .filter_map(|name| collection.field(name))
            .any(|dependency| {
                plain(collection, dependency)
                    || dependency.spec.rollup.is_some() && reaches(model, collection, dependency, holds)
            });
    }
    if let Some(rollup) = &field.spec.rollup {
        let Some(child) = model.get(&rollup.child_collection) else {
            return true;
        };
        return rollup
            .field
            .as_deref()
            .and_then(|name| child.field(name))
            .is_some_and(|aggregated| reaches(model, child, aggregated, holds));
    }
    false
}

/// What a value of `field` is to the formatter (C12).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ValueKind {
    Number,
    Currency,
    Date,
    Datetime,
    Boolean,
    Text,
}

pub(crate) fn kind_of(field: &Field) -> ValueKind {
    match field.spec.type_key.as_str() {
        "MONEY" => return ValueKind::Currency,
        "PICKLIST" | "MULTI_PICKLIST" | "RICH_TEXT" => return ValueKind::Text,
        _ => {}
    }
    match field.storage() {
        StorageType::Integer | StorageType::Float | StorageType::Decimal => ValueKind::Number,
        StorageType::Date => ValueKind::Date,
        StorageType::Datetime => ValueKind::Datetime,
        StorageType::Boolean => ValueKind::Boolean,
        _ => ValueKind::Text,
    }
}

/// What of `shown` a value of `kind` does not take (C12; spec p8/45 R16, R18): each problem with its
/// member relative to the node, `""` for what is missing.
pub(crate) fn shown_problems(kind: ValueKind, shown: &Shown) -> Vec<(String, &'static str)> {
    let mut problems = Vec::new();
    match (kind, &shown.labels) {
        (ValueKind::Boolean, None) => {
            let at = if shown.format.is_some() { "format" } else { "" };
            problems.push((
                at.to_owned(),
                "A BOOLEAN field needs labels: a word for true and one for false",
            ));
        }
        (ValueKind::Boolean, Some(_)) | (_, None) => {}
        (_, Some(_)) => problems.push(("labels".to_owned(), "Only a BOOLEAN field takes labels")),
    }
    let Some(format) = &shown.format else { return problems };
    let format_kind = format.get("kind").and_then(Value::as_str).unwrap_or_default();
    let fits = match kind {
        ValueKind::Number => matches!(
            format_kind,
            "number" | "integer" | "percent" | "currency" | "unit" | "bytes" | "duration"
        ),
        ValueKind::Currency => matches!(format_kind, "number" | "integer" | "percent" | "currency"),
        ValueKind::Date => format_kind == "date",
        ValueKind::Datetime => matches!(format_kind, "date" | "datetime"),
        // A missing word is the one problem of a boolean.
        ValueKind::Boolean if shown.labels.is_none() => return problems,
        ValueKind::Boolean | ValueKind::Text => false,
    };
    if !fits {
        problems.push(("format".to_owned(), "The format does not fit the field's type"));
        return problems;
    }
    if kind == ValueKind::Number && format_kind == "currency" && format.get("currency").is_none() {
        problems.push((
            "format/currency".to_owned(),
            "A number shown as a currency names its currency",
        ));
    }
    problems.extend(member_problems(format));
    problems
}

/// The members of `format` that do not fit its kind, and `age`: paper has no "now".
fn member_problems(format: &Value) -> Vec<(String, &'static str)> {
    let mut problems: Vec<_> = core_metadata::value_format::problems(format)
        .into_iter()
        .map(|problem| (format!("format{}", problem.pointer), problem.detail))
        .collect();
    if format.get("age").is_some() {
        problems.push(("format/age".to_owned(), "A document has no age: it is read at any time"));
    }
    problems
}

/// The record API operator of a template operator (spec p2/03).
pub(crate) fn operator(op: &str) -> Option<Operator> {
    Some(match op {
        "eq" => Operator::Eq,
        "ne" => Operator::Neq,
        "gt" => Operator::Gt,
        "gte" => Operator::Gte,
        "lt" => Operator::Lt,
        "lte" => Operator::Lte,
        "in" => Operator::In,
        "isNull" | "isNotNull" => Operator::IsNull,
        "contains" => Operator::Contains,
        _ => return None,
    })
}

fn condition_problem(field: &Field, op: &str, value: Option<&Value>) -> Option<String> {
    let Some(operator) = operator(op) else {
        return Some(format!("'{op}' is no operator"));
    };
    if !operator.applies_to_field(field.storage(), field.config().many, field.entry.codec) {
        return Some(format!(
            "'{op}' does not apply to field '{}' of type {}",
            field.name(),
            field.spec.type_key
        ));
    }
    match (op, value) {
        ("isNull" | "isNotNull", Some(_)) => Some(format!("'{op}' takes no value")),
        ("isNull" | "isNotNull", None) => None,
        ("in", Some(Value::Array(values))) if !values.is_empty() => None,
        ("in", _) => Some("'in' takes a list of at least one value".to_owned()),
        (_, Some(Value::Array(_))) => Some(format!("'{op}' takes one value, not a list")),
        (_, None) => Some(format!("'{op}' needs a value")),
        _ => None,
    }
}

/// The problems of one template item against `model`, given its root collection's name, the
/// limits, and its assets' decoded sizes by key (`None`: no such item). Pure, so every rule is
/// a unit test.
fn problems(
    model: &Model,
    item: &Map<String, Value>,
    limits: &Limits,
    asset_sizes: &BTreeMap<String, Option<u64>>,
) -> Vec<FieldError> {
    let mut errors = Vec::new();
    let Some(root_name) = item.get("collection").and_then(Value::as_str) else {
        return errors;
    };
    let Some(root) = model.get(root_name).filter(|_| model.is_own(root_name)) else {
        if model.get(root_name).is_some() {
            errors.push(error(
                "collection",
                COLLECTION_NOT_ALLOWED,
                format!("'{root_name}' is no collection of kind data: a template is for a tenant collection"),
            ));
        }
        // An unknown name is the reference guard's `reference`.
        return errors;
    };
    let walked = Walked::of(item);
    errors.extend(size_problems(&walked, limits));
    // Each table's row collection, by its source's pointer.
    let mut rows: BTreeMap<String, Option<&Collection>> = BTreeMap::new();
    let mut includes: BTreeSet<Vec<String>> = BTreeSet::new();
    let mut ordered: Vec<&PathUse> = walked.paths.iter().filter(|p| p.used == Use::Source).collect();
    ordered.extend(walked.paths.iter().filter(|p| p.used != Use::Source));
    for used in ordered {
        let (start, prefix) = match &used.start {
            Start::Root => (Some(root), Vec::new()),
            Start::Row(source) => {
                let source_hops = walked
                    .paths
                    .iter()
                    .find(|p| &p.pointer == source)
                    .map(|p| p.path.split('.').map(str::to_owned).collect::<Vec<_>>())
                    .unwrap_or_default();
                (rows.get(source).copied().flatten(), source_hops)
            }
        };
        // A row path of a table whose source failed is not checked again.
        let Some(start) = start else { continue };
        let resolved = match resolve(model, start, &used.path) {
            Ok(resolved) => resolved,
            Err((code, message)) => {
                if used.used == Use::Source {
                    rows.insert(used.pointer.clone(), None);
                }
                errors.push(error(&used.pointer, code, message));
                continue;
            }
        };
        let mut hops = prefix;
        hops.extend(resolved.hops.iter().cloned());
        if hops.len() as u64 > limits.include_depth {
            errors.push(error(
                &used.pointer,
                PATH_NOT_ALLOWED,
                format!(
                    "The path is {} hops deep, more than {}",
                    hops.len(),
                    limits.include_depth
                ),
            ));
            if used.used == Use::Source {
                rows.insert(used.pointer.clone(), None);
            }
            continue;
        }
        for end in 1..=hops.len() {
            includes.insert(hops[..end].to_vec());
        }
        match (&used.used, resolved.end) {
            (Use::Source, End::ToMany(child)) => {
                rows.insert(used.pointer.clone(), Some(child));
            }
            (Use::Source, _) => {
                rows.insert(used.pointer.clone(), None);
                errors.push(error(
                    &used.pointer,
                    PATH_NOT_ALLOWED,
                    "A table's source ends in a to-many relationship",
                ));
            }
            (_, End::ToMany(_)) => errors.push(error(
                &used.pointer,
                PATH_NOT_ALLOWED,
                "A to-many relationship is only a table's source",
            )),
            (Use::Condition(op, value), End::Field(collection, field) | End::ToOne(collection, field)) => {
                if protected(model, collection, field) {
                    errors.push(not_mergeable(&used.pointer, field, true));
                } else if let Some(problem) = condition_problem(field, op, value.as_ref()) {
                    errors.push(error(&used.pointer, CONDITION_INVALID, problem));
                }
            }
            (Use::Sort | Use::Setting, End::Field(collection, field)) => {
                if protected(model, collection, field) {
                    errors.push(not_mergeable(&used.pointer, field, true));
                }
            }
            (Use::Field(_) | Use::RichText | Use::Sort | Use::Setting, End::ToOne(_, field)) => errors.push(error(
                &used.pointer,
                PATH_NOT_ALLOWED,
                format!(
                    "'{}' is a relationship: name a field of the related record",
                    field.name()
                ),
            )),
            (Use::RichText, End::Field(collection, field)) => {
                if protected(model, collection, field) {
                    errors.push(not_mergeable(&used.pointer, field, true));
                } else if field.spec.type_key != "RICH_TEXT" {
                    errors.push(error(
                        &used.pointer,
                        FIELD_NOT_MERGEABLE,
                        "A richText block shows a RICH_TEXT field",
                    ));
                }
            }
            (Use::Field(shown), End::Field(collection, field)) => {
                if NOT_MERGEABLE.contains(&field.spec.type_key.as_str()) {
                    errors.push(not_mergeable(&used.pointer, field, false));
                } else if protected(model, collection, field) {
                    errors.push(not_mergeable(&used.pointer, field, true));
                } else {
                    for (member, problem) in shown_problems(kind_of(field), shown) {
                        let at = if member.is_empty() {
                            used.pointer.clone()
                        } else {
                            used.pointer.trim_end_matches("path").to_owned() + &member
                        };
                        errors.push(error(&at, FORMAT_INVALID, problem));
                    }
                }
            }
        }
    }
    if includes.len() as u64 > limits.include_paths {
        errors.push(error(
            "body",
            PATH_NOT_ALLOWED,
            format!(
                "The template reads {} include paths, more than {}",
                includes.len(),
                limits.include_paths
            ),
        ));
    }
    for (pointer, format) in &walked.generated {
        if !matches!(format.get("kind").and_then(Value::as_str), Some("date" | "datetime")) {
            errors.push(error(
                pointer,
                FORMAT_INVALID,
                "generatedAt takes a date or datetime format",
            ));
            continue;
        }
        for (member, problem) in member_problems(format) {
            let at = pointer.trim_end_matches("format").to_owned() + &member;
            errors.push(error(&at, FORMAT_INVALID, problem));
        }
    }
    errors.extend(asset_problems(item, &walked, limits, asset_sizes));
    errors
}

/// The nodes, the depth and the grids of a walked item.
fn size_problems(walked: &Walked, limits: &Limits) -> Vec<FieldError> {
    let mut errors = Vec::new();
    if walked.nodes > limits.max_blocks {
        errors.push(too_complex("body", "blocks", limits.max_blocks));
    }
    if walked.depth > MAX_DEPTH {
        errors.push(too_complex("body", "depth", MAX_DEPTH as u64));
    }
    for (pointer, reason) in &walked.grids {
        let message = match *reason {
            "gap" => "The row's cells leave a column uncovered; an empty cell is {\"blocks\": []}",
            "overlap" => "The cell runs into a cell that spans from a row above",
            _ => "The cell passes the grid's last column or row",
        };
        let mut meta = Map::new();
        meta.insert("reason".into(), json!(reason));
        errors.push(error(pointer, GRID_INVALID, message).with_meta(meta));
    }
    errors
}

/// The images a walked item shows, and the size of its render's request.
fn asset_problems(
    item: &Map<String, Value>,
    walked: &Walked,
    limits: &Limits,
    asset_sizes: &BTreeMap<String, Option<u64>>,
) -> Vec<FieldError> {
    let mut errors = Vec::new();
    // The assets (C9): each named, few enough and small enough together.
    let mut distinct = BTreeSet::new();
    let mut total: u64 = 0;
    for (pointer, key) in &walked.assets {
        match asset_sizes.get(key).copied().flatten() {
            None => errors.push(error(pointer, REFERENCE, format!("No document asset '{key}'"))),
            Some(size) => {
                if distinct.insert(key.clone()) {
                    total = total.saturating_add(size);
                }
            }
        }
    }
    if distinct.len() as u64 > limits.max_assets {
        errors.push(too_complex("body", "assets", limits.max_assets));
    }
    if total > limits.max_asset_bytes {
        errors.push(too_complex("body", "assetBytes", limits.max_asset_bytes));
    }
    let font = item
        .get("style")
        .and_then(|s| s.get("font"))
        .and_then(Value::as_str)
        .unwrap_or("noto-sans");
    let fonts: u64 = crate::fonts::family(font).map(|f| f.data.len() as u64).sum();
    let template = serde_json::to_vec(item).map_or(u64::MAX, |bytes| bytes.len() as u64);
    let input = template
        .saturating_add(total)
        .saturating_add(fonts)
        .saturating_add(limits.max_data_bytes)
        .saturating_add(REQUEST_OVERHEAD_BYTES);
    if input > limits.max_input_bytes {
        errors.push(too_complex("body", "inputBytes", limits.max_input_bytes));
    }
    errors
}

/// Every problem of an item that names no field of a record: a form's layout (kn-dev spec p6/18
/// R12).
pub(crate) fn static_problems(
    item: &Map<String, Value>,
    limits: &Limits,
    asset_sizes: &BTreeMap<String, Option<u64>>,
) -> Vec<FieldError> {
    let walked = Walked::of(item);
    let mut errors = size_problems(&walked, limits);
    errors.extend(asset_problems(item, &walked, limits, asset_sizes));
    errors
}

pub(crate) fn not_mergeable(pointer: &str, field: &Field, protected: bool) -> FieldError {
    if protected {
        let mut meta = Map::new();
        meta.insert("reason".into(), json!("protected"));
        error(
            pointer,
            FIELD_NOT_MERGEABLE,
            format!("'{}' is protected: no document shows it", field.name()),
        )
        .with_meta(meta)
    } else {
        error(
            pointer,
            FIELD_NOT_MERGEABLE,
            format!("A {} field is not shown in a document", field.spec.type_key),
        )
    }
}

/// The shape errors of the `JSON` attributes against kn-protocol's schema.
fn shapes(item: &Map<String, Value>) -> Vec<FieldError> {
    SHAPES
        .iter()
        .filter_map(|(field, fragment)| item.get(*field).filter(|v| !v.is_null()).map(|v| (field, fragment, v)))
        .flat_map(|(field, fragment, value)| core_metadata::theme::shape(field, &format!("{SCHEMA}{fragment}"), value))
        .collect()
}

/// Every problem of `item`, `model` its tenant's collections (the pure check, for the save and
/// for a preview's working copy).
pub fn check(
    model: &Model,
    item: &Map<String, Value>,
    limits: &Limits,
    asset_sizes: &BTreeMap<String, Option<u64>>,
) -> Vec<FieldError> {
    let errors = shapes(item);
    if !errors.is_empty() {
        return errors;
    }
    problems(model, item, limits, asset_sizes)
}

/// The asset keys `item` shows.
pub fn asset_keys(item: &Map<String, Value>) -> BTreeSet<String> {
    Walked::of(item).assets.into_iter().map(|(_, key)| key).collect()
}

/// The `(collection, field)` of every field `item` reads, by every path it names (C15's fields
/// used); a path that does not resolve adds the fields it reached.
pub fn fields_used(model: &Model, item: &Map<String, Value>) -> BTreeSet<(String, String)> {
    let mut used = BTreeSet::new();
    let Some(root) = item
        .get("collection")
        .and_then(Value::as_str)
        .and_then(|name| model.get(name))
    else {
        return used;
    };
    let walked = Walked::of(item);
    let mut rows: BTreeMap<&str, &Collection> = BTreeMap::new();
    for path in walked
        .paths
        .iter()
        .filter(|p| p.used == Use::Source && p.start == Start::Root)
    {
        if let Ok(resolved) = resolve(model, root, &path.path) {
            if let End::ToMany(child) = resolved.end {
                rows.insert(path.pointer.as_str(), child);
            }
            used.extend(resolved.fields);
        }
    }
    for path in walked.paths.iter().filter(|p| p.used != Use::Source) {
        let start = match &path.start {
            Start::Root => Some(root),
            Start::Row(source) => rows.get(source.as_str()).copied(),
        };
        if let Some(resolved) = start.and_then(|start| resolve(model, start, &path.path).ok()) {
            used.extend(resolved.fields);
        }
    }
    used
}

// ---- The hook --------------------------------------------------------------------------------

/// The save check of `document-templates`.
pub struct Rules(Settings);

impl std::fmt::Debug for Rules {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Rules").finish_non_exhaustive()
    }
}

impl Rules {
    /// Binds the template and asset save checks.
    pub fn bind(builder: HooksBuilder, settings: &Settings) -> HooksBuilder {
        let assets = Arc::new(assets::Rules::new(settings));
        builder
            .validator(TEMPLATES, NAME, Arc::new(Self(settings.clone())))
            .validator(assets::ASSETS, assets::NAME, assets)
            .delete_guard(
                "fields",
                FIELD_GUARD,
                Arc::new(FieldGuard {
                    templates: TEMPLATES,
                    noun: "document template",
                    used: fields_used,
                }),
            )
    }

    async fn validate_item(
        &self,
        context: HookContext<'_>,
        tx: &mut Tx<'_, '_>,
        after: &Record,
    ) -> Result<Vec<FieldError>, WriteError> {
        let errors = shapes(after);
        if !errors.is_empty() {
            return Ok(errors);
        }
        let tenant = tx
            .tenant()
            .ok_or_else(|| WriteError::Internal("a document template is written for a tenant".into()))?;
        let view = self
            .0
            .tenant(tenant)
            .await
            .map_err(|e| WriteError::Internal(e.to_string()))?;
        let limits = Limits::of(&view);
        let model = Model::load(context.pipeline.registry(), tx).await?;
        let sizes = assets::sizes(context.registry, tx, &asset_keys(after)).await?;
        // A missing asset is the reference guard's `reference` (the schema's `x-kn-ref`), once.
        Ok(problems(&model, after, &limits, &sizes)
            .into_iter()
            .filter(|e| e.code() != REFERENCE)
            .collect())
    }
}

impl ValidatorHook for Rules {
    fn validate<'a>(
        &'a self,
        context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        _before: Option<&'a Record>,
        after: &'a Record,
    ) -> BoxFuture<'a, Result<Vec<FieldError>, WriteError>> {
        async move { self.validate_item(context, tx, after).await }.boxed()
    }

    fn reads(&self, _collection: &Collection) -> Vec<StoredRead> {
        // The save is checked on its own values against the tenant's definitions.
        Vec::new()
    }
}

/// The field delete guard's binding name.
pub const FIELD_GUARD: &str = "document-template-field";

/// The `(collection, field)` pairs a template item names.
pub type FieldsNamed = fn(&Model, &Map<String, Value>) -> BTreeSet<(String, String)>;

/// A field a template reads, by any path, cannot be deleted while the template names it:
/// `409 IN_USE` naming the template (C6). The template's fields are references the reference
/// guard cannot see (a path's hops resolve through the metadata), so this guard reads them.
/// Form templates have the same guard (kn-dev spec p6/17).
#[derive(Clone, Copy, Debug)]
pub struct FieldGuard {
    /// The config type whose items name fields.
    pub templates: &'static str,
    /// What an item is called in the answer.
    pub noun: &'static str,
    /// The `(collection, field)` pairs an item names.
    pub used: FieldsNamed,
}

impl DeleteGuard for FieldGuard {
    fn check<'a>(
        &'a self,
        context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        record: &'a Record,
        _confirmed: bool,
    ) -> BoxFuture<'a, Result<(), WriteError>> {
        async move {
            if !matches!(tx, Tx::Tenant(_)) {
                return Ok(());
            }
            let (Some(field), Some(owner)) = (
                record.get("name").and_then(Value::as_str),
                record
                    .get("collectionId")
                    .and_then(Value::as_str)
                    .and_then(|id| uuid::Uuid::parse_str(id).ok()),
            ) else {
                return Ok(());
            };
            let (Some(collections), Some(templates)) = (
                context.registry.get("collections"),
                context.registry.get(self.templates),
            ) else {
                return Ok(());
            };
            let items = store::list(tx, templates).await?;
            if items.is_empty() {
                return Ok(());
            }
            let Some(collection) = store::find(tx, collections, owner, false).await? else {
                return Ok(());
            };
            let Some(name) = collection.get("name").and_then(Value::as_str) else {
                return Ok(());
            };
            let model = Model::load(context.pipeline.registry(), tx).await?;
            let used = (name.to_owned(), field.to_owned());
            if let Some(key) = items
                .iter()
                .find(|item| (self.used)(&model, item).contains(&used))
                .and_then(|item| item.get("key").and_then(Value::as_str))
            {
                return Err(WriteError::Conflict {
                    code: "IN_USE",
                    detail: format!("fields '{name}.{field}' is used by {} '{key}'", self.noun),
                    meta: Map::new(),
                });
            }
            Ok(())
        }
        .boxed()
    }

    fn reads(&self, _collection: &Collection) -> Vec<StoredRead> {
        // Reviewed empty: the guard reads the tenant's templates as config, which a field's
        // definer reads anyway; its `IN_USE` names only the template's key.
        Vec::new()
    }
}

pub mod plan;

#[cfg(test)]
pub(crate) mod tests;
