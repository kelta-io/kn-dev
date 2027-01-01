//! The rules of `reports`, `report-folders` and `report-shares` beside their shape (kn-dev spec
//! p11/02 R1, R5, R6, R12, R13, R20, R32). **Security path.** Who may write is core-authz's
//! (`sharing::judge`), which runs before these: here a report gets its name, a folder its place,
//! and a share its owner and the check of whom it may name.

use std::collections::BTreeMap;
use std::sync::Arc;

use core_metadata::hooks::{
    DefaultsHook, DeleteGuard, EffectHook, HookContext, HooksBuilder, StoredRead, Trigger, ValidatorHook,
};
use core_metadata::quota::exceeded;
use core_metadata::store::{self, Record, Tx};
use core_metadata::{FieldError, WriteError};
use core_model::Collection;
use futures::FutureExt as _;
use futures::future::BoxFuture;
use kn_audit::Target;
use kn_audit::details::{ReportDeleted, ReportShared, ReportUnshared};
use kn_db::TenantTx;
use kn_outbox::PendingReceipt;
use kn_settings::{Settings, View};
use serde_json::{Map, Value, json};
use uuid::Uuid;

use super::versions::{Versions, keep_last};

/// The saved reports.
pub(crate) const REPORTS: &str = "reports";
/// Their folders.
pub(crate) const FOLDERS: &str = "report-folders";
/// Their shares.
pub(crate) const SHARES: &str = "report-shares";
/// Their runs.
pub(crate) const RUNS: &str = "report-runs";
/// The hook name in the binding snapshot.
pub(crate) const NAME: &str = "report-rules";

/// `409`: a report without an owner has no shares (R12).
pub(crate) const IS_WORKSPACE: &str = "REPORT_IS_WORKSPACE";
/// `400`: who a share or a transfer names is not one it may name (R6, R13, R14).
pub(crate) const GRANTEE: &str = "reportShareGrantee";
/// `400`: a share of the root node (R13).
const EVERYONE: &str = "reportShareEveryone";

const MAX_PER_USER: &str = "reports.max-per-user";
const MAX_SHARES: &str = "reports.max-shares";
const MAX_BYTES: &str = "reports.max-definition-bytes";
/// R5: how deep folders nest.
const MAX_DEPTH: usize = 3;
/// The longest name (R1).
const MAX_NAME: usize = 100;
/// The members of a share that say who gets it, with what the audit trail calls each.
const GRANTEES: [(&str, &str); 3] = [("user", "user"), ("profile", "profile"), ("orgNode", "org-node")];

/// The rules.
pub(crate) struct Rules(Settings);

impl Rules {
    /// Binds the rules.
    pub(crate) fn bind(builder: HooksBuilder, settings: &Settings) -> HooksBuilder {
        let rules = Arc::new(Self(settings.clone()));
        let (folders, shares) = (Arc::new(Folders), Arc::new(Shares(settings.clone())));
        builder
            .defaults(REPORTS, NAME, rules.clone())
            .validator(REPORTS, NAME, rules)
            .effect(REPORTS, NAME, Arc::new(Versions(settings.clone())))
            .delete_guard(REPORTS, NAME, Arc::new(Deleted))
            .validator(FOLDERS, NAME, folders)
            .defaults(SHARES, NAME, shares.clone())
            .validator(SHARES, NAME, shares.clone())
            .effect(SHARES, NAME, shares.clone())
            .delete_guard(SHARES, NAME, shares)
            .effect(core_model::kernel::USERS, NAME, Arc::new(Leaver))
    }
}

pub(super) async fn view(settings: &Settings, tx: &Tx<'_, '_>) -> Result<View, WriteError> {
    let tenant = tx.tenant().ok_or_else(no_tenant)?;
    settings
        .tenant(tenant)
        .await
        .map_err(|error| WriteError::Internal(error.to_string()))
}

pub(super) fn limit(view: &View, key: &str, default: u64) -> i64 {
    i64::try_from(view.u64_or(key, default)).unwrap_or(i64::MAX)
}

pub(super) fn no_tenant() -> WriteError {
    WriteError::Internal("a report is written in a tenant transaction".into())
}

pub(super) fn tenant<'b, 'db>(tx: &'b mut Tx<'_, 'db>) -> Result<&'b mut TenantTx<'db>, WriteError> {
    match tx {
        Tx::Tenant(tx) => Ok(tx),
        Tx::Platform(_) | Tx::PlatformFor(..) => Err(no_tenant()),
    }
}

/// Runs `$query` on the write's connection: a package brings reports and folders too, in a platform
/// transaction.
macro_rules! on_conn {
    ($tx:expr, |$conn:ident| $query:expr) => {
        match $tx {
            Tx::Tenant(tx) => {
                let $conn = tx.conn();
                $query.await
            }
            Tx::Platform(tx) | Tx::PlatformFor(tx, _) => {
                let $conn = tx.conn();
                $query.await
            }
        }
        .map_err(WriteError::Database)
    };
}
pub(super) use on_conn;

pub(super) fn text<'r>(record: &'r Record, field: &str) -> Option<&'r str> {
    record.get(field).and_then(Value::as_str)
}

pub(super) fn id_of(record: &Record, field: &str) -> Option<Uuid> {
    text(record, field).and_then(|id| Uuid::parse_str(id).ok())
}

/// The report's audit target: never its name (R20).
pub(super) fn target(report: Uuid) -> Target {
    Target::new("report", report.to_string(), None)
}

/// Enqueues one of R20's events in the write's transaction.
async fn audit<D: serde::Serialize + Sync>(
    context: &HookContext<'_>,
    tx: &mut Tx<'_, '_>,
    name: &str,
    report: Uuid,
    details: &D,
) -> Result<PendingReceipt, WriteError> {
    let queue = core_metadata::audit::queue(context)?;
    let event = core_metadata::audit::builder(name, context.actor, context.correlation_id, context.client)
        .target(Some(target(report)))
        .details(details)
        .build()
        .map_err(core_metadata::audit::refused)?;
    core_metadata::audit::record(queue, tx, event).await
}

/// A name made from a title (R1): its letters and digits in lower case, `-` between, `report` when
/// that leaves no letter to begin with.
pub(crate) fn slug(title: &str) -> String {
    let mut out = String::new();
    for c in title.chars().flat_map(char::to_lowercase) {
        if out.len() >= MAX_NAME {
            break;
        }
        if c.is_ascii_lowercase() || (c.is_ascii_digit() && !out.is_empty()) {
            out.push(c);
        } else if !out.is_empty() && !out.ends_with('-') {
            out.push('-');
        }
    }
    let name = out.trim_end_matches('-');
    if name.is_empty() {
        "report".to_owned()
    } else {
        name.to_owned()
    }
}

/// Kn-dev spec p11/07 R19: a name with a dot is under a module's id, and only that module's own
/// install writes one.
fn foreign(context: &HookContext<'_>, name: &str) -> Option<FieldError> {
    let (prefix, _) = name.split_once('.')?;
    let module = context
        .pipeline
        .apply()
        .and_then(core_metadata::apply::ApplyContext::module);
    let detail = "A name with a dot is a module's own, and its install writes it";
    (module != Some(prefix)).then(|| FieldError::new("name", "pattern", detail))
}

/// `name`, else the first `name-2`, `name-3`, … that is not in `taken`.
pub(crate) fn free(name: &str, taken: &[String]) -> String {
    let used = |name: &str| taken.iter().any(|taken| taken == name);
    if !used(name) {
        return name.to_owned();
    }
    (2_u32..)
        .map(|n| {
            let tail = format!("-{n}");
            let cut = name.len().min(MAX_NAME - tail.len());
            format!("{}{tail}", name[..cut].trim_end_matches('-'))
        })
        .find(|name| !used(name))
        .unwrap_or_default()
}

/// The names of `owner`'s reports, or of the workspace's, but for `except`'s. Two writes that pick
/// a name there wait for each other.
pub(super) async fn names(
    tx: &mut Tx<'_, '_>,
    owner: Option<Uuid>,
    except: Option<Uuid>,
) -> Result<Vec<String>, WriteError> {
    let of = owner.map_or_else(|| "workspace".to_owned(), |owner| owner.to_string());
    let tenant_id = tx.tenant().ok_or_else(no_tenant)?.as_uuid();
    store::advisory_lock(tx, &format!("reports/{tenant_id}/{of}")).await?;
    let query = sqlx::query_scalar(
        "SELECT name FROM report WHERE tenant_id = $1 AND owner_id IS NOT DISTINCT FROM $2 \
         AND id IS DISTINCT FROM $3",
    )
    .bind(tenant_id)
    .bind(owner)
    .bind(except);
    on_conn!(tx, |conn| query.fetch_all(conn))
}

impl DefaultsHook for Rules {
    fn fill<'a>(
        &'a self,
        _context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        record: &'a mut Record,
    ) -> BoxFuture<'a, Result<(), WriteError>> {
        async move {
            if text(record, "name").is_none() {
                let taken = names(tx, id_of(record, "ownerId"), None).await?;
                let name = free(&slug(text(record, "displayName").unwrap_or_default()), &taken);
                record.insert("name".into(), Value::String(name));
            }
            Ok(())
        }
        .boxed()
    }

    fn reads(&self, _collection: &Collection) -> Vec<StoredRead> {
        StoredRead::each(&Trigger::AnyCreate, REPORTS, &["name", "ownerId"])
    }
}

impl ValidatorHook for Rules {
    fn validate<'a>(
        &'a self,
        context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        before: Option<&'a Record>,
        after: &'a Record,
    ) -> BoxFuture<'a, Result<Vec<FieldError>, WriteError>> {
        async move {
            let changed = |field: &str| before.is_none_or(|before| before.get(field) != after.get(field));
            let owner = id_of(after, "ownerId");
            let mut errors = Vec::new();
            // A person who takes a module's report over keeps its name, and gives it back under another.
            if changed("name") || (changed("ownerId") && owner.is_none()) {
                errors.extend(text(after, "name").and_then(|name| foreign(&context, name)));
            }
            match text(after, "name") {
                None => errors.push(FieldError::new("name", "required", "A report has a name")),
                Some(name) if changed("name") || changed("ownerId") => {
                    if names(tx, owner, id_of(after, "id"))
                        .await?
                        .iter()
                        .any(|taken| taken == name)
                    {
                        return Err(WriteError::Conflict {
                            code: "UNIQUE_VIOLATION",
                            detail: "Another report has this name".into(),
                            meta: Map::from_iter([("fields".to_owned(), json!(["name"]))]),
                        });
                    }
                }
                Some(_) => {}
            }
            let view = view(&self.0, tx).await?;
            // A save through the API met the checker; this also holds a config apply to the size.
            if changed("definition") {
                let bytes = after
                    .get("definition")
                    .map_or(0, |definition| definition.to_string().len());
                let max = view.u64_or(MAX_BYTES, 262_144);
                if u64::try_from(bytes).unwrap_or(u64::MAX) > max {
                    let detail = format!("The definition is over {max} bytes");
                    errors.push(FieldError::new("definition", "maxLength", detail));
                }
            }
            if let (true, Some(owner)) = (changed("ownerId"), owner) {
                let limit = limit(&view, MAX_PER_USER, 200);
                let held = i64::try_from(names(tx, Some(owner), id_of(after, "id")).await?.len()).unwrap_or(i64::MAX);
                if held >= limit {
                    return Err(exceeded(MAX_PER_USER, "Reports a person owns", limit, held, None));
                }
            }
            Ok(errors)
        }
        .boxed()
    }

    fn reads(&self, _collection: &Collection) -> Vec<StoredRead> {
        let mut reads = StoredRead::each(&Trigger::AnyCreate, REPORTS, &["name", "ownerId"]);
        reads.extend(StoredRead::each(
            &Trigger::AnyUpdate,
            REPORTS,
            &["name", "ownerId", "definition"],
        ));
        reads
    }
}

/// `report.deleted`, when it is not its owner who deletes it (R20).
struct Deleted;

impl DeleteGuard for Deleted {
    fn check<'a>(
        &'a self,
        _context: HookContext<'a>,
        _tx: &'a mut Tx<'_, '_>,
        _record: &'a Record,
        _confirmed: bool,
    ) -> BoxFuture<'a, Result<(), WriteError>> {
        Box::pin(async { Ok(()) })
    }

    fn reads(&self, _collection: &Collection) -> Vec<StoredRead> {
        StoredRead::each(&Trigger::Delete, REPORTS, &["ownerId"])
    }

    fn prepare<'a>(
        &'a self,
        context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        record: &'a Record,
    ) -> BoxFuture<'a, Result<Vec<PendingReceipt>, WriteError>> {
        async move {
            let owner = id_of(record, "ownerId");
            let Some(report) = id_of(record, "id") else {
                return Ok(Vec::new());
            };
            let by = tx.tenant().and_then(|tenant| context.actor.stamp(tenant));
            if owner.is_some() && owner == by {
                return Ok(Vec::new());
            }
            let details = ReportDeleted { owned: owner.is_some() };
            Ok(vec![audit(&context, tx, "report.deleted", report, &details).await?])
        }
        .boxed()
    }
}

/// R5: three levels, and no folder inside itself.
struct Folders;

/// Whether putting `folder` under `parent` keeps every folder within [`MAX_DEPTH`]; `parents` are
/// the folders as stored.
fn fits(parents: &BTreeMap<Uuid, Option<Uuid>>, folder: Option<Uuid>, parent: Option<Uuid>) -> bool {
    let above = |from: Option<Uuid>| {
        let mut at = from;
        let mut depth = 0;
        while let Some(id) = at {
            if Some(id) == folder || depth > MAX_DEPTH {
                return None;
            }
            depth += 1;
            at = parents.get(&id).copied().flatten();
        }
        Some(depth)
    };
    // The levels from `folder` down.
    let mut level: Vec<Uuid> = folder.into_iter().collect();
    let mut below = 1;
    loop {
        level = parents
            .iter()
            .filter(|(_, parent)| parent.is_some_and(|parent| level.contains(&parent)))
            .map(|(id, _)| *id)
            .collect();
        if level.is_empty() || below > MAX_DEPTH {
            break;
        }
        below += 1;
    }
    above(parent).is_some_and(|above| above + below <= MAX_DEPTH)
}

impl ValidatorHook for Folders {
    fn validate<'a>(
        &'a self,
        context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        before: Option<&'a Record>,
        after: &'a Record,
    ) -> BoxFuture<'a, Result<Vec<FieldError>, WriteError>> {
        async move {
            let named = before
                .is_none()
                .then(|| foreign(&context, text(after, "name").unwrap_or_default()))
                .flatten();
            if let Some(error) = named {
                return Ok(vec![error]);
            }
            let parent = id_of(after, "parent");
            if parent.is_none() || before.is_some_and(|before| before.get("parent") == after.get("parent")) {
                return Ok(Vec::new());
            }
            let tenant_id = tx.tenant().ok_or_else(no_tenant)?.as_uuid();
            store::advisory_lock(tx, &format!("report-folders/{tenant_id}")).await?;
            let query = sqlx::query_as("SELECT id, parent_id FROM report_folder WHERE tenant_id = $1").bind(tenant_id);
            let parents: Vec<(Uuid, Option<Uuid>)> = on_conn!(tx, |conn| query.fetch_all(conn))?;
            Ok(if fits(&parents.into_iter().collect(), id_of(after, "id"), parent) {
                Vec::new()
            } else {
                let detail = format!("Folders nest at most {MAX_DEPTH} levels, and never in themselves");
                vec![FieldError::new(
                    "parent",
                    core_metadata::guards::references::REFERENCE,
                    detail,
                )]
            })
        }
        .boxed()
    }

    fn reads(&self, _collection: &Collection) -> Vec<StoredRead> {
        StoredRead::each(&Trigger::Field("parent".into()), FOLDERS, &["parent"])
    }
}

/// The shares (R6, R12, R13).
struct Shares(Settings);

fn grantee(share: &Record) -> Option<(&'static str, &'static str, Uuid)> {
    let mut named = GRANTEES
        .iter()
        .filter_map(|(field, kind)| Some((*field, *kind, id_of(share, field)?)));
    named.next().filter(|_| named.next().is_none())
}

/// Whether `user` can get a report from a caller at `node`: active, a person, and in the
/// directory of the caller's node when that is not the root (R13, R18).
const USER: &str = "SELECT EXISTS(SELECT 1 FROM platform_user WHERE tenant_id = $1 AND id = $2 \
     AND status = 'ACTIVE' AND user_type IN ('INTERNAL', 'PORTAL'))";
/// Whether an active profile that is no service principal's.
const PROFILE: &str = "SELECT EXISTS(SELECT 1 FROM profile WHERE tenant_id = $1 AND id = $2 \
     AND NOT EXISTS (SELECT 1 FROM platform_user u WHERE u.tenant_id = $1 AND u.profile_id = $2 \
     AND u.user_type = 'SERVICE'))";

async fn exists(tx: &mut TenantTx<'_>, sql: &'static str, id: Uuid) -> Result<bool, WriteError> {
    let tenant = tx.tenant().as_uuid();
    sqlx::query_scalar(sql)
        .bind(tenant)
        .bind(id)
        .fetch_one(tx.conn())
        .await
        .map_err(WriteError::Database)
}

/// R13: whether a share written at this binding may name the grantee, as R18 would have found it.
pub(super) async fn may_name(tx: &mut TenantTx<'_>, field: &str, id: Uuid) -> Result<bool, WriteError> {
    let (node, root) = (tx.node(), tx.is_root());
    let database = WriteError::Database;
    Ok(match field {
        "user" => {
            exists(tx, USER, id).await?
                && (root
                    || core_authz::node_admin::in_directory(tx, node, id)
                        .await
                        .map_err(database)?)
        }
        "profile" => root && exists(tx, PROFILE, id).await?,
        _ => core_authz::node_admin::in_subtree(tx, node, id, false)
            .await
            .map_err(database)?,
    })
}

impl DefaultsHook for Shares {
    fn fill<'a>(
        &'a self,
        _context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        record: &'a mut Record,
    ) -> BoxFuture<'a, Result<(), WriteError>> {
        async move {
            let Some(report) = id_of(record, "report") else {
                return Ok(());
            };
            let tx = tenant(tx)?;
            let id = tx.tenant().as_uuid();
            let owner: Option<Option<Uuid>> =
                sqlx::query_scalar("SELECT owner_id FROM report WHERE tenant_id = $1 AND id = $2")
                    .bind(id)
                    .bind(report)
                    .fetch_optional(tx.conn())
                    .await
                    .map_err(WriteError::Database)?;
            let owner = owner.ok_or(WriteError::NotFound)?.ok_or_else(|| WriteError::Conflict {
                code: IS_WORKSPACE,
                detail: "A workspace report is open to everyone; it has no shares".into(),
                meta: Map::new(),
            })?;
            record.insert("ownerId".into(), Value::String(owner.to_string()));
            Ok(())
        }
        .boxed()
    }

    fn reads(&self, _collection: &Collection) -> Vec<StoredRead> {
        StoredRead::each(&Trigger::AnyCreate, REPORTS, &["ownerId"])
    }
}

impl ValidatorHook for Shares {
    fn validate<'a>(
        &'a self,
        context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        before: Option<&'a Record>,
        after: &'a Record,
    ) -> BoxFuture<'a, Result<Vec<FieldError>, WriteError>> {
        async move {
            let refused = |field: &str, code: &str, detail: &str| Ok(vec![FieldError::new(field, code, detail)]);
            let Some((field, _, id)) = grantee(after) else {
                return refused("user", GRANTEE, "A share names one person, profile or org node");
            };
            if after.get("includeBelow") == Some(&Value::Bool(true)) && field != "orgNode" {
                return refused("includeBelow", GRANTEE, "Only an org node has nodes below it");
            }
            // The grantee never changes, and a transfer moves the shares as they are.
            if before.is_some() || context.transfer {
                return Ok(Vec::new());
            }
            let Some(report) = id_of(after, "report") else {
                return Ok(Vec::new());
            };
            let limit = limit(&view(&self.0, tx).await?, MAX_SHARES, 50);
            store::advisory_lock(tx, &format!("report-shares/{report}")).await?;
            let tx = tenant(tx)?;
            let tenant_id = tx.tenant().as_uuid();
            if field == "orgNode" && id == tenant_id {
                return refused(
                    field,
                    EVERYONE,
                    "Everyone works at the top of the organization: make it a workspace report instead",
                );
            }
            if id_of(after, "ownerId") == Some(id) || !may_name(tx, field, id).await? {
                return refused(field, GRANTEE, "This cannot be given a report here");
            }
            let shares: Vec<(Option<Uuid>, Option<Uuid>, Option<Uuid>)> = sqlx::query_as(
                "SELECT user_id, profile_id, node_id FROM report_share WHERE tenant_id = $1 AND report_id = $2",
            )
            .bind(tenant_id)
            .bind(report)
            .fetch_all(tx.conn())
            .await
            .map_err(WriteError::Database)?;
            let mine = GRANTEES.map(|(name, _)| (name == field).then_some(id));
            if shares
                .iter()
                .any(|(user, profile, node)| [*user, *profile, *node] == mine)
            {
                return Err(WriteError::Conflict {
                    code: core_metadata::guards::references::UNIQUE_VIOLATION,
                    detail: "The report is already shared with them".into(),
                    meta: Map::new(),
                });
            }
            let held = i64::try_from(shares.len()).unwrap_or(i64::MAX);
            if held >= limit {
                return Err(exceeded(MAX_SHARES, "Shares of a report", limit, held, None));
            }
            Ok(Vec::new())
        }
        .boxed()
    }

    fn reads(&self, _collection: &Collection) -> Vec<StoredRead> {
        StoredRead::each(&Trigger::AnyCreate, SHARES, &["report", "user", "profile", "orgNode"])
    }
}

impl EffectHook for Shares {
    fn after_write<'a>(
        &'a self,
        context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        previous: Option<&'a Record>,
        stored: &'a Record,
    ) -> BoxFuture<'a, Result<Vec<PendingReceipt>, WriteError>> {
        async move {
            let same = previous.is_some_and(|previous| {
                ["access", "includeBelow"]
                    .iter()
                    .all(|field| previous.get(*field) == stored.get(*field))
            });
            let (Some(report), Some((_, kind, id)), false) = (id_of(stored, "report"), grantee(stored), same) else {
                return Ok(Vec::new());
            };
            let details = ReportShared {
                grantee: kind.to_owned(),
                grantee_id: id,
                include_below: stored.get("includeBelow") == Some(&Value::Bool(true)),
                access: text(stored, "access").unwrap_or_default().to_owned(),
            };
            Ok(vec![audit(&context, tx, "report.shared", report, &details).await?])
        }
        .boxed()
    }
}

impl DeleteGuard for Shares {
    fn check<'a>(
        &'a self,
        _context: HookContext<'a>,
        _tx: &'a mut Tx<'_, '_>,
        _record: &'a Record,
        _confirmed: bool,
    ) -> BoxFuture<'a, Result<(), WriteError>> {
        Box::pin(async { Ok(()) })
    }

    fn reads(&self, _collection: &Collection) -> Vec<StoredRead> {
        StoredRead::each(&Trigger::Delete, SHARES, &["report", "user", "profile", "orgNode"])
    }

    fn prepare<'a>(
        &'a self,
        context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        record: &'a Record,
    ) -> BoxFuture<'a, Result<Vec<PendingReceipt>, WriteError>> {
        async move {
            let (Some(report), Some((_, kind, id))) = (id_of(record, "report"), grantee(record)) else {
                return Ok(Vec::new());
            };
            let details = ReportUnshared {
                grantee: kind.to_owned(),
                grantee_id: id,
            };
            Ok(vec![audit(&context, tx, "report.unshared", report, &details).await?])
        }
        .boxed()
    }
}

/// Someone who left (R16): once they are anonymized, their reports nobody else can open go, and so
/// do the shares that name them. A shared report stays with its shares until an administrator gives
/// it to someone. Their runs and the results go with their other personal rows.
struct Leaver;

impl EffectHook for Leaver {
    fn after_write<'a>(
        &'a self,
        context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        previous: Option<&'a Record>,
        stored: &'a Record,
    ) -> BoxFuture<'a, Result<Vec<PendingReceipt>, WriteError>> {
        async move {
            let left = |user: &Record| text(user, "status") == Some(core_identity_data::users::ANONYMIZED);
            let (Some(user), true, false) = (id_of(stored, "id"), left(stored), previous.is_some_and(left)) else {
                return Ok(Vec::new());
            };
            let tenant_id = tx.tenant().ok_or_else(no_tenant)?.as_uuid();
            let shares = sqlx::query("DELETE FROM report_share WHERE tenant_id = $1 AND user_id = $2")
                .bind(tenant_id)
                .bind(user);
            on_conn!(tx, |conn| shares.execute(conn))?;
            let reports = sqlx::query_scalar(
                "DELETE FROM report r WHERE r.tenant_id = $1 AND r.owner_id = $2 AND NOT EXISTS \
                 (SELECT 1 FROM report_share s WHERE s.tenant_id = $1 AND s.report_id = r.id) RETURNING r.id",
            )
            .bind(tenant_id)
            .bind(user);
            let gone: Vec<Uuid> = on_conn!(tx, |conn| reports.fetch_all(conn))?;
            // One that stays with its shares keeps what it says now (kn-dev spec p11/04 R8).
            keep_last(tx, user).await?;
            let mut receipts = Vec::with_capacity(gone.len());
            for report in gone {
                receipts.push(audit(&context, tx, "report.deleted", report, &ReportDeleted { owned: true }).await?);
            }
            Ok(receipts)
        }
        .boxed()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// R1: a name from a title, and a free one when it is taken.
    #[test]
    fn names_come_from_titles() {
        for (title, name) in [
            ("Bookings by region", "bookings-by-region"),
            ("  2026: Q1 & Q2  ", "q1-q2"),
            ("Übersicht", "bersicht"),
            ("売上", "report"),
            ("--", "report"),
        ] {
            assert_eq!(slug(title), name, "{title}");
        }
        assert_eq!(slug(&"a".repeat(300)).len(), MAX_NAME);
        let taken = ["a", "a-2", "b"].map(str::to_owned);
        assert_eq!(free("a", &taken), "a-3");
        assert_eq!(free("c", &taken), "c");
        let long = "x".repeat(MAX_NAME);
        let next = free(&long, std::slice::from_ref(&long));
        assert_eq!((next.len(), next.ends_with("x-2")), (MAX_NAME, true));
    }

    /// R5: three levels, counting what a moved folder holds, and no cycle.
    #[test]
    fn folders_nest_three_deep() {
        let [a, b, c, d, e] = [(); 5].map(|()| Uuid::now_v7());
        let parents = BTreeMap::from([(a, None), (b, Some(a)), (c, Some(b)), (d, None), (e, Some(d))]);
        assert!(fits(&parents, None, Some(b)));
        assert!(!fits(&parents, None, Some(c)));
        assert!(fits(&parents, Some(e), Some(b)));
        assert!(fits(&parents, Some(d), Some(a)));
        assert!(!fits(&parents, Some(d), Some(b)));
        assert!(!fits(&parents, Some(a), Some(c)));
        assert!(!fits(&parents, Some(a), Some(a)));
    }
}
