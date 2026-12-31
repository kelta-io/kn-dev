//! `sharing` resolved (kn-dev spec p11/02 R8): the columns the access stage reads of a row's owner
//! and of its shares. The definition says which collection holds the shares; the shape of one is
//! fixed here, so no code names a shared collection.

use std::sync::Arc;

use crate::registry::Collection;

/// The `access` value of a share that also lets its people change the row.
pub const SHARE_ACCESS_EDIT: &str = "edit";

const USERS: &str = "users";
const PROFILES: &str = "profiles";
const ORG_NODES: &str = "org-nodes";
/// The share fields that are no reference: with `orgNode`, whether the nodes below it count; and
/// `open` or `edit`.
const INCLUDE_BELOW: &str = "includeBelow";
const ACCESS: &str = "access";

/// Who may open a row, beside its owner.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Sharing {
    /// The owner's field.
    pub owner: String,
    /// Its column.
    pub owner_column: String,
    /// What an owner and an editor need to write.
    pub create_permission: String,
    /// What an owner needs to add or change a share.
    pub share_permission: String,
    /// The fields an editor may change.
    pub editable: Vec<String>,
    /// The collection of the shares.
    pub shares: String,
    /// Its table.
    pub table: String,
    /// The share's field of the row it opens.
    pub item: String,
    /// Its column.
    pub item_column: String,
    /// The share's column of a user.
    pub user_column: String,
    /// The share's column of a profile.
    pub profile_column: String,
    /// The share's column of an org node.
    pub node_column: String,
    /// The share's column of `includeBelow`.
    pub below_column: String,
    /// The share's column of `access`.
    pub access_column: String,
}

/// Fills [`Collection::sharing`] and [`Collection::shares_of`]; a declaration whose collections do
/// not have the shape is a problem.
pub(crate) fn resolve(collections: &mut [Collection], problems: &mut Vec<String>) {
    let mut found = Vec::new();
    for (at, collection) in collections.iter().enumerate() {
        let Some(spec) = &collection.spec.sharing else {
            continue;
        };
        let name = collection.name();
        if collection.spec.personal_field.is_some() {
            problems.push(format!(
                "collection {name}: sharing and personalField are two answers to whose row it is"
            ));
        }
        let owner = reference(collection, |field, target| field == spec.owner && target == USERS);
        let Some(owner_column) = owner else {
            problems.push(format!(
                "collection {name}: sharing.owner {} is not a LOOKUP to {USERS}",
                spec.owner
            ));
            continue;
        };
        let Some((of, shares)) = collections
            .iter()
            .enumerate()
            .find(|(_, other)| other.name() == spec.shares)
        else {
            problems.push(format!(
                "collection {name}: sharing.shares {} is not a collection",
                spec.shares
            ));
            continue;
        };
        let to = |wanted: &str| reference(shares, |field, target| target == wanted && field != "ownerId");
        let column = |field: &str| shares.own_field(field).map(|f| f.column.clone());
        let columns = (
            to(name),
            to(USERS),
            to(PROFILES),
            to(ORG_NODES),
            column(INCLUDE_BELOW),
            column(ACCESS),
        );
        let (
            Some(item_column),
            Some(user_column),
            Some(profile_column),
            Some(node_column),
            Some(below_column),
            Some(access_column),
        ) = columns
        else {
            problems.push(format!(
                "collection {name}: {} does not name one row of it and a user, a profile or an org node, with \
                 {INCLUDE_BELOW} and {ACCESS}",
                spec.shares
            ));
            continue;
        };
        for field in &spec.editable {
            if collection.own_field(field).is_none() || *field == spec.owner {
                problems.push(format!(
                    "collection {name}: sharing.editable {field} is not a field an editor can change"
                ));
            }
        }
        let item = shares
            .fields
            .iter()
            .find(|field| field.column == item_column)
            .map(|field| field.name().to_owned())
            .unwrap_or_default();
        let sharing = Sharing {
            owner: spec.owner.clone(),
            owner_column,
            create_permission: spec.create_permission.clone(),
            share_permission: spec.share_permission.clone(),
            editable: spec.editable.clone(),
            shares: spec.shares.clone(),
            table: shares.table().to_owned(),
            item,
            item_column,
            user_column,
            profile_column,
            node_column,
            below_column,
            access_column,
        };
        found.push((at, of, name.to_owned(), sharing));
    }
    for (at, of, name, sharing) in found {
        collections[at].sharing = Some(Arc::new(sharing));
        collections[of].shares_of = Some(name);
    }
}

/// The column of the first reference by id `wanted` takes, given its name and its target.
fn reference(collection: &Collection, wanted: impl Fn(&str, &str) -> bool) -> Option<String> {
    collection
        .fields
        .iter()
        .filter(|field| !field.audit && field.relationship().is_some())
        .find(|field| field.target().is_some_and(|target| wanted(field.name(), target)))
        .map(|field| field.column.clone())
}
