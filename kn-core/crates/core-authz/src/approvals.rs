//! The read scope of approval requests and assignments (kn-dev spec p3/11 C13, a security path)
//! and a pending approver's read of an owner-scoped record (C14). [`crate::read_scope`] is still
//! the one maker of a scope: it calls [`participants`] and [`pending_approver`] alone.
//!
//! A request is read by its submitter, its approvers (any step), an approvals admin
//! (`MANAGE_APPROVALS`) and the readers of its record; an assignment by its approver, its
//! request's submitter, an approvals admin and the readers of its record. A record's reader is a
//! caller whose bundle decision reads every row of the record's collection; on an owner-scoped
//! collection the record's requests are read by the participants alone.

use core_model::Collection;
use core_query::grammar::{Condition, query_field};
use core_query::{Operator, Typed};
use uuid::Uuid;

/// The requests' collection.
pub const REQUESTS: &str = "approval-requests";
/// The assignments' collection.
pub const ASSIGNMENTS: &str = "approval-assignments";
/// The approvals admin's permission (Q1, C17).
pub const MANAGE_APPROVALS: &str = "MANAGE_APPROVALS";

/// Whether `collection` is read through [`participants`].
pub fn is_scoped(collection: &str) -> bool {
    collection == REQUESTS || collection == ASSIGNMENTS
}

/// Approval readers may see the names of submitters on the rows they can see. This does not
/// grant reads of user records, and never looks up linkage the projection withheld.
pub(crate) async fn label_submitters(
    tx: &mut kn_db::TenantTx<'_>,
    resources: &mut [serde_json::Value],
) -> Result<(), core_api::ApiError> {
    use serde_json::{Value, json};
    use std::collections::{HashMap, HashSet};

    fn submitter(resource: &Value) -> Option<Uuid> {
        let linkage = resource.pointer("/relationships/submittedBy/data")?;
        if linkage.get("type")?.as_str()? != "users" {
            return None;
        }
        Uuid::parse_str(linkage.get("id")?.as_str()?).ok()
    }

    let ids: Vec<_> = resources
        .iter()
        .filter_map(submitter)
        .collect::<HashSet<_>>()
        .into_iter()
        .collect();
    if ids.is_empty() {
        return Ok(());
    }

    let rows: Vec<(Uuid, Option<String>, Option<String>)> =
        sqlx::query_as("SELECT id, first_name, last_name FROM platform_user WHERE tenant_id = $1 AND id = ANY($2)")
            .bind(tx.tenant().as_uuid())
            .bind(&ids)
            .fetch_all(tx.conn())
            .await
            .map_err(|error| core_api::ApiError::internal(&error))?;
    let labels: HashMap<_, _> = rows
        .into_iter()
        .map(|(id, first, last)| {
            let label = core_identity_data::me::display_name(first.as_deref(), last.as_deref(), "");
            (id, label)
        })
        .filter(|(_, label)| !label.is_empty())
        .collect();

    for resource in resources {
        if let Some(label) = submitter(resource).and_then(|id| labels.get(&id))
            && let Some(relationship) = resource
                .pointer_mut("/relationships/submittedBy")
                .and_then(Value::as_object_mut)
        {
            relationship.insert("meta".to_owned(), json!({ "label": label }));
        }
    }
    Ok(())
}

/// Whether `params` filter by `field` (`filter[<field>]` or any of its operators).
fn filters_by(params: &[(String, String)], field: &str) -> bool {
    let plain = format!("filter[{field}]");
    params.iter().any(|(name, _)| {
        name == &plain
            || name
                .strip_prefix(plain.as_str())
                .is_some_and(|rest| rest.starts_with('['))
    })
}

/// C13 (kn-dev spec p3/12 C5): the record path `filter[collection]` and `filter[record]` takes
/// both or neither, `400 required` at the missing one, before any read.
pub fn record_path(params: &[(String, String)]) -> Result<(), core_api::ApiError> {
    match (filters_by(params, "collection"), filters_by(params, "record")) {
        (true, false) => Err(core_api::ApiError::required_parameter(
            "filter[record]",
            "filter[collection] needs filter[record]",
        )),
        (false, true) => Err(core_api::ApiError::required_parameter(
            "filter[collection]",
            "filter[record] needs filter[collection]",
        )),
        _ => Ok(()),
    }
}

/// What the bundle says of one caller for the two collections.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ApprovalReach {
    /// The caller's profile holds `MANAGE_APPROVALS`: every row.
    pub admin: bool,
    /// The user collections whose every row the caller reads (no owner condition).
    pub collections: Vec<String>,
}

/// C13: the row condition of `collection` for `caller` of `tenant`; `None` for an approvals admin
/// (every row). A field the collection does not serve denies (`Some(Nothing)`).
pub fn participants(collection: &Collection, tenant: Uuid, caller: Uuid, reach: &ApprovalReach) -> Option<Condition> {
    if reach.admin {
        return None;
    }
    let is = |name: &str| {
        query_field(collection, name).map(|field| Condition::Compare {
            field,
            op: Operator::Eq,
            value: Typed::Uuid(caller),
        })
    };
    let mut any = Vec::new();
    match collection.name() {
        REQUESTS => {
            any.extend(is("submittedBy"));
            any.push(Condition::Assigned {
                tenant,
                approver: caller,
            });
        }
        ASSIGNMENTS => {
            any.extend(is("approver"));
            any.extend(is("submittedBy"));
        }
        _ => return Some(Condition::Nothing),
    }
    if !reach.collections.is_empty()
        && let Some(field) = query_field(collection, "collection")
    {
        any.push(Condition::In {
            field,
            values: reach.collections.iter().cloned().map(Typed::Text).collect(),
        });
    }
    Some(Condition::Any(any))
}

/// C14: `owner` or the caller a pending approver of the row, on a read of user collection
/// `collection` by user `caller` of `tenant`. Every other read keeps `owner` as it is.
pub fn pending_approver(collection: &Collection, tenant: Uuid, caller: Uuid, owner: Condition) -> Condition {
    if collection.origin != core_model::Origin::User {
        return owner;
    }
    Condition::Any(vec![
        owner,
        Condition::PendingApprover {
            tenant,
            collection: collection.name().to_owned(),
            approver: caller,
            pending: None,
        },
    ])
}

/// What the approvals hooks ask of a writer's authorization (kn-dev spec p3/11 C3, C5, C6, C8,
/// C12): one place that reads the bundle for them, so core-approvals never decides access itself.
#[derive(Clone, Debug)]
pub struct Authority(std::sync::Arc<crate::runtime::TenantAuthorization>);

/// The user a hook's write acts for, and the bundle its evidence was admitted under.
#[derive(Clone, Debug)]
pub struct Writer {
    principal: core_identity_data::me::Principal,
    stamp: core_model::AuthorizationVersion,
}

impl Writer {
    /// The user.
    pub fn user(&self) -> Uuid {
        self.principal.user_id
    }

    /// The user holds this permission in the assignment for the approval request.
    pub fn holds(&self, permission: &str) -> bool {
        self.principal.has(permission)
    }

    /// Whether the user is an approvals admin (`MANAGE_APPROVALS`, C8, C13).
    pub fn admin(&self) -> bool {
        self.principal.has(MANAGE_APPROVALS)
    }
}

fn converging() -> core_metadata::WriteError {
    core_metadata::WriteError::Unavailable {
        code: "DATABASE_BUSY",
        detail: "Authorization is converging; retry shortly".into(),
        retry_after_secs: 1,
    }
}

fn tenant_tx<'t, 'db>(
    tx: &'t mut core_metadata::store::Tx<'_, 'db>,
) -> Result<&'t mut kn_db::TenantTx<'db>, core_metadata::WriteError> {
    match tx {
        core_metadata::store::Tx::Tenant(t) => Ok(t),
        _ => Err(core_metadata::WriteError::Internal(
            "approvals are written in a tenant transaction".into(),
        )),
    }
}

impl Authority {
    /// The authority of `authorization`, wired once in `main()`.
    pub fn new(authorization: std::sync::Arc<crate::runtime::TenantAuthorization>) -> Self {
        Self(authorization)
    }

    /// The user `context`'s write acts for; `None` for a platform writer. A guest or a platform
    /// administrator is `403`: approvals are a tenant user's.
    pub async fn writer(
        &self,
        context: &core_metadata::hooks::HookContext<'_>,
        tx: &mut core_metadata::store::Tx<'_, '_>,
    ) -> Result<Option<Writer>, core_metadata::WriteError> {
        let found = crate::records::writer_of(context, tenant_tx(tx)?).await?;
        Ok(found.map(|(principal, stamp)| Writer { principal, stamp }))
    }

    /// Collection `name` as `writer`'s bundle serves it; `None` when it serves none.
    pub fn collection(&self, writer: &Writer, name: &str) -> Result<Option<Collection>, core_metadata::WriteError> {
        let subject = crate::compiler::Subject::User(&writer.principal);
        let decided = self
            .0
            .target_decision(writer.principal.tenant_id, subject, writer.stamp, name)
            .ok_or_else(converging)?;
        Ok(decided.map(|decided| decided.collection))
    }

    /// C3 (1): record `id` of `collection` (from [`Self::collection`]) as `writer` reaches it to
    /// submit it, locked `FOR UPDATE` (C7's order: the record first). A record the writer cannot
    /// read is `404`, one they cannot update `403`.
    pub async fn submittable(
        &self,
        writer: &Writer,
        tx: &mut core_metadata::store::Tx<'_, '_>,
        collection: &Collection,
        id: Uuid,
    ) -> Result<core_metadata::store::Record, core_metadata::WriteError> {
        use crate::compiler::Decision;
        use core_metadata::WriteError;
        let tenant = writer.principal.tenant_id;
        let subject = crate::compiler::Subject::User(&writer.principal);
        let decide = |action| {
            self.0
                .row_decision(tenant, subject, writer.stamp, collection, action)
                .ok_or_else(converging)
        };
        let read = decide(crate::access::Action::Read)?;
        if matches!(read, Decision::Deny) {
            return Err(WriteError::NotFound);
        }
        let record = core_metadata::store::find(tx, collection, id, true)
            .await?
            .ok_or(WriteError::NotFound)?;
        if let Decision::Conditions(condition) = &read
            && !crate::records::owner_scoped(collection, Some(&record), condition)
        {
            return Err(WriteError::NotFound);
        }
        let forbidden = || WriteError::Forbidden(crate::records::forbidden_detail("edit", collection.name()));
        match decide(crate::access::Action::Edit)? {
            Decision::All(_) => {}
            Decision::Deny => return Err(forbidden()),
            Decision::Conditions(condition) => {
                if !crate::records::owner_scoped(collection, Some(&record), &condition) {
                    return Err(forbidden());
                }
            }
        }
        Ok(record)
    }

    /// C5, C6: whether `user` may decide on a record of `collection` now: an `ACTIVE` user of
    /// the tenant with `API_ACCESS` whose bundle decision reads the collection, judged under
    /// `writer`'s bundle.
    pub async fn available(
        &self,
        writer: &Writer,
        tx: &mut core_metadata::store::Tx<'_, '_>,
        user: Uuid,
        collection: &Collection,
        assignment: Option<Uuid>,
    ) -> Result<bool, core_metadata::WriteError> {
        // Kn-dev spec p9/06 R28: another approver is judged through the assignment that covers
        // the record's node (`assignment`), not their root one, which they may not hold.
        let bound = assignment.map_or(core_identity_data::assignments::Bound::Root, |id| {
            core_identity_data::assignments::Bound::Assignment(id)
        });
        let principal = if user == writer.principal.user_id {
            writer.principal.clone()
        } else {
            match crate::principal::read_bound(tenant_tx(tx)?, user, false, bound)
                .await
                .map_err(core_metadata::WriteError::Database)?
            {
                Some(principal) => principal,
                None => return Ok(false),
            }
        };
        if principal.status != "ACTIVE" || !principal.has("API_ACCESS") {
            return Ok(false);
        }
        if collection.name() == "llm-calls" {
            // The assignment itself grants the narrowly scoped proposal read (p10/12 R27).
            return Ok(true);
        }
        let read = self
            .0
            .row_decision(
                principal.tenant_id,
                crate::compiler::Subject::User(&principal),
                writer.stamp,
                collection,
                crate::access::Action::Read,
            )
            .ok_or_else(converging)?;
        Ok(!matches!(read, crate::compiler::Decision::Deny))
    }

    /// C12: whether `writer` could write `field` of `collection` themselves: the collection's
    /// `edit` action (on an owner-scoped collection, as an owner-exempt profile) and the field
    /// writable to them in the compiled bundle, `systemMaintained` aside.
    pub fn may_write(
        &self,
        writer: &Writer,
        collection: &Collection,
        field: &str,
    ) -> Result<bool, core_metadata::WriteError> {
        let tenant = writer.principal.tenant_id;
        let subject = crate::compiler::Subject::User(&writer.principal);
        let edit = self
            .0
            .row_decision(tenant, subject, writer.stamp, collection, crate::access::Action::Edit)
            .ok_or_else(converging)?;
        if !matches!(edit, crate::compiler::Decision::All(_)) {
            return Ok(false);
        }
        let admissions = self
            .0
            .subject_admissions(tenant, subject, writer.stamp, collection)
            .ok_or_else(converging)?;
        Ok(admissions
            .entry(collection.name())
            .is_some_and(|entry| entry.can_read() && !entry.restricts(field)))
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use core_model::SystemCollectionRegistry;
    use core_query::eval::{Image, condition};
    use serde_json::json;

    use super::*;

    fn registry() -> SystemCollectionRegistry {
        use core_model::package::{CORE_FILES, CORE_VERSION};
        let files: Vec<_> = CORE_FILES
            .iter()
            .filter(|(path, _)| !path.starts_with("platform/"))
            .copied()
            .collect();
        let package = core_model::Package::parse(&files, &core_model::kernel::collections(), CORE_VERSION).unwrap();
        SystemCollectionRegistry::build(
            package,
            Vec::new(),
            &[],
            core_model::registry::DEFAULT_REGEX_BACKTRACK_LIMIT,
        )
        .unwrap()
    }

    fn image(value: serde_json::Value) -> Image {
        value.as_object().unwrap().clone()
    }

    /// C13: an approvals admin reads every row; anyone else the rows they take part in, and the
    /// requests or assignments of a collection whose every row they read.
    #[test]
    fn scope_admits_submitter_approver_admin() {
        let registry = registry();
        let requests = registry.get(REQUESTS).unwrap();
        let assignments = registry.get(ASSIGNMENTS).unwrap();
        let (tenant, caller, other) = (Uuid::now_v7(), Uuid::now_v7(), Uuid::now_v7());
        let admin = ApprovalReach {
            admin: true,
            collections: Vec::new(),
        };
        assert_eq!(participants(requests, tenant, caller, &admin), None);
        assert_eq!(participants(assignments, tenant, caller, &admin), None);

        let member = ApprovalReach::default();
        let mine = participants(assignments, tenant, caller, &member).unwrap();
        let row = |approver: Uuid, submitter: Uuid, collection: &str| {
            image(
                json!({"approver": approver.to_string(), "submittedBy": submitter.to_string(),
                "collection": collection}),
            )
        };
        assert_eq!(condition(&mine, &row(caller, other, "widgets")), Some(true));
        assert_eq!(condition(&mine, &row(other, caller, "widgets")), Some(true));
        assert_eq!(condition(&mine, &row(other, other, "widgets")), Some(false));

        // A request's approvers are not in its image: a stranger's request is undecidable in
        // memory and decided by SQL.
        let request = |submitter: Uuid, collection: &str| {
            image(json!({"submittedBy": submitter.to_string(), "collection": collection}))
        };
        let scope = participants(requests, tenant, caller, &member).unwrap();
        assert_eq!(condition(&scope, &request(caller, "widgets")), Some(true));
        assert_eq!(condition(&scope, &request(other, "widgets")), None);

        let reader = ApprovalReach {
            admin: false,
            collections: vec!["widgets".into()],
        };
        let scope = participants(requests, tenant, caller, &reader).unwrap();
        assert_eq!(condition(&scope, &request(other, "widgets")), Some(true));
        assert_eq!(condition(&scope, &request(other, "gadgets")), None);
        let scope = participants(assignments, tenant, caller, &reader).unwrap();
        assert_eq!(condition(&scope, &row(other, other, "widgets")), Some(true));
        assert_eq!(condition(&scope, &row(other, other, "gadgets")), Some(false));

        // Any other collection admits nothing through this scope.
        let users = registry.get("users").unwrap();
        assert_eq!(participants(users, tenant, caller, &member), Some(Condition::Nothing));
    }

    /// C14: the pending-approver branch joins the owner condition of a user collection only, and
    /// in memory it is decided only from a loaded pending set.
    #[test]
    fn pending_approver_admits_only_its_record() {
        let registry = registry();
        let (tenant, caller) = (Uuid::now_v7(), Uuid::now_v7());
        let users = registry.get("users").unwrap();
        assert_eq!(
            pending_approver(users, tenant, caller, Condition::Nothing),
            Condition::Nothing
        );
        let spec: core_model::CollectionSpec = serde_json::from_value(json!({
            "name": "widgets", "displayName": "Widgets", "table": "widgets", "kind": "data",
            "fields": [{"name": "title", "type": "STRING"}]
        }))
        .unwrap();
        let widgets = registry.resolve_user(&spec).unwrap();
        let branch = pending_approver(&widgets, tenant, caller, Condition::Nothing);
        let Condition::Any(any) = &branch else {
            panic!("{branch:?}")
        };
        assert_eq!(any.len(), 2);
        assert_eq!(
            any[1],
            Condition::PendingApprover {
                tenant,
                collection: "widgets".into(),
                approver: caller,
                pending: None,
            }
        );
        let (a, b) = (Uuid::now_v7(), Uuid::now_v7());
        let record = |id: Uuid| image(json!({"id": id.to_string()}));
        assert_eq!(condition(&branch, &record(a)), None, "no pending set: undecidable");
        let loaded = Condition::PendingApprover {
            tenant,
            collection: "widgets".into(),
            approver: caller,
            pending: Some(std::sync::Arc::new([a].into_iter().collect())),
        };
        assert_eq!(condition(&loaded, &record(a)), Some(true));
        assert_eq!(condition(&loaded, &record(b)), Some(false));
    }

    /// Kn-dev spec p3/12 C5: `filter[collection]` and `filter[record]` take both or neither, in
    /// any operator form, `400 required` at the missing one; other filters are free.
    #[test]
    fn record_path_needs_both_filters() {
        let params = |names: &[&str]| -> Vec<(String, String)> {
            names.iter().map(|name| ((*name).to_owned(), "x".to_owned())).collect()
        };
        let refused = |names: &[&str]| {
            let error = record_path(&params(names)).unwrap_err();
            (
                error.status().as_u16(),
                error.code().to_owned(),
                error.errors()[0]["source"]["parameter"].clone(),
            )
        };
        assert!(record_path(&params(&[])).is_ok());
        assert!(record_path(&params(&["filter[approver][eq]", "filter[status]", "sort"])).is_ok());
        assert!(record_path(&params(&["filter[collection][eq]", "filter[record][eq]"])).is_ok());
        assert!(record_path(&params(&["filter[collection]", "filter[record]"])).is_ok());
        assert_eq!(
            refused(&["filter[collection][eq]"]),
            (400, "required".to_owned(), serde_json::json!("filter[record]"))
        );
        assert_eq!(
            refused(&["filter[record]", "filter[status]"]),
            (400, "required".to_owned(), serde_json::json!("filter[collection]"))
        );
        // A field whose name only starts with `record` is another filter.
        assert_eq!(
            refused(&["filter[collection]", "filter[recordType]"]).2,
            serde_json::json!("filter[record]")
        );
    }
}
