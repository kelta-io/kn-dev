//! `POST /{slug}/api/org-node-provisions` (kn-dev spec p9/12 R7–R15): a node made from an
//! `org-node-templates` item in one `TenantTx` at the caller's binding.
//!
//! In order, stopping at the first failure: the caller holds `MANAGE_ORG_TREE` (R8); the template
//! is read `FOR SHARE` (R8, `400 reference` at `/data/relationships/template` for none); the node
//! is created through the record entry as the caller, every 01 and 07 check with its own pointer
//! (R9); the template's values are written at the node as [`PlatformWriter::ORG_NODE_PROVISION`]
//! (R10: the template is their authority); its seeds are created through the record entry as the
//! caller, references first, each id a UUIDv5 of the node, collection and key (R11); with `admin`,
//! the first admin is invited through 07's invitation (R12). The node, its closure, values, seeds,
//! invitation, their events and audit rows commit together (R13). The tree lock the node create
//! took is held to the commit, so it covers the seeds (R15).

use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::Response;
use core_api::RecordsState;
use core_api::records::{self as entry, ComposedCall, Gate as _, Operation};
use core_authz::error::document;
use core_authz::org_invitations::{self, Invitation, Pointers};
use core_authz::{ApiError, AuthzState, RecordGate};
use core_metadata::store::{Record, Tx};
use core_metadata::{PlatformWriter, Request};
use core_org_tree::templates::{self, Seed};
use core_settings::api::RequestHead;
use kn_audit::Target as AuditTarget;
use kn_audit::details::OrgNodeProvisioned;
use kn_db::TenantTx;
use kn_jsonapi::Policy;
use kn_service::RequestId;
use serde_json::{Map, Value, json};
use uuid::Uuid;

/// The command's resource type.
pub const PROVISIONS: &str = "org-node-provisions";
/// The route.
pub const PATH: &str = "/{slug}/api/org-node-provisions";
/// No query parameter.
pub const POLICY: Policy = Policy::NONE;
/// The audit event of R15.
pub const PROVISIONED: &str = "org-node.provisioned";
/// R12: `admin` without the template's `adminProfile`.
pub const ADMIN_PROFILE_MISSING: &str = "adminProfileMissing";

const ORG_NODES: &str = "org-nodes";
const TEMPLATES: &str = "org-node-templates";
const SETTING_VALUES: &str = "setting-values";
const MANAGE_ORG_TREE: &str = "MANAGE_ORG_TREE";
const MANAGE_USERS: &str = "MANAGE_USERS";
const ADMIN: &str = "/data/attributes/admin";

/// The members of the create document (kn-protocol `org-node-provision.v1`'s `create`).
const ATTRIBUTES: [&str; 4] = ["name", "description", "externalKey", "admin"];

const TEMPLATE: &str = "SELECT name, node_type, settings, admin_profile, seed FROM org_node_template \
     WHERE tenant_id = $1 AND id = $2 FOR SHARE";
const PROFILE: &str = "SELECT id FROM profile WHERE tenant_id = $1 AND name = $2";

/// The parsed body.
#[derive(Debug)]
pub(crate) struct Body {
    /// The node's own attributes: `name`, `description`, `externalKey` as sent.
    pub(crate) node: Map<String, Value>,
    pub(crate) admin: Option<Map<String, Value>>,
    pub(crate) template: Uuid,
    pub(crate) parent: Uuid,
}

/// The template as R8 reads it.
struct Template {
    name: String,
    node_type: String,
    settings: Map<String, Value>,
    admin_profile: Option<String>,
    seeds: Vec<Seed>,
}

fn payload(detail: impl Into<String>, pointer: &str) -> ApiError {
    ApiError::at(StatusCode::BAD_REQUEST, "INVALID_PAYLOAD", detail, pointer)
}

fn database(error: impl std::fmt::Display) -> ApiError {
    ApiError::internal(&error)
}

fn relationship(
    relationships: &Map<String, Value>,
    name: &str,
    kind: &str,
    prefixes: &core_model::Prefixes,
) -> Result<Uuid, ApiError> {
    let pointer = format!("/data/relationships/{name}");
    let data = relationships
        .get(name)
        .and_then(|r| r.get("data"))
        .ok_or_else(|| payload(format!("A provision names its {name}"), &pointer))?;
    if data.get("type").and_then(Value::as_str) != Some(kind) {
        return Err(payload(format!("{name} is a {kind} resource"), &pointer));
    }
    data.get("id")
        .and_then(Value::as_str)
        .and_then(|id| super::stored_id(prefixes, kind, id))
        .ok_or_else(|| payload(format!("{name} names no id"), &pointer))
}

/// R7's body. The node's own attributes are judged by the node create (R8: its codes and
/// pointers); only the document's shape is judged here.
fn parse(bytes: &[u8], prefixes: &core_model::Prefixes) -> Result<Body, ApiError> {
    let body: Value =
        serde_json::from_slice(bytes).map_err(|_| ApiError::invalid("The body is not a JSON:API document"))?;
    let data = body
        .get("data")
        .and_then(Value::as_object)
        .ok_or_else(|| payload("The document has a resource object", "/data"))?;
    if let Some(name) = data
        .keys()
        .find(|name| !matches!(name.as_str(), "type" | "attributes" | "relationships"))
    {
        return Err(payload(
            "A provision takes attributes and relationships",
            &format!("/data/{name}"),
        ));
    }
    if data.get("type").and_then(Value::as_str) != Some(PROVISIONS) {
        return Err(ApiError::at(
            StatusCode::CONFLICT,
            "TYPE_MISMATCH",
            "The resource is an org-node-provisions resource",
            "/data/type",
        ));
    }
    let attributes = match data.get("attributes") {
        Some(Value::Object(attributes)) => attributes.clone(),
        _ => return Err(payload("The attributes are an object", "/data/attributes")),
    };
    if let Some(name) = attributes.keys().find(|name| !ATTRIBUTES.contains(&name.as_str())) {
        return Err(ApiError::at(
            StatusCode::BAD_REQUEST,
            core_metadata::pipeline::UNKNOWN_ATTRIBUTE,
            format!("A provision has no attribute {name}"),
            &format!("/data/attributes/{name}"),
        ));
    }
    let mut node = attributes;
    let admin = match node.remove("admin") {
        None | Some(Value::Null) => None,
        Some(Value::Object(admin)) => Some(admin),
        Some(_) => return Err(payload("admin is an object", ADMIN)),
    };
    let relationships = match data.get("relationships") {
        Some(Value::Object(relationships)) => relationships,
        _ => {
            return Err(payload(
                "A provision names its template and parent",
                "/data/relationships",
            ));
        }
    };
    if let Some(name) = relationships
        .keys()
        .find(|name| name.as_str() != "template" && name.as_str() != "parent")
    {
        return Err(payload(
            format!("A provision has no relationship {name}"),
            &format!("/data/relationships/{name}"),
        ));
    }
    Ok(Body {
        node,
        admin,
        template: relationship(relationships, "template", TEMPLATES, prefixes)?,
        parent: relationship(relationships, "parent", ORG_NODES, prefixes)?,
    })
}

/// R8: the template, `FOR SHARE`; none is `400 reference` at `/data/relationships/template`.
async fn template(tx: &mut TenantTx<'_>, id: Uuid) -> Result<Template, ApiError> {
    type Row = (String, String, Value, Option<String>, Value);
    let row: Option<Row> = sqlx::query_as(TEMPLATE)
        .bind(tx.tenant().as_uuid())
        .bind(id)
        .fetch_optional(tx.conn())
        .await
        .map_err(database)?;
    let Some((name, node_type, settings, admin_profile, seed)) = row else {
        return Err(ApiError::at(
            StatusCode::BAD_REQUEST,
            core_metadata::guards::references::REFERENCE,
            "No such org node template",
            "/data/relationships/template",
        ));
    };
    Ok(Template {
        name,
        node_type,
        settings: settings.as_object().cloned().unwrap_or_default(),
        admin_profile,
        seeds: templates::seeds(&seed),
    })
}

/// `meta.template` `{member}` on a refusal of the template's part (R10, R11), the refusal's own
/// pointer kept in `meta.pointer`.
fn of_template(error: core_api::ApiError, member: &str) -> ApiError {
    let pointer = error
        .errors()
        .first()
        .and_then(|e| e.pointer("/source/pointer"))
        .cloned();
    let mut meta = Map::new();
    meta.insert("template".into(), json!({"member": member}));
    if let Some(pointer) = pointer {
        meta.insert("pointer".into(), pointer);
    }
    let retry = error.status() == StatusCode::SERVICE_UNAVAILABLE;
    let refused = ApiError::from(error).with_meta(meta);
    if retry { refused.with_retry_after(1) } else { refused }
}

fn api(error: core_api::ApiError) -> ApiError {
    let retry = error.status() == StatusCode::SERVICE_UNAVAILABLE;
    let refused = ApiError::from(error);
    if retry { refused.with_retry_after(1) } else { refused }
}

/// A seed as a create document: its attributes, its references to other seeds by their derived
/// ids, and `orgNode` the new node (R11).
fn seed_document(node: Uuid, seed: &Seed, wire: impl Fn(&str, Uuid) -> String) -> Value {
    let mut relationships = Map::new();
    for (field, (collection, key)) in &seed.references {
        relationships.insert(
            field.clone(),
            json!({"data": {"type": collection, "id": wire(collection, templates::seed_id(node, collection, key))}}),
        );
    }
    relationships.insert(
        core_model::tree::ORG_NODE_FIELD.to_owned(),
        json!({"data": {"type": ORG_NODES, "id": wire(ORG_NODES, node)}}),
    );
    json!({"data": {"type": seed.collection, "attributes": seed.attributes, "relationships": relationships}})
}

/// What a provision made (R14's answer).
#[derive(Clone, Copy, Debug)]
pub(crate) struct Provisioned {
    /// The node.
    pub(crate) node: Uuid,
    /// The template.
    pub(crate) template: Uuid,
    /// The seeds written.
    pub(crate) seeds: u64,
    /// The values written.
    pub(crate) settings: u64,
    /// The first admin's invitation.
    pub(crate) invitation: Option<Uuid>,
}

impl Provisioned {
    /// R14's document.
    pub(crate) fn answer(&self) -> Value {
        answer(self.node, self.template, self.seeds, self.settings, self.invitation)
    }
}

/// R8–R13, R15 in `tx` as `identity`: everything a provision writes, nothing committed. The
/// route and the flow tool `org-node.provision` (R20) share it; `inviter` is the signed-in caller
/// that R12's invitation needs (`None` in a run, which then refuses `admin`).
#[allow(clippy::too_many_arguments)] // the caller's parts and the request's, each the route's or the step's
pub(crate) async fn provision_in(
    records: &RecordsState<RecordGate>,
    identity: &core_authz::records::Identity,
    ready: &entry::ToolReady,
    tx: &mut TenantTx<'_>,
    slug: &str,
    body: &Body,
    request: Uuid,
    inviter: Option<(&AuthzState, &core_authz::caller::Caller)>,
) -> Result<(Provisioned, Vec<kn_outbox::PendingReceipt>), ApiError> {
    let gate = records.gate();
    let correlation = request.to_string();
    let caller = gate.caller(identity, tx).await.map_err(api)?;
    // R8: the node create's authority, asked before the template is read.
    if !gate.permission_result(&caller, MANAGE_ORG_TREE).map_err(api)? {
        return Err(api(core_api::ApiError::forbidden("create", ORG_NODES)));
    }
    let actor = gate.actor(&caller).ok_or_else(ApiError::unauthorized)?;
    let template = template(tx, body.template).await?;
    // R12: `admin` needs the template's `adminProfile`.
    if body.admin.is_some() && template.admin_profile.is_none() {
        return Err(ApiError::at(
            StatusCode::BAD_REQUEST,
            ADMIN_PROFILE_MISSING,
            "The template names no adminProfile, so a provision invites nobody",
            ADMIN,
        ));
    }
    // R11 (R4): references first; the template's save refused a cycle, so none is expected.
    let order = templates::seed_order(&template.seeds)
        .ok_or_else(|| ApiError::invalid("The template's seeds reference each other in a cycle"))?;

    // R9: the node, through the record entry as the caller.
    let mut attributes = body.node.clone();
    attributes.insert("nodeType".into(), json!(template.node_type));
    let tenant = tx.tenant();
    let wire = |kind: &str, id: Uuid| records.engine().wire_id(tenant, kind, &id.to_string());
    let node_document = json!({"data": {"type": ORG_NODES, "attributes": attributes,
        "relationships": {"parent": {"data": {"type": ORG_NODES, "id": wire(ORG_NODES, body.parent)}}}}});
    let created = entry::composed_call(
        records,
        identity,
        ready,
        tx,
        &ComposedCall {
            slug,
            collection: ORG_NODES,
            id: None,
            body: Bytes::from(node_document.to_string()),
            request,
        },
    )
    .await
    .map_err(api)?;
    let mut pending = created.pending;
    let node = created
        .document
        .as_ref()
        .and_then(|d| d.pointer("/data/id"))
        .and_then(Value::as_str)
        .and_then(|id| super::stored_id(records.engine().pipeline().registry().prefixes(), ORG_NODES, id))
        .ok_or_else(|| ApiError::internal(&"the node create answered no id"))?;

    // R10: the template's values at the node, the template the authority.
    let pipeline = records.engine().pipeline();
    let values = pipeline
        .registry()
        .get(SETTING_VALUES)
        .ok_or_else(|| ApiError::internal(&"the setting-values collection is not registered"))?
        .clone();
    let writer = Request::platform(PlatformWriter::ORG_NODE_PROVISION, Some(&correlation), None);
    let mut keys: Vec<(&String, &Value)> = template.settings.iter().collect();
    keys.sort_by(|a, b| a.0.cmp(b.0));
    for (key, value) in &keys {
        let mut row = Record::new();
        row.insert("scope".into(), json!("org-node"));
        row.insert(core_settings::hooks::NODE_FIELD.into(), json!(node.to_string()));
        row.insert("key".into(), json!(key));
        row.insert("value".into(), (*value).clone());
        let written = pipeline
            .create(&mut Tx::Tenant(tx), &writer, &values, row)
            .await
            .map_err(|e| of_template(core_api::ApiError::from(e), &format!("/settings/{key}")))?;
        pending.extend(written.pending);
    }

    // R11: the seeds, as the caller, references first.
    for index in order {
        let seed = &template.seeds[index];
        let written = entry::composed_call(
            records,
            identity,
            ready,
            tx,
            &ComposedCall {
                slug,
                collection: &seed.collection,
                id: Some(templates::seed_id(node, &seed.collection, &seed.key)),
                body: Bytes::from(seed_document(node, seed, wire).to_string()),
                request,
            },
        )
        .await
        .map_err(|e| of_template(e, &format!("/seed/{index}")))?;
        pending.extend(written.pending);
    }

    // R12: the first admin, 07's invitation at the new node with the template's profile.
    let mut invited = None;
    if let Some(admin) = &body.admin {
        let Some((authz, inviter)) = inviter else {
            return Err(ApiError::at(
                StatusCode::FORBIDDEN,
                "FORBIDDEN",
                "Inviting the node's first admin needs a signed-in caller",
                ADMIN,
            ));
        };
        let invitee = org_invitations::invitee(admin, ADMIN)?;
        let profile_name = template.admin_profile.as_deref().unwrap_or_default();
        let profile: Option<Uuid> = sqlx::query_scalar(PROFILE)
            .bind(tx.tenant().as_uuid())
            .bind(profile_name)
            .fetch_optional(tx.conn())
            .await
            .map_err(database)?;
        let profile = profile.ok_or_else(|| {
            ApiError::at(
                StatusCode::BAD_REQUEST,
                ADMIN_PROFILE_MISSING,
                "The template's adminProfile names no profile",
                ADMIN,
            )
        })?;
        let invitation = Invitation {
            email: invitee.email,
            given: invitee.given,
            user_type: invitee.user_type,
            org_node: node,
            profile,
        };
        let at = Pointers {
            org_node: ADMIN,
            profile: ADMIN,
            email: ADMIN,
        };
        let (sent, more) = org_invitations::send(authz, inviter, tx, &invitation, &at, &correlation).await?;
        pending.extend(more);
        invited = Some(sent.id);
    }

    // R15: the audit beside 01's `org-node.created`.
    let seed_count = template.seeds.len() as u64;
    let setting_count = keys.len() as u64;
    let audit = pipeline
        .emitter()
        .audit()
        .ok_or_else(|| ApiError::internal(&"a provision needs the audit queue"))?;
    let event = core_metadata::audit::builder(PROVISIONED, &actor, Some(&correlation), None)
        .target(Some(AuditTarget::new(ORG_NODES, node.to_string(), None)))
        .details(&OrgNodeProvisioned {
            template: template.name.clone(),
            parent: body.parent,
            seed_count,
            setting_count,
            invited: invited.is_some(),
        })
        .build()
        .map_err(database)?;
    pending.push(
        core_metadata::audit::record(audit, &mut Tx::Tenant(tx), event)
            .await
            .map_err(ApiError::from)?,
    );
    Ok((
        Provisioned {
            node,
            template: body.template,
            seeds: seed_count,
            settings: setting_count,
            invitation: invited,
        },
        pending,
    ))
}

/// `POST /{slug}/api/org-node-provisions` (R7–R15).
pub(crate) async fn provision(
    State(records): State<RecordsState<RecordGate>>,
    State(authz): State<AuthzState>,
    request_id: RequestId,
    head: RequestHead,
    Path(slug): Path<String>,
    bytes: Bytes,
) -> Result<Response, ApiError> {
    let gate = records.gate();
    let identity = super::offboardings::caller(&records, &head).await?;
    let body = parse(&bytes, records.engine().pipeline().registry().prefixes())?;
    let request = Uuid::parse_str(request_id.as_str()).unwrap_or_else(|_| Uuid::now_v7());
    // R12 (07 R1, R2, R31): with `admin`, a signed-in caller holding `MANAGE_USERS`, not delegated.
    let inviter = match &body.admin {
        None => None,
        Some(_) => {
            let caller = org_invitations::inviter(&authz, &head).await?;
            if caller.principal.delegation.is_some() || !caller.principal.has_write(MANAGE_USERS) {
                return Err(ApiError::at(
                    StatusCode::FORBIDDEN,
                    "FORBIDDEN",
                    "Inviting the node's first admin needs MANAGE_USERS",
                    ADMIN,
                ));
            }
            Some(caller)
        }
    };
    let ready = entry::tool_ready(&records, &identity).await.map_err(api)?;
    let scope = gate.scope(&identity);
    let (mut tx, _) = gate
        .begin_write(records.db(), &identity, scope, ORG_NODES, None, Operation::Create)
        .await
        .map_err(api)?;
    let (provisioned, pending) = provision_in(
        &records,
        &identity,
        &ready,
        &mut tx,
        &slug,
        &body,
        request,
        inviter.as_ref().map(|caller| (&authz, caller)),
    )
    .await?;
    // R13: all of it, or nothing.
    let receipts = records
        .engine()
        .pipeline()
        .emitter()
        .outbox()
        .commit(tx, pending)
        .await
        .map_err(database)?;
    authz.echo(&receipts).await;
    Ok(document(StatusCode::CREATED, provisioned.answer()))
}

/// R14: the answer, with no `Location`.
fn answer(node: Uuid, template: Uuid, seeds: u64, settings: u64, invitation: Option<Uuid>) -> Value {
    let invitation = invitation.map_or(
        Value::Null,
        |id| json!({"type": org_invitations::ORG_NODE_INVITATIONS, "id": id.to_string()}),
    );
    json!({
        "data": {
            "type": PROVISIONS,
            "id": node.to_string(),
            "attributes": {"seedCount": seeds, "settingCount": settings},
            "relationships": {
                "orgNode": {"data": {"type": ORG_NODES, "id": node.to_string()}},
                "template": {"data": {"type": TEMPLATES, "id": template.to_string()}},
                "invitation": {"data": invitation},
            },
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn doc(attributes: Value) -> Vec<u8> {
        serde_json::to_vec(&json!({"data": {"type": PROVISIONS, "attributes": attributes,
            "relationships": {
                "template": {"data": {"type": TEMPLATES, "id": Uuid::nil().to_string()}},
                "parent": {"data": {"type": ORG_NODES, "id": Uuid::nil().to_string()}}}}}))
        .unwrap()
    }

    #[test]
    fn the_body_takes_only_its_members() {
        let prefixes = core_model::Prefixes::default();
        let body = parse(
            &doc(json!({"name": "A", "admin": {"email": "a@example.test"}})),
            &prefixes,
        )
        .unwrap();
        assert_eq!(body.node, json!({"name": "A"}).as_object().cloned().unwrap());
        assert!(body.admin.is_some());
        let refused = parse(&doc(json!({"name": "A", "nodeType": "x"})), &prefixes).unwrap_err();
        assert_eq!(refused.code(), core_metadata::pipeline::UNKNOWN_ATTRIBUTE);
    }

    #[test]
    fn a_seed_names_the_node_and_its_references_by_derived_id() {
        let node = Uuid::now_v7();
        let seed = Seed {
            collection: "tasks".into(),
            key: "t".into(),
            attributes: json!({"name": "T"}).as_object().cloned().unwrap(),
            references: [("project".to_owned(), ("projects".to_owned(), "p".to_owned()))].into(),
        };
        let document = seed_document(node, &seed, |_, id| id.to_string());
        assert_eq!(
            document.pointer("/data/relationships/project/data/id"),
            Some(&json!(templates::seed_id(node, "projects", "p").to_string()))
        );
        assert_eq!(
            document.pointer("/data/relationships/orgNode/data/id"),
            Some(&json!(node.to_string()))
        );
    }

    #[test]
    fn the_answer_has_null_invitation_without_admin() {
        let answer = answer(Uuid::nil(), Uuid::nil(), 2, 1, None);
        assert_eq!(
            answer.pointer("/data/relationships/invitation/data"),
            Some(&Value::Null)
        );
        assert_eq!(answer.pointer("/data/attributes/seedCount"), Some(&json!(2)));
    }
}
