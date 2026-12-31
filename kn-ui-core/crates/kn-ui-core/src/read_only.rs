//! The read-only session (kn-dev spec p8/10 R14; a security path, rule 10): a session opened with
//! `readOnly: true` never writes. The host sets it (the MCP view app always does), never a
//! definition. Every rule is here, so the next block that writes is covered by the session, not
//! by its own care:
//!
//! - **permissions:** every collection reports no `create`, `edit` or `delete` and no field is
//!   writable, whatever the manifest says ([`object_permission`], `fields::is_editable`), so no
//!   block draws a write control;
//! - **record actions and favourites:** `kn.record-detail`'s `menu` and `actions` are empty, its
//!   `favorite` is null and its record's own page is `open` ([`record_detail`]); a record action
//!   is `inert` `invoke` ([`action_inert`]);
//! - **view actions:** `submitForm` and `invoke` are `inert`, as a preview's (spec p2/35 R15);
//!   `navigate` runs;
//! - **the record list** (kn-dev spec p8/17 R17): `kn.record-list` draws its props' table whatever
//!   its `views` prop says ([`list_views`]): no saved list view is read (`/api/list-views`,
//!   `/api/me/list-views`), no picker, mode switcher or save control is drawn and no
//!   `ui.list.mode-choices` is written, so there are no group totals either; its favourite is null
//!   ([`record_list`]);
//! - **reads the relay admits** (kn-dev spec p8/08 R14): collection definitions are read one
//!   `GET …/collection-definitions/{name}` each, never batched through the list
//!   ([`batch_definitions`]); a reference target whose read is refused (`403`) shows its ids
//!   ([`reference_refused`]);
//! - **the guard:** an `http` effect whose method is not `GET` (an own-preference write too) and
//!   an `upload` are never emitted: the request is answered in the core as `403
//!   VIEW_REQUEST_REFUSED` with `meta.reason` `read-only` ([`refusal`]). The one exception is
//!   [`COMPUTATIONS`] (kn-dev spec p11/03 R8): the two `POST`s that work out a report's figures
//!   and store nothing, by their exact paths and with no query;
//! - **a report's page** (kn-dev spec p11/03 R7, R8): it has no action but Refresh, no drill, no
//!   question, no summary and no background run (`models/report_page.rs`).

use serde_json::{Value, json};

use crate::controller::Env;
use crate::egress::Request;
use crate::fields::ObjectPermission;
use crate::io::{Io, Pending, PendingKind, Reply};

/// The `meta.reason` of a refused write.
pub(crate) const REASON: &str = "read-only";
/// The error code of a refused write, the view app's own (kn-dev spec p8/08 R11).
pub(crate) const REFUSED: &str = "VIEW_REQUEST_REFUSED";

/// The `POST`s a read-only session sends: a definition's preview and a saved report's run. The
/// relay (kn-mcp) and the view app's host name the same two, and core lists both operations as
/// computations (`COMPUTE_ONLY`); `computations_agree` compares the lists.
pub(crate) const COMPUTATIONS: [&str; 2] = ["/api/report-previews", "/api/report-runs"];

/// What a read-only session may do with a collection's records: read, as the manifest says.
pub(crate) fn object_permission(env: &Env<'_>, permission: ObjectPermission) -> ObjectPermission {
    if !env.read_only {
        return permission;
    }
    ObjectPermission {
        create: false,
        read: permission.read,
        edit: false,
        delete: false,
    }
}

/// Whether the action `kind` (`submitForm`, `invoke` or a host-run `recordAction`) is reported
/// `inert` instead of run. `navigate` runs.
pub(crate) fn action_inert(read_only: bool, kind: &str) -> bool {
    read_only && matches!(kind, "submitForm" | "invoke" | "recordAction")
}

/// `kn.record-detail`'s model in a read-only session: no menu, no record actions, no favourite,
/// and `open`, the record's own `detail` route link (the header's "Open in Kelta", R18).
pub(crate) fn record_detail(env: &Env<'_>, model: &mut Value) {
    if !env.read_only {
        return;
    }
    model["menu"] = Value::Array(Vec::new());
    model["actions"] = Value::Array(Vec::new());
    // The favourite is the record's own page (`detail`): a read-only page links it instead.
    model["open"] = model["favorite"].take();
}

/// Whether `kn.record-list` with `views` set runs its views mode (spec p2/28): never in a read-only
/// session (kn-dev spec p8/17 R17), which draws the props' columns, sort and filters in table mode.
pub(crate) fn list_views(env: &Env<'_>, views: bool) -> bool {
    views && !env.read_only
}

/// `kn.record-list`'s model in a read-only session: no favourite (its toggle writes the caller's
/// menus).
pub(crate) fn record_list(env: &Env<'_>, model: &mut Value) {
    if env.read_only {
        model["favorite"] = Value::Null;
    }
}

/// Whether two or more collection definitions are read in one list read
/// (`GET /api/collection-definitions?filter[name][in]=…`): not in a read-only session, whose
/// relay refuses that operation (kn-dev spec p8/08 R14.3); each name is its own `GET`.
pub(crate) fn batch_definitions(read_only: bool) -> bool {
    !read_only
}

/// Whether a reference target's read answered `reply` was refused in a read-only session (kn-dev
/// spec p8/17 R17): the references it would label show their ids instead.
pub(crate) fn reference_refused(read_only: bool, reply: &Reply) -> bool {
    read_only && reply.error_status() == Some(403)
}

/// The local answer of a refused write: what the core reads as the request's reply.
pub(crate) fn refusal() -> Value {
    json!({
        "status": 403,
        "headers": {"Content-Type": "application/vnd.api+json"},
        "body": {"errors": [{
            "status": "403",
            "code": REFUSED,
            "title": "Forbidden",
            "detail": "This view only reads here.",
            "meta": {"reason": REASON},
        }]},
    })
}

impl Io {
    /// Whether the guard refuses `request` from `session`: any but a `GET` or a computation of a
    /// read-only session.
    pub(crate) fn refuses(&self, session: u64, request: &Request) -> bool {
        let computes = request.method == "POST"
            && request.query.is_empty()
            && COMPUTATIONS.contains(&request.path.as_str());
        request.method != "GET" && !computes && self.read_only.contains(&session)
    }

    /// Whether the guard refuses an upload from `session`.
    pub(crate) fn refuses_upload(&self, session: u64) -> bool {
        self.read_only.contains(&session)
    }

    /// Takes the refused request's id and queues its local answer; nothing is emitted, no guard
    /// timer runs.
    pub(crate) fn refuse(&mut self, session: u64, kind: PendingKind) -> u64 {
        let id = self.next_effect();
        self.pending.insert(id, Pending { session, kind });
        self.refused.push(id);
        id
    }
}

#[cfg(test)]
mod tests;
