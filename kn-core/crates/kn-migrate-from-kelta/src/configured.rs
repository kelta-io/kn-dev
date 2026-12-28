//! The data-only import into a configured, suspended tenant (kn-dev spec p7/03), on synthetic
//! sources only. `plan` evaluates every row of the encrypted artifact against the target and the
//! mapping and writes nothing; `import` evaluates again, compares the result with the approval,
//! and writes in batches; `verify` reads everything back. The artifact is streamed: only ids,
//! skips and the columns read through `parent` stay in memory.

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::Path;
use std::time::Duration;

use core_metadata::ImportedAudit;
use core_model::{Collection, Field};
use core_tenancy::migration::configured::{ImportPlan, ImportRow, Phase, Target as TargetTenant};
use core_tenancy::migration::{MappedId, MigrationError, SyntheticImporter};
use serde::Serialize;
use serde_json::{Map, Value};
use sha2::{Digest, Sha256};
use tokio::runtime::Handle;
use tokio::task::block_in_place;
use uuid::Uuid;

use crate::artifact::{self, Record, SourceTable, VerifiedArtifact};
use crate::identity_mapper::{IdentityPlan, ProfileUse, Projection};
use crate::mapping::{self, Import, Mapping, Source, Table};
use crate::report::{Blocker, Place, Report};
use crate::source::{Release, hex};
use crate::synthetic_target::identity_digest;
use crate::transform::{self, Columns, Kind, Named, Row, Tally, Target, World};

/// What the reference stores as the author of an anonymous visitor's row.
const GUEST: &str = "00000000-0000-0000-0000-000000000000";
const REVISION: &str = "data-import-v1";
const USERS: &str = "public.platform_user";
/// Rows of one batch: one transaction, and what a crash repeats.
const BATCH: usize = 250;
/// How long `verify` waits for the reindex to end.
const DERIVED_WAIT: Duration = Duration::from_secs(600);
/// The columns every import takes itself (R10, R11).
const AUTOMATIC: &[&str] = &[
    "id",
    "tenant_id",
    "created_by",
    "updated_by",
    "created_at",
    "updated_at",
];

/// Runs `work` from inside the artifact's synchronous reading.
fn wait<T>(handle: &Handle, work: impl Future<Output = T>) -> T {
    block_in_place(|| handle.block_on(work))
}

/// What the operator names.
pub(crate) struct Input<'a> {
    pub(crate) release: &'a Release,
    pub(crate) source_tag: &'a str,
    pub(crate) source_tenant: &'a str,
    pub(crate) target_tenant: &'a str,
    pub(crate) mapping: &'a Mapping,
    pub(crate) artifact: &'a Path,
    pub(crate) key: &'a Path,
}

/// The report's part: labels, ids of the target's configuration, counts and digests (R23).
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Evidence {
    target_kind: &'static str,
    /// What `import` takes as `--approval`: the plan's digest and the configuration's.
    #[serde(skip_serializing_if = "Option::is_none")]
    approval: Option<String>,
    profiles: Vec<ProfileUse>,
    tables: Vec<TableEvidence>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct TableEvidence {
    table: String,
    disposition: &'static str,
    source_rows: u64,
    imported: u64,
    bound: u64,
    skipped: u64,
    /// Skipped because a row they need was (R8a); part of `skipped`.
    skipped_with_parent: u64,
    /// Rows whose protected columns stayed in the source (R17).
    protected_rows: u64,
    /// Rows whose author was not imported (R11).
    without_author: u64,
    /// Rows without a date of their own, which take the other date or the snapshot's.
    without_dates: u64,
    /// Optional target fields no source fills (R22).
    fields_left_empty: Vec<String>,
    /// Fields no source fills that the target's default or number series does.
    fields_defaulted: Vec<String>,
    references_missing: Vec<FieldCount>,
    items_omitted: Vec<FieldCount>,
    /// Values an `enum` changed (R22), by the entry's place in `values`, from 1.
    values_changed: Vec<EntryCount>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct FieldCount {
    field: String,
    count: u64,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct EntryCount {
    field: String,
    entry: usize,
    count: u64,
}

/// One import table, resolved against the target.
struct Plan<'a> {
    key: &'a str,
    import: &'a Import,
    source: &'a SourceTable,
    collection: &'a Collection,
    /// The mapped fields with how each is stored.
    fields: BTreeMap<&'a str, (&'a Field, Target)>,
    /// Source columns with a mapping or a `dropped` reason.
    listed: BTreeSet<&'a str>,
    empty: Vec<&'a str>,
    defaulted: Vec<&'a str>,
}

/// Where a source row went.
#[derive(Clone, Copy)]
struct Located {
    target: Uuid,
    /// Its ordinal; `-1` for a row that exists before the first batch.
    at: i64,
    skipped: bool,
}

/// The rows of `collection` a mapping binds to, by the key's JSON.
type Bindings = BTreeMap<String, BTreeMap<String, (Map<String, Value>, Option<Uuid>)>>;

/// What is known of the whole source once it was read through.
#[derive(Default)]
struct Known {
    rows: HashMap<String, HashMap<String, Located>>,
    /// Rows read through `parent`, with only the columns read.
    parents: HashMap<String, HashMap<String, Row>>,
    columns: BTreeMap<String, Columns>,
    /// Every target collection a `bind` names: how its key fields are stored.
    keys: BTreeMap<String, BTreeMap<String, Target>>,
    bindings: Bindings,
}

/// One row's view of [`Known`].
struct View<'a> {
    known: &'a Known,
    at: i64,
    /// A reference named a row that is not written yet.
    later: Cell<bool>,
    /// The first reading only collects the keys to bind by.
    gather: Option<&'a RefCell<Bindings>>,
}

impl World for View<'_> {
    fn named(&self, table: &str, id: &str) -> Named {
        match self.known.rows.get(table).and_then(|rows| rows.get(id)) {
            None => Named::Unknown,
            Some(place) if place.skipped => Named::Skipped,
            Some(place) => {
                if place.at >= self.at {
                    self.later.set(true);
                }
                Named::Imported(place.target)
            }
        }
    }

    fn parent(&self, table: &str, id: &str) -> Option<(&Row, &Columns)> {
        Some((self.known.parents.get(table)?.get(id)?, self.known.columns.get(table)?))
    }

    fn bound(&self, collection: &str, key: &Map<String, Value>) -> Result<Option<Uuid>, &'static str> {
        let text = serde_json::to_string(key).map_err(|_| "BIND_NO_MATCH")?;
        if let Some(gather) = self.gather {
            gather
                .borrow_mut()
                .entry(collection.to_owned())
                .or_default()
                .insert(text, (key.clone(), None));
            return Ok(None);
        }
        self.known
            .bindings
            .get(collection)
            .and_then(|keys| keys.get(&text))
            .and_then(|(_, id)| *id)
            .map(Some)
            .ok_or("BIND_NO_MATCH")
    }

    fn target(&self, collection: &str, field: &str) -> Option<Target> {
        self.known.keys.get(collection)?.get(field).cloned()
    }
}

/// How `field` is stored, for a field a mapping may fill: not one the platform computes, keeps or
/// serves beside another.
fn target_of(field: &Field) -> Option<Target> {
    if field.audit
        || field.companion_of.is_some()
        || field.entry.computed
        || field.entry.platform_derived
        || field.spec.system_maintained
        || matches!(field.name(), "id" | "tenantId" | core_model::tree::ORG_NODE_FIELD)
    {
        return None;
    }
    let config = field.config();
    let kind = if field.spec.encrypted || field.spec.server_only || field.type_field().is_some() {
        Kind::Unsupported
    } else {
        use core_catalogs::{Codec, StorageType as Storage};
        match (field.entry.codec, field.relationship(), field.storage()) {
            (Some(Codec::RichText), ..) => Kind::RichText,
            (_, Some(_), _) if !config.many => Kind::Reference,
            (_, _, Storage::String | Storage::Text) if config.many => Kind::TextList,
            (_, _, Storage::Json) => Kind::Json,
            _ if config.many => Kind::Unsupported,
            (_, _, Storage::String | Storage::Text | Storage::Uuid) => Kind::Text,
            (_, _, Storage::Integer) => Kind::Integer { bits: config.bits() },
            (_, _, Storage::Decimal) => Kind::Decimal {
                precision: config.precision(),
                scale: config.scale(),
            },
            (_, _, Storage::Float) => Kind::Float,
            (_, _, Storage::Boolean) => Kind::Boolean,
            (_, _, Storage::Date) => Kind::Date,
            (_, _, Storage::Datetime) => Kind::Instant,
            (_, _, Storage::Money) => Kind::Money,
            _ => Kind::Unsupported,
        }
    };
    Some(Target {
        kind,
        required: field.required && field.applicable_when.is_none(),
    })
}

/// The report's name of a target field: its id. A system collection's fields have none, and their
/// names are the platform's.
fn field_name(field: &Field) -> String {
    field.id.map_or_else(|| field.name().to_owned(), |id| id.to_string())
}

/// Refusals of many rows, one line per rule, table and field.
#[derive(Default)]
struct Refusals(BTreeMap<(&'static str, String, Place), (u64, u64)>);

impl Refusals {
    fn row(&mut self, code: &'static str, table: &Plan<'_>, place: Place, row: u64) {
        self.0
            .entry((code, table.source.label.clone(), place))
            .or_insert((0, row))
            .0 += 1;
    }

    fn report(self, report: &mut Report) {
        for ((code, table, place), (rows, first)) in self.0 {
            report.block(Blocker::at(
                code,
                table,
                Place {
                    rows: Some(rows),
                    first_row: Some(first),
                    ..place
                },
            ));
        }
    }
}

fn on_field(field: &Field) -> Place {
    Place {
        field: Some(field_name(field)),
        ..Place::default()
    }
}

/// The checks that need no row (R5, R8, R9, and the references' targets).
fn resolve<'a>(
    mapping: &'a Mapping,
    sources: &'a [SourceTable],
    target: &'a TargetTenant,
    report: &mut Report,
) -> Vec<Plan<'a>> {
    let mut plans = Vec::new();
    for (key, import) in mapping.imports() {
        let Some(source) = sources.iter().find(|source| source.key == key && source.exported) else {
            report.block(Blocker::new("MAPPED_TABLE_MISSING"));
            continue;
        };
        let mut refuse = |code, place| report.block(Blocker::at(code, source.label.clone(), place));
        let Some(collection) = target.collections.get(&import.target) else {
            refuse("TARGET_COLLECTION_MISSING", Place::default());
            continue;
        };
        if collection.id.is_none() && !mapping::system_target(&import.target) {
            refuse("TARGET_NOT_ALLOWED", Place::default());
            continue;
        }
        if collection.ledger.is_some() {
            refuse("TARGET_NOT_SUPPORTED", Place::default());
            continue;
        }
        let mut fields = BTreeMap::new();
        let mut listed: BTreeSet<&str> = import.dropped.keys().map(String::as_str).collect();
        for (name, from) in &import.fields {
            let Some((field, stored)) = collection
                .field(name)
                .and_then(|field| Some((field, target_of(field)?)))
            else {
                refuse("TARGET_FIELD_NOT_WRITABLE", Place::default());
                continue;
            };
            if stored.kind == Kind::Unsupported {
                refuse("TARGET_FIELD_UNSUPPORTED", on_field(field));
                continue;
            }
            own_columns(from, &mut listed);
            check_reads(from, key, mapping, sources, &mut |code| refuse(code, on_field(field)));
            check_binds(from, target, &mut |code| refuse(code, on_field(field)));
            if let Some(expected) = field.target()
                && let Some(named) = names(from, mapping)
                && named != expected
            {
                refuse("REFERENCE_TARGET_MISMATCH", on_field(field));
            }
            fields.insert(name.as_str(), (field, stored));
        }
        let missing = |column: &&str| !source.columns.contains_key(*column);
        if listed.iter().any(missing) || import.skip.iter().any(|skip| missing(&skip.column.as_str())) {
            refuse("SOURCE_COLUMN_MISSING", Place::default());
        }
        if !import.bind.is_empty() && !unique(collection, import.bind.iter()) {
            refuse("BIND_NOT_UNIQUE", Place::default());
        }
        let (mut empty, mut defaulted) = (Vec::new(), Vec::new());
        for field in collection.fields.iter().filter(|_| import.bind.is_empty()) {
            let Some(stored) = target_of(field).filter(|_| !import.fields.contains_key(field.name())) else {
                continue;
            };
            if field.spec.auto_number.is_some() || (stored.required && field.spec.default.is_some()) {
                defaulted.push(field.name());
            } else if stored.required {
                refuse("REQUIRED_FIELD_UNMAPPED", on_field(field));
            } else {
                empty.push(field.name());
            }
        }
        plans.push(Plan {
            key,
            import,
            source,
            collection,
            fields,
            listed,
            empty,
            defaulted,
        });
    }
    plans
}

/// The columns of the row's own table a source reads.
fn own_columns<'a>(source: &'a Source, into: &mut BTreeSet<&'a str>) {
    match source {
        Source::Column { column, .. }
        | Source::Json { json: column, .. }
        | Source::Ref { column, .. }
        | Source::Parent { parent: column, .. }
        | Source::Enum { column, .. } => {
            into.insert(column);
        }
        Source::Bind { on, .. } => on.values().for_each(|source| own_columns(source, into)),
        Source::Constant { .. } => {}
    }
}

/// Every table and column a source reads must be in the artifact. A reference may name a table
/// that is not imported: its rows are then missing ones (R10).
fn check_reads(
    source: &Source,
    key: &str,
    mapping: &Mapping,
    sources: &[SourceTable],
    refuse: &mut dyn FnMut(&'static str),
) {
    let mut codes = BTreeSet::new();
    let _ = source.walk(key, false, &mut |table, column| {
        let found = sources.iter().find(|source| source.key == table);
        let readable = table == USERS || matches!(mapping.tables.get(table), Some(Table::Import(_)));
        match found {
            Some(found) if readable && found.columns.contains_key(column) => {}
            Some(_) if !readable => {
                codes.insert("PARENT_NOT_IMPORTED");
            }
            _ => {
                codes.insert("SOURCE_COLUMN_MISSING");
            }
        }
        Ok(())
    });
    if let Some(table) = source.reference()
        && !sources.iter().any(|source| source.key == table)
    {
        codes.insert("MAPPED_TABLE_MISSING");
    }
    codes.into_iter().for_each(refuse);
}

/// Every `bind` a source holds, one inside `parent` included.
fn binds<'a>(source: &'a Source, see: &mut dyn FnMut(&'a str, &'a BTreeMap<String, Source>)) {
    match source {
        Source::Bind { bind, on } => {
            see(bind, on);
            on.values().for_each(|source| binds(source, see));
        }
        Source::Parent { value, .. } => binds(value, see),
        _ => {}
    }
}

fn check_binds(source: &Source, target: &TargetTenant, refuse: &mut dyn FnMut(&'static str)) {
    let mut codes = BTreeSet::new();
    binds(source, &mut |name, on| match target.collections.get(name) {
        None => {
            codes.insert("TARGET_COLLECTION_MISSING");
        }
        // Users and the platform's own rows are never bound this way (R9).
        Some(collection) if collection.id.is_none() => {
            codes.insert("TARGET_NOT_ALLOWED");
        }
        Some(collection) if !unique(collection, on.keys()) => {
            codes.insert("BIND_NOT_UNIQUE");
        }
        Some(_) => {}
    });
    codes.into_iter().for_each(refuse);
}

/// Whether `names` are one unique field, or all the fields of one unique constraint (R9).
fn unique<'a>(collection: &Collection, names: impl Iterator<Item = &'a String>) -> bool {
    let names: BTreeSet<&str> = names.map(String::as_str).collect();
    let one = |name: &str| collection.field(name).is_some_and(Field::has_unique_index);
    (names.len() == 1 && names.iter().all(|name| one(name)))
        || collection
            .unique_keys
            .iter()
            .any(|key| key.fields.iter().map(String::as_str).collect::<BTreeSet<_>>() == names)
}

/// The target collection whose row a source's reference or binding names.
fn names<'a>(source: &'a Source, mapping: &'a Mapping) -> Option<&'a str> {
    match source {
        Source::Bind { bind, .. } => Some(bind),
        Source::Parent { value, .. } => names(value, mapping),
        Source::Ref { table, .. } if table == USERS => Some("users"),
        Source::Ref { table, .. } => match mapping.tables.get(table) {
            Some(Table::Import(import)) => Some(&import.target),
            _ => None,
        },
        _ => None,
    }
}

/// The columns other rows read of each table through `parent`.
fn parent_columns(mapping: &Mapping) -> BTreeMap<String, BTreeSet<String>> {
    let mut columns = BTreeMap::<String, BTreeSet<String>>::new();
    for source in mapping.imports().flat_map(|(_, import)| import.fields.values()) {
        let mut nested = |source: &Source| {
            if let Source::Parent { table, value, .. } = source {
                let mut own = BTreeSet::new();
                own_columns(value, &mut own);
                columns
                    .entry(table.clone())
                    .or_default()
                    .extend(own.into_iter().map(str::to_owned));
            }
        };
        nested(source);
        if let Source::Bind { on, .. } = source {
            on.values().for_each(nested);
        }
    }
    columns
}

/// A row that must be skipped when the row it names is (R8a).
struct Need {
    table: String,
    id: String,
    /// The reference: the named table and id, read from a parent row for a nested one.
    named: (String, String),
}

fn needs(plan: &Plan<'_>, row: &Row, known: &Known) -> Result<Vec<(String, String)>, &'static str> {
    let mut out = Vec::new();
    for (name, (_, stored)) in &plan.fields {
        let mut source = &plan.import.fields[*name];
        let mut from = row;
        if let Source::Parent {
            parent, table, value, ..
        } = source
        {
            let Some(id) = from.id(parent)? else { continue };
            let Some(parent) = known.parents.get(table).and_then(|rows| rows.get(&id)) else {
                continue;
            };
            (source, from) = (value, parent);
        }
        if let Source::Ref {
            column,
            table,
            null_if_missing,
        } = source
            && (stored.required || !null_if_missing)
            && let Some(id) = from.id(column)?
        {
            out.push((table.clone(), id));
        }
    }
    Ok(out)
}

/// One evaluated row.
struct Evaluated {
    /// Every field, references to later rows included.
    body: core_metadata::store::Record,
    /// The fields that name a row written later: null until the link pass.
    links: BTreeSet<String>,
    audit: ImportedAudit,
    /// The source names no author (R11).
    anonymous: bool,
    without_author: bool,
    without_dates: bool,
    tallies: Vec<(String, Tally)>,
}

/// What a data import does with a source row.
enum Fate {
    Skipped,
    Bound,
    Imported(Uuid, Box<Evaluated>),
}

/// Reads the artifact, knowing the target.
struct Reader<'a> {
    input: &'a Input<'a>,
    plans: Vec<Plan<'a>>,
    known: Known,
    snapshot: jiff::Timestamp,
}

impl<'a> Reader<'a> {
    /// The first reading: the ids, the skips and the identity rows.
    fn scan(
        input: &'a Input<'a>,
        plans: Vec<Plan<'a>>,
        sources: &[SourceTable],
        target: &TargetTenant,
        profiles: BTreeMap<String, Uuid>,
    ) -> Result<(Self, VerifiedArtifact, Projection), Blocker> {
        let mut known = Known {
            columns: sources
                .iter()
                .map(|table| (table.key.clone(), table.columns.clone()))
                .collect(),
            ..Known::default()
        };
        for collection in target.collections.values() {
            let stored = collection
                .fields
                .iter()
                .filter_map(|field| Some((field.name().to_owned(), target_of(field)?)))
                // A key is compared as JSON: only types with one written form.
                .filter(|(_, stored)| {
                    matches!(
                        stored.kind,
                        Kind::Text | Kind::Integer { .. } | Kind::Boolean | Kind::Date | Kind::Reference
                    )
                })
                .collect();
            known.keys.insert(collection.name().to_owned(), stored);
        }
        let parents = parent_columns(input.mapping);
        let mut identity = Projection::configured(profiles);
        let mut following = Vec::new();
        let mut at = 0_i64;
        let verified = read(input, |record| {
            let plan = plans.iter().find(|plan| plan.source.label == record.dataset);
            let key = plan.map_or(record.dataset.as_str(), |plan| plan.key);
            let refused = |code| Blocker::table(code, record.dataset.clone());
            let row = Row::parse(&record.row_json).map_err(refused)?;
            let place = match plan {
                None => {
                    identity.accept(record)?;
                    Located {
                        target: record.target_id,
                        at: -1,
                        skipped: false,
                    }
                }
                Some(plan) => {
                    let skipped = transform::skipped(plan.import, &row, &plan.source.columns).map_err(refused)?;
                    if plan.import.on_skipped && !skipped {
                        following.push((plan.key, record.legacy_id.clone(), record.row_json.clone()));
                    }
                    at += 1;
                    Located {
                        target: record.target_id,
                        at: at - 1,
                        skipped,
                    }
                }
            };
            if let Some(columns) = parents.get(key) {
                known
                    .parents
                    .entry(key.to_owned())
                    .or_default()
                    .insert(record.legacy_id.clone(), row.keep(columns));
            }
            if plan.is_some() || key == USERS {
                known
                    .rows
                    .entry(key.to_owned())
                    .or_default()
                    .insert(record.legacy_id.clone(), place);
            }
            Ok(())
        })?;
        let snapshot = snapshot(&verified.snapshot_time)?;
        // R8a: a child of a skipped row, and its children, until nothing changes.
        let mut open = Vec::new();
        for (key, id, json) in following {
            let plan = plans.iter().find(|plan| plan.key == key);
            let row = Row::parse(&json).map_err(Blocker::new)?;
            for named in plan
                .map(|plan| needs(plan, &row, &known))
                .transpose()
                .map_err(Blocker::new)?
                .unwrap_or_default()
            {
                open.push(Need {
                    table: key.to_owned(),
                    id: id.clone(),
                    named,
                });
            }
        }
        loop {
            let (skip, rest): (Vec<_>, Vec<_>) = open.into_iter().partition(|need| {
                known
                    .rows
                    .get(&need.named.0)
                    .and_then(|rows| rows.get(&need.named.1))
                    .is_some_and(|place| place.skipped)
            });
            if skip.is_empty() {
                break;
            }
            for need in skip {
                if let Some(place) = known.rows.get_mut(&need.table).and_then(|rows| rows.get_mut(&need.id)) {
                    place.skipped = true;
                }
            }
            open = rest;
        }
        Ok((
            Self {
                input,
                plans,
                known,
                snapshot,
            },
            verified,
            identity,
        ))
    }

    /// Every import row in order, with its table and its place in it, from 1.
    fn rows<'s>(
        &'s self,
        mut each: impl FnMut(&'s Plan<'a>, i64, u64, &Record) -> Result<(), Blocker>,
    ) -> Result<(), Blocker> {
        let mut at = 0_i64;
        let mut places = BTreeMap::<&str, u64>::new();
        read(self.input, |record| {
            let Some(plan) = self.plans.iter().find(|plan| plan.source.label == record.dataset) else {
                return Ok(());
            };
            let place = places.entry(plan.key).or_default();
            *place += 1;
            at += 1;
            each(plan, at - 1, *place, record)
        })?;
        Ok(())
    }

    /// Resolves every binding (R9): the keys the rows need, then the target's rows. A row whose
    /// whole table binds is the target's row from here on.
    async fn bind(
        &mut self,
        importer: &SyntheticImporter,
        target: &TargetTenant,
        refusals: &mut Refusals,
    ) -> Result<(), Blocker> {
        let mut any = false;
        for plan in &self.plans {
            any |= !plan.import.bind.is_empty();
            for source in plan.import.fields.values() {
                binds(source, &mut |_, _| any = true);
            }
        }
        if !any {
            return Ok(());
        }
        let gathered = RefCell::new(Bindings::new());
        self.rows(|plan, at, _, record| {
            let Ok(row) = Row::parse(&record.row_json) else {
                return Ok(());
            };
            let view = self.view(at, Some(&gathered));
            for (name, (_, stored)) in &plan.fields {
                let source = &plan.import.fields[*name];
                let mut binding = false;
                binds(source, &mut |_, _| binding = true);
                if binding {
                    let optional = Target {
                        required: false,
                        ..stored.clone()
                    };
                    // What refuses here refuses again, with its place, when the row is evaluated.
                    let _ = transform::value(
                        source,
                        &row,
                        &plan.source.columns,
                        &optional,
                        &view,
                        &mut Tally::default(),
                    );
                }
            }
            if !plan.import.bind.is_empty()
                && let Ok(key) = self.own_key(plan, &row, &view)
            {
                let _ = view.bound(&plan.import.target, &key);
            }
            Ok(())
        })?;
        let mut bindings = gathered.into_inner();
        let own: BTreeSet<Uuid> = self
            .known
            .rows
            .values()
            .flat_map(|rows| rows.values().map(|place| place.target))
            .collect();
        for (name, keys) in &mut bindings {
            let Some(collection) = target.collections.get(name) else {
                continue;
            };
            let mut entries: Vec<_> = keys.values_mut().collect();
            for chunk in entries.chunks_mut(BATCH) {
                let wanted: Vec<_> = chunk.iter().map(|(key, _)| key.clone()).collect();
                let found = importer
                    .bind_candidates(target.tenant, collection, &wanted, &own)
                    .await
                    .map_err(|error| failure(&error))?;
                for (entry, ids) in chunk.iter_mut().zip(found) {
                    // None and more than one are both no binding.
                    entry.1 = <[Uuid; 1]>::try_from(ids).ok().map(|[id]| id);
                }
            }
        }
        self.known.bindings = bindings;
        let mut bound = Vec::new();
        self.rows(|plan, at, place, record| {
            if plan.import.bind.is_empty() || self.place(plan, record).is_none_or(|place| place.skipped) {
                return Ok(());
            }
            let found = Row::parse(&record.row_json).and_then(|row| {
                let view = self.view(at, None);
                view.bound(&plan.import.target, &self.own_key(plan, &row, &view)?)
            });
            match found {
                Ok(Some(id)) => bound.push((plan.key, record.legacy_id.clone(), id)),
                Ok(None) => refusals.row("BIND_NO_MATCH", plan, Place::default(), place),
                Err(code) => refusals.row(code, plan, Place::default(), place),
            }
            Ok(())
        })?;
        for (key, id, target) in bound {
            if let Some(place) = self.known.rows.get_mut(key).and_then(|rows| rows.get_mut(&id)) {
                (place.target, place.at) = (target, -1);
            }
        }
        Ok(())
    }

    /// The key of a row whose table binds.
    fn own_key(&self, plan: &Plan<'a>, row: &Row, view: &View<'_>) -> Result<Map<String, Value>, &'static str> {
        let mut key = Map::new();
        for name in &plan.import.bind {
            let stored = view.target(&plan.import.target, name).ok_or("BIND_KEY_UNSUPPORTED")?;
            let value = transform::value(
                &plan.import.fields[name],
                row,
                &plan.source.columns,
                &stored,
                view,
                &mut Tally::default(),
            )?;
            if value.is_null() {
                return Err("BIND_NO_MATCH");
            }
            key.insert(name.clone(), value);
        }
        Ok(key)
    }

    fn view<'v>(&'v self, at: i64, gather: Option<&'v RefCell<Bindings>>) -> View<'v> {
        View {
            known: &self.known,
            at,
            later: Cell::new(false),
            gather,
        }
    }

    fn place(&self, plan: &Plan<'_>, record: &Record) -> Option<Located> {
        self.known.rows.get(plan.key)?.get(&record.legacy_id).copied()
    }

    /// The row's target values, or every rule it breaks.
    fn fate(&self, plan: &Plan<'a>, at: i64, record: &Record) -> Result<Fate, Vec<(&'static str, Place)>> {
        let whole = |code| vec![(code, Place::default())];
        let place = self
            .place(plan, record)
            .ok_or_else(|| whole("SOURCE_VALUE_UNSUPPORTED"))?;
        if place.skipped {
            return Ok(Fate::Skipped);
        }
        let row = Row::parse(&record.row_json).map_err(whole)?;
        let columns = &plan.source.columns;
        let mut refused = Vec::new();
        for (index, column) in columns.keys().enumerate() {
            if row.filled().any(|filled| filled == column)
                && !plan.listed.contains(column.as_str())
                && !AUTOMATIC.contains(&column.as_str())
            {
                let place = Place {
                    column: Some(index + 1),
                    ..Place::default()
                };
                refused.push(("UNMAPPED_COLUMN", place));
            }
        }
        if !plan.import.bind.is_empty() {
            return if refused.is_empty() {
                Ok(Fate::Bound)
            } else {
                Err(refused)
            };
        }
        let mut evaluated = Evaluated {
            body: plan
                .empty
                .iter()
                .map(|name| ((*name).to_owned(), Value::Null))
                .collect(),
            links: BTreeSet::new(),
            audit: self.audit(&row, columns).map_err(whole)?,
            anonymous: !columns.contains_key("created_by")
                || row.id("created_by").map_err(whole)?.is_none_or(|id| id == GUEST),
            without_author: false,
            without_dates: false,
            tallies: Vec::new(),
        };
        let has = |column: &str| row.filled().any(|filled| filled == column);
        evaluated.without_author = has("created_by") && evaluated.audit.created_by.is_none();
        evaluated.without_dates = !has("created_at") || !has("updated_at");
        let owned = plan
            .collection
            .spec
            .owner
            .as_ref()
            .is_some_and(|owner| owner.field == "createdBy");
        if owned && evaluated.audit.created_by.is_none() && !evaluated.anonymous {
            refused.push(("OWNER_MISSING", Place::default()));
        }
        for (name, (field, stored)) in &plan.fields {
            let source = &plan.import.fields[*name];
            let view = self.view(at, None);
            let mut tally = Tally::default();
            match transform::value(source, &row, columns, stored, &view, &mut tally) {
                Ok(value) => {
                    let value = field.coerce(value);
                    let mut errors = Vec::new();
                    core_metadata::validate::check_value(field, &value, &mut errors);
                    for error in errors {
                        let place = Place {
                            constraint: error.code,
                            ..on_field(field)
                        };
                        refused.push(("VALUE_REFUSED", place));
                    }
                    if source.reference().is_some() && view.later.get() && !value.is_null() {
                        if stored.required || field.spec.immutable {
                            refused.push(("REFERENCE_ORDER", on_field(field)));
                        }
                        evaluated.links.insert((*name).to_owned());
                    }
                    evaluated.body.insert((*name).to_owned(), value);
                    if tally != Tally::default() {
                        evaluated.tallies.push((field_name(field), tally));
                    }
                }
                Err(code) => refused.push((code, on_field(field))),
            }
        }
        for error in core_metadata::picklists::validate_record(plan.collection, &evaluated.body, None) {
            let field = error.field.as_deref().and_then(|name| plan.collection.field(name));
            let place = Place {
                constraint: error.code,
                ..field.map(on_field).unwrap_or_default()
            };
            // An unmapped field with a default is judged when the pipeline fills it.
            if field.is_none_or(|field| !plan.defaulted.contains(&field.name())) {
                refused.push(("VALUE_REFUSED", place));
            }
        }
        if refused.is_empty() {
            Ok(Fate::Imported(place.target, Box::new(evaluated)))
        } else {
            Err(refused)
        }
    }

    /// The row as the engine takes it, with the fields the link pass fills. `None` for a row that
    /// is skipped or bound.
    fn import_row(
        &self,
        plan: &Plan<'a>,
        at: i64,
        record: &Record,
    ) -> Result<Option<(ImportRow<'a>, BTreeSet<String>)>, Blocker> {
        // Every row was evaluated before the first write, so a refusal here is a changed input.
        match self.fate(plan, at, record) {
            Ok(Fate::Skipped | Fate::Bound) => Ok(None),
            Ok(Fate::Imported(target, row)) => Ok(Some((
                ImportRow {
                    collection: plan.collection,
                    identity: MappedId {
                        source_digest: identity_digest(&record.dataset, &record.legacy_id),
                        target,
                    },
                    body: row.body,
                    audit: row.audit,
                    anonymous: row.anonymous,
                },
                row.links,
            ))),
            Err(_) => Err(Blocker::new("PLAN_CHANGED")),
        }
    }

    /// The source's author and dates (R11). A missing date is the other one, else the snapshot's.
    fn audit(&self, row: &Row, columns: &Columns) -> Result<ImportedAudit, &'static str> {
        let user = |column: &str| -> Result<Option<Uuid>, &'static str> {
            if !columns.contains_key(column) {
                return Ok(None);
            }
            let users = self.known.rows.get(USERS);
            Ok(row.id(column)?.and_then(|id| Some(users?.get(&id)?.target)))
        };
        let created = row.instant(columns, "created_at")?;
        let updated = row.instant(columns, "updated_at")?;
        let created_at = created.or(updated).unwrap_or(self.snapshot);
        Ok(ImportedAudit {
            created_by: user("created_by")?,
            updated_by: user("updated_by")?,
            created_at,
            updated_at: updated.unwrap_or(created_at),
        })
    }

    /// Evaluates every row for the report. Nothing is written.
    fn evaluate(&self, refusals: &mut Refusals) -> Result<(Vec<TableEvidence>, i64), Blocker> {
        let mut tables: BTreeMap<&str, (TableEvidence, BTreeMap<String, Tally>)> = self
            .plans
            .iter()
            .map(|plan| {
                let ids = |names: &[&str]| {
                    let fields = names.iter().filter_map(|name| plan.collection.field(name));
                    fields.map(field_name).collect()
                };
                let mut table = TableEvidence::of(plan.source, "import");
                table.fields_left_empty = ids(&plan.empty);
                table.fields_defaulted = ids(&plan.defaulted);
                (plan.key, (table, BTreeMap::new()))
            })
            .collect();
        let mut total = 0;
        self.rows(|plan, at, place, record| {
            total = at + 1;
            let Some((table, tallies)) = tables.get_mut(plan.key) else {
                return Ok(());
            };
            match self.fate(plan, at, record) {
                Ok(Fate::Skipped) => {
                    table.skipped += 1;
                    let own = Row::parse(&record.row_json)
                        .and_then(|row| transform::skipped(plan.import, &row, &plan.source.columns));
                    table.skipped_with_parent += u64::from(own == Ok(false));
                }
                Ok(Fate::Bound) => table.bound += 1,
                Ok(Fate::Imported(_, row)) => {
                    table.imported += 1;
                    table.without_author += u64::from(row.without_author);
                    table.without_dates += u64::from(row.without_dates);
                    for (field, tally) in row.tallies {
                        let sum = tallies.entry(field).or_default();
                        sum.missing += tally.missing;
                        sum.omitted += tally.omitted;
                        for (entry, count) in tally.changed {
                            *sum.changed.entry(entry).or_default() += count;
                        }
                    }
                }
                Err(refused) => {
                    for (code, on) in refused {
                        refusals.row(code, plan, on, place);
                    }
                }
            }
            Ok(())
        })?;
        let tables = tables.into_values().map(|(mut table, tallies)| {
            for (field, tally) in tallies {
                let one = |count| FieldCount {
                    field: field.clone(),
                    count,
                };
                table
                    .references_missing
                    .extend((tally.missing > 0).then(|| one(tally.missing)));
                table
                    .items_omitted
                    .extend((tally.omitted > 0).then(|| one(tally.omitted)));
                table
                    .values_changed
                    .extend(tally.changed.into_iter().map(|(entry, count)| EntryCount {
                        field: field.clone(),
                        entry: entry + 1,
                        count,
                    }));
            }
            table
        });
        Ok((tables.collect(), total))
    }
}

impl TableEvidence {
    fn of(source: &SourceTable, disposition: &'static str) -> Self {
        Self {
            table: source.label.clone(),
            disposition,
            source_rows: source.rows,
            imported: 0,
            bound: 0,
            skipped: 0,
            skipped_with_parent: 0,
            protected_rows: source.protected_rows,
            without_author: 0,
            without_dates: 0,
            fields_left_empty: Vec::new(),
            fields_defaulted: Vec::new(),
            references_missing: Vec::new(),
            items_omitted: Vec::new(),
            values_changed: Vec::new(),
        }
    }
}

fn read(input: &Input<'_>, each: impl FnMut(&Record) -> Result<(), Blocker>) -> Result<VerifiedArtifact, Blocker> {
    artifact::verify_with(
        input.artifact,
        input.key,
        input.release,
        input.source_tag,
        input.source_tenant,
        each,
    )
}

/// The snapshot's time, as Postgres prints it.
fn snapshot(text: &str) -> Result<jiff::Timestamp, Blocker> {
    text.replacen(' ', "T", 1)
        .parse()
        .map_err(|_| Blocker::new("ARTIFACT_INTEGRITY_FAILED"))
}

/// A target failure as a code: no message, which could quote a value.
fn failure(error: &MigrationError) -> Blocker {
    Blocker::new(match error {
        MigrationError::Refused(code) => code,
        MigrationError::Conflict => "TARGET_CLAIMED",
        MigrationError::Commitment => "PLAN_CHANGED",
        MigrationError::Readback => "TARGET_DIFFERS",
        MigrationError::Stage => "IMPORT_STAGE_INVALID",
        MigrationError::Row { .. } | MigrationError::Write(_) => "ROW_REFUSED",
        _ => "TARGET_WRITE_FAILED",
    })
}

/// Connects to the synthetic target and builds core's own pipeline on it.
pub(crate) async fn connect() -> Result<SyntheticImporter, Blocker> {
    let refused = || Blocker::new("TARGET_INVALID");
    let database = crate::connection::configured_target()?;
    block_in_place(|| kn_core::module_seed::load_distribution(&database)).map_err(|_| refused())?;
    let db = kn_db::Db::connect(&database, kn_db::DbOptions::default()).map_err(|_| refused())?;
    kn_db::migrate::check_schema(&db, &kn_core::schema::migrations(), "kn-migrate-from-kelta")
        .await
        .map_err(|_| Blocker::new("TARGET_SCHEMA_MISMATCH"))?;
    let operator = kn_core::wiring::operator(&db).await.map_err(|_| refused())?;
    Ok(SyntheticImporter::new(
        db,
        operator.pipeline,
        operator.provisioner,
        operator.emitter,
    ))
}

/// Everything `import` and `verify` need, evaluated again from the artifact and the target.
struct Prepared<'a> {
    reader: Reader<'a>,
    plan: ImportPlan,
    identity: core_tenancy::migration::identity::Plan,
    total: i64,
    /// Rows to import, by target collection.
    expected: BTreeMap<String, u64>,
}

/// The source tables and the target, read before anything borrows them.
pub(crate) struct Loaded {
    sources: Vec<SourceTable>,
    target: TargetTenant,
}

pub(crate) async fn load(importer: &SyntheticImporter, input: &Input<'_>) -> Result<Loaded, Blocker> {
    let header = artifact::configured_header(input.artifact, input.key)?;
    if header.mapping_digest != hex(&input.mapping.digest) {
        return Err(Blocker::new("MAPPING_CHANGED"));
    }
    let mut names = BTreeSet::new();
    for (_, import) in input.mapping.imports() {
        names.insert(import.target.clone());
        for source in import.fields.values() {
            binds(source, &mut |name, _| {
                names.insert(name.to_owned());
            });
        }
    }
    let names: Vec<String> = names.into_iter().collect();
    let target = importer
        .configured_target(input.target_tenant, &names)
        .await
        .map_err(|error| failure(&error))?;
    Ok(Loaded {
        sources: header.tables,
        target,
    })
}

/// Evaluates the whole import and fills the report. `None` when a rule blocks it.
async fn prepare<'a>(
    importer: &SyntheticImporter,
    input: &'a Input<'a>,
    loaded: &'a Loaded,
    report: &mut Report,
) -> Result<Option<Prepared<'a>>, Blocker> {
    let Loaded { sources, target } = loaded;
    let mut profiles = BTreeMap::new();
    for (source, name) in &input.mapping.profiles {
        match target.profiles.get(name) {
            Some(id) => {
                profiles.insert(source.clone(), *id);
            }
            None => report.block(Blocker::new("PROFILE_TARGET_MISSING")),
        }
    }
    let plans = resolve(input.mapping, sources, target, report);
    if !report.blockers.is_empty() {
        return Ok(None);
    }
    let (mut reader, verified, identity) = Reader::scan(input, plans, sources, target, profiles)?;
    report.diagnostic_artifact = Some(verified.evidence.clone());
    importer
        .check_run(target.tenant, verified.evidence.run_id)
        .await
        .map_err(|error| failure(&error))?;
    let identity: IdentityPlan = identity.finish(&verified.snapshot_time)?;
    report.identity_projection = Some(identity.evidence());
    let profile_use = identity.profile_use.clone();
    let mut identity = identity.target_plan(
        verified.evidence.run_id,
        verified.commitment,
        target.identity_schema_digest,
    )?;
    // The artifact maps the source's tenant to a new id; a configured target has its own.
    identity.tenant = target.tenant;
    let logins: Vec<String> = identity
        .users
        .iter()
        .flat_map(|user| std::iter::once(&user.email).chain(&user.username))
        .map(|login| login.to_lowercase())
        .collect();
    let users: Vec<Uuid> = identity.users.iter().map(|user| user.identity.target).collect();
    if importer
        .login_exists(target.tenant, &logins, &users)
        .await
        .map_err(|error| failure(&error))?
    {
        report.block(Blocker::new("EXISTING_USER"));
    }
    let mut refusals = Refusals::default();
    reader.bind(importer, target, &mut refusals).await?;
    let (mut tables, total) = reader.evaluate(&mut refusals)?;
    refusals.report(report);
    let mut expected = BTreeMap::<String, u64>::new();
    let mut created = BTreeMap::<String, BTreeSet<Uuid>>::new();
    for (plan, table) in reader.plans.iter().zip(&tables) {
        if plan.import.bind.is_empty() {
            *expected.entry(plan.import.target.clone()).or_default() += table.imported;
            created.entry(plan.import.target.clone()).or_default();
        }
        if report.blockers.is_empty() && table.source_rows != table.imported + table.bound + table.skipped {
            report.block(Blocker::table("SOURCE_COUNT_DIFFERS", table.table.clone()));
        }
    }
    let mut digest = Sha256::new();
    let mut part = |bytes: &[u8]| {
        digest.update((bytes.len() as u64).to_be_bytes());
        digest.update(bytes);
    };
    part(REVISION.as_bytes());
    part(b"configured");
    part(&verified.commitment);
    part(&input.mapping.digest);
    part(target.tenant.as_bytes());
    for (name, id) in input
        .mapping
        .profiles
        .values()
        .filter_map(|name| Some((name, target.profiles.get(name)?)))
    {
        part(name.as_bytes());
        part(id.as_bytes());
    }
    for (name, keys) in &reader.known.bindings {
        for (key, (_, id)) in keys {
            part(name.as_bytes());
            part(key.as_bytes());
            if let Some(id) = id {
                part(id.as_bytes());
                if let Some(bound) = created.get_mut(name) {
                    bound.insert(*id);
                }
            }
        }
    }
    let plan = ImportPlan {
        run: verified.evidence.run_id,
        tenant: target.tenant,
        slug: input.target_tenant.to_owned(),
        source_commit: verified.source_commit,
        source_manifest_digest: verified.commitment,
        target_schema_digest: target.schema_digest,
        plan_digest: digest.finalize().into(),
        configuration_digest: target.configuration_digest,
        collections: target.collections.keys().cloned().collect(),
        created,
        logins,
    };
    // R7: what is left behind, with its row count.
    for source in sources.iter().filter(|source| source.rows > 0) {
        if let Some(Table::Left(disposition)) = input.mapping.tables.get(&source.key) {
            tables.push(TableEvidence::of(source, disposition));
        }
    }
    let ready = report.blockers.is_empty();
    report.data_import = Some(Evidence {
        target_kind: "configured",
        approval: ready.then(|| approval(&plan)),
        profiles: profile_use,
        tables,
    });
    Ok(ready.then_some(Prepared {
        reader,
        plan,
        identity,
        total,
        expected,
    }))
}

fn approval(plan: &ImportPlan) -> String {
    format!("{}.{}", hex(&plan.plan_digest), hex(&plan.configuration_digest))
}

/// `plan`: evaluates everything and names the approval. Refuses a tenant that already has a run
/// of another plan.
pub(crate) async fn plan(
    importer: &SyntheticImporter,
    input: &Input<'_>,
    loaded: &Loaded,
    report: &mut Report,
) -> Result<(), Blocker> {
    if let Some(prepared) = prepare(importer, input, loaded, report).await? {
        importer
            .import_progress(&prepared.plan)
            .await
            .map_err(|error| failure(&error))?;
    }
    Ok(())
}

/// R1, R5: the plan must be the approved one, against the approved configuration.
fn approved(plan: &ImportPlan, given: &str) -> Result<(), Blocker> {
    let expected = approval(plan);
    if given == expected {
        return Ok(());
    }
    let configuration = |text: &str| text.split_once('.').map(|(_, digest)| digest.to_owned());
    Err(Blocker::new(if configuration(given) == configuration(&expected) {
        "PLAN_CHANGED"
    } else {
        "TARGET_CHANGED"
    }))
}

/// `import`: from the journal's checkpoint to the end (R18).
pub(crate) async fn import(
    importer: &SyntheticImporter,
    input: &Input<'_>,
    loaded: &Loaded,
    given: &str,
    report: &mut Report,
) -> Result<(), Blocker> {
    let Some(prepared) = prepare(importer, input, loaded, report).await? else {
        return Ok(());
    };
    let plan = &prepared.plan;
    approved(plan, given)?;
    let failed = |error: MigrationError| failure(&error);
    let mut progress = importer.claim_import(plan).await.map_err(failed)?;
    if progress.phase == Phase::Identity {
        importer
            .import_identity(plan, &prepared.identity)
            .await
            .map_err(failed)?;
        (progress.phase, progress.cursor) = (Phase::Rows, 0);
    }
    for phase in [Phase::Rows, Phase::Links] {
        if progress.phase == phase {
            write_phase(importer, &prepared, phase, progress.cursor)?;
            (progress.phase, progress.cursor) = match phase {
                Phase::Rows => (Phase::Links, 0),
                _ => (Phase::Derived, 0),
            };
        }
    }
    if progress.phase == Phase::Derived {
        importer.finish_import(plan).await.map_err(failed)?;
    }
    Ok(())
}

/// Writes one phase in batches, streaming the artifact from the checkpoint on.
fn write_phase(
    importer: &SyntheticImporter,
    prepared: &Prepared<'_>,
    phase: Phase,
    mut from: i64,
) -> Result<(), Blocker> {
    let start = from;
    let handle = Handle::current();
    let mut rows: Vec<ImportRow<'_>> = Vec::new();
    // Each pending row's table and place, for a refusal.
    let mut places: Vec<(&Plan<'_>, u64)> = Vec::new();
    let mut write = |rows: &mut Vec<ImportRow<'_>>, places: &mut Vec<(&Plan<'_>, u64)>, to: i64, last: bool| {
        let batch = importer.import_batch(&prepared.plan, phase, from, to, std::mem::take(rows), last);
        wait(&handle, batch).map_err(|error| match error {
            MigrationError::Row { index, constraint } => match places.get(index) {
                Some((plan, place)) => Blocker::at(
                    "ROW_REFUSED",
                    plan.source.label.clone(),
                    Place {
                        constraint,
                        rows: Some(1),
                        first_row: Some(*place),
                        ..Place::default()
                    },
                ),
                None => Blocker::new("ROW_REFUSED"),
            },
            error => failure(&error),
        })?;
        places.clear();
        from = to;
        Ok::<(), Blocker>(())
    };
    prepared.reader.rows(|plan, at, place, record| {
        if at < start {
            return Ok(());
        }
        if let Some((mut row, links)) = prepared.reader.import_row(plan, at, record)? {
            if phase == Phase::Links {
                row.body.retain(|name, _| links.contains(name));
            } else {
                for name in &links {
                    row.body.insert(name.clone(), Value::Null);
                }
            }
            if phase == Phase::Rows || !links.is_empty() {
                rows.push(row);
                places.push((plan, place));
            }
        }
        if rows.len() == BATCH {
            write(&mut rows, &mut places, at + 1, false)?;
        }
        Ok(())
    })?;
    write(&mut rows, &mut places, prepared.total, true)
}

/// `verify`: reads every row back in transactions of its own, then the identity rows, the counts
/// and the receipts (R19), after the reindex has ended (R13).
pub(crate) async fn verify(
    importer: &SyntheticImporter,
    input: &Input<'_>,
    loaded: &Loaded,
    report: &mut Report,
) -> Result<(), Blocker> {
    let Some(prepared) = prepare(importer, input, loaded, report).await? else {
        return Ok(());
    };
    let plan = &prepared.plan;
    let failed = |error: MigrationError| failure(&error);
    let deadline = tokio::time::Instant::now() + DERIVED_WAIT;
    while importer.derived_pending(plan).await.map_err(failed)? {
        if tokio::time::Instant::now() > deadline {
            return Err(Blocker::new("REINDEX_PENDING"));
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
    let handle = Handle::current();
    let mut differing = BTreeMap::<String, u64>::new();
    let mut compare = |table: &Plan<'_>, rows: &mut Vec<ImportRow<'_>>| {
        let same = |name: &str, stored: &Value, expected: &Value| match table.collection.field(name).and_then(target_of)
        {
            Some(target) => transform::same(&target.kind, stored, expected),
            None => false,
        };
        let differ = wait(&handle, importer.differing_rows(plan, table.collection, rows, &same))
            .map_err(|error| failure(&error))?;
        rows.clear();
        if differ > 0 {
            *differing.entry(table.source.label.clone()).or_default() += differ;
        }
        Ok::<(), Blocker>(())
    };
    for table in &prepared.reader.plans {
        let mut rows = Vec::new();
        prepared.reader.rows(|of, at, _, record| {
            if of.key != table.key {
                return Ok(());
            }
            rows.extend(prepared.reader.import_row(of, at, record)?.map(|(row, _)| row));
            if rows.len() == BATCH {
                compare(table, &mut rows)?;
            }
            Ok(())
        })?;
        compare(table, &mut rows)?;
    }
    if !differing.is_empty() {
        for (label, rows) in differing {
            let place = Place {
                rows: Some(rows),
                ..Place::default()
            };
            report.block(Blocker::at("TARGET_DIFFERS", label, place));
        }
        return Ok(());
    }
    importer
        .verify_import(plan, &prepared.identity, &prepared.expected)
        .await
        .map_err(failed)
}

/// `abandon` (R21).
pub(crate) async fn abandon(importer: &SyntheticImporter, slug: &str) -> Result<(), Blocker> {
    importer.abandon_import(slug).await.map_err(|error| failure(&error))
}
