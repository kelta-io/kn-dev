//! The module routes (kn-dev spec p6/04 → Routes, C7): `/attachments` (`GET` list, `POST`
//! create), `/attachments/{id}` (`GET`, `DELETE`), `/attachments/{id}/completions` and
//! `/attachments/{id}/download-links`, answered as JSON:API 1.1 (rule 2), and
//! `/attachments/{id}/content`, the bytes streamed as a download (kn-dev spec p4/16 C9). The tenant and the
//! caller come only from the verified call ([`caller`]). `Cache-Control: no-store` is the edge's
//! `module` profile (spec p4/06 C11), which every module route answers under. **Security path**.
use crate::attachments::{Attachment, Creator};
use crate::ops::{Caller, CreateInput, Files, FilesError, MAX_PAGE};
use http::{Method, StatusCode};
use jiff::Timestamp;
use kn_jsonapi::{Document, ErrorMeta, ErrorObject, Identifier, Relationship, Resource, Source};
use kn_module::routes::{RouteAnswer, RouteCall};
use serde_json::{Map, Value, json};
use uuid::Uuid;

/// The route keys of `module-routes.json`.
pub const ATTACHMENTS: &str = "attachments";
/// See [`ATTACHMENTS`].
pub const ATTACHMENT: &str = "attachment";
/// See [`ATTACHMENTS`].
pub const COMPLETIONS: &str = "completions";
/// See [`ATTACHMENTS`].
pub const DOWNLOAD_LINKS: &str = "download-links";
/// See [`ATTACHMENTS`]: the attachment's bytes, streamed (kn-dev spec p4/16 C9).
pub const CONTENT: &str = "content";
/// The resource type.
pub const TYPE: &str = "attachments";
/// The download link's resource type.
pub const LINK_TYPE: &str = "attachment-download-links";

/// The routes over `files`.
#[derive(Clone)]
pub struct Api {
    files: Files,
}

impl Api {
    /// Handlers over `files`.
    pub fn new(files: Files) -> Self {
        Self { files }
    }

    /// The five route keys, registered on `builder`.
    pub fn register(self, builder: kn_module::Builder) -> kn_module::Builder {
        let (a, b, c, d) = (self.clone(), self.clone(), self.clone(), self.clone());
        let e = self;
        builder
            .route(ATTACHMENTS, move |call| {
                let api = a.clone();
                async move { api.attachments(call).await }
            })
            .route(ATTACHMENT, move |call| {
                let api = b.clone();
                async move { api.attachment(call).await }
            })
            .route(COMPLETIONS, move |call| {
                let api = c.clone();
                async move { api.completions(call).await }
            })
            .route(DOWNLOAD_LINKS, move |call| {
                let api = d.clone();
                async move { api.download_links(call).await }
            })
            .route(CONTENT, move |call| {
                let api = e.clone();
                async move { api.content(call).await }
            })
    }

    async fn attachments(&self, call: RouteCall) -> RouteAnswer {
        let Some(caller) = caller(&call) else {
            return no_member();
        };
        if call.method() == Method::POST {
            let input = match create_input(call.body()) {
                Ok(input) => input,
                Err(answer) => return *answer,
            };
            return match self.files.create(&caller, input).await {
                Ok(created) => {
                    let upload = json!({
                        "url": created.upload.url.as_str(),
                        "method": "PUT",
                        "headers": created.upload.headers.iter().map(|(k, v)| (k.clone(), Value::String(v.clone()))).collect::<Map<_, _>>(),
                        "expiresAt": created.upload.expires_at.to_string(),
                    });
                    let resource =
                        resource(&created.attachment, &own_path(&call)).meta("upload", upload);
                    document(StatusCode::CREATED, resource)
                }
                Err(e) => error(&e),
            };
        }
        let pairs = call.query_pairs();
        let get = |name: &str| {
            pairs
                .iter()
                .find(|(k, _)| k == name)
                .map(|(_, v)| v.clone())
        };
        let mut missing = Vec::new();
        let collection = get("filter[collection]").filter(|v| !v.is_empty());
        let record = get("filter[record]").filter(|v| !v.is_empty());
        if collection.is_none() {
            missing.push("filter[collection]");
        }
        if record.is_none() {
            missing.push("filter[record]");
        }
        if let Some(parameter) = missing.first() {
            return parameter_error(parameter, "required", "The filter is required.");
        }
        let size = match get("page[size]").map(|v| v.parse::<u32>()) {
            None => 20,
            Some(Ok(size)) if (1..=MAX_PAGE).contains(&size) => size,
            Some(_) => return parameter_error("page[size]", "maximum", "page[size] is 1 to 100."),
        };
        let after = match get("page[after]")
            .map(|v| crate::wire::stored(crate::wire::ATTACHMENT, &v).ok_or(()))
        {
            None => None,
            Some(Ok(id)) => Some(id),
            Some(Err(_)) => {
                return parameter_error(
                    "page[after]",
                    "format",
                    "page[after] is a cursor this route gave.",
                );
            }
        };
        let (collection, record) = (collection.unwrap_or_default(), record.unwrap_or_default());
        match self
            .files
            .list(&caller, &collection, &record, after, size)
            .await
        {
            Ok(page) => {
                // After the read check passed: whether attach and delete would pass (C9).
                let editable = match self.files.editable(&caller, &collection, &record).await {
                    Ok(editable) => editable,
                    Err(e) => return error(&e),
                };
                let base = own_path(&call);
                let data: Vec<Value> = page
                    .rows
                    .iter()
                    .map(|row| resource(row, &base).build().unwrap_or(Value::Null))
                    .collect();
                let mut document = Document::collection(data).meta("editable", json!(editable));
                if let Some(next) = page.next {
                    let mut query = url::form_urlencoded::Serializer::new(String::new());
                    query
                        .append_pair("filter[collection]", &collection)
                        .append_pair("filter[record]", &record)
                        .append_pair("page[size]", &size.to_string())
                        .append_pair(
                            "page[after]",
                            &crate::wire::wire(crate::wire::ATTACHMENT, next),
                        );
                    let mut links = Map::new();
                    links.insert(
                        "next".into(),
                        Value::String(format!("{base}?{}", query.finish())),
                    );
                    document = document.links(links);
                }
                rendered(document.render(StatusCode::OK))
            }
            Err(e) => error(&e),
        }
    }

    async fn attachment(&self, call: RouteCall) -> RouteAnswer {
        let Some(caller) = caller(&call) else {
            return no_member();
        };
        let Some(id) = id_of(&call) else {
            return error(&FilesError::NotFound);
        };
        if call.method() == Method::DELETE {
            return match self.files.delete(&caller, id).await {
                Ok(()) => RouteAnswer::empty(StatusCode::NO_CONTENT),
                Err(e) => error(&e),
            };
        }
        match self.files.get(&caller, id).await {
            Ok(row) => document(StatusCode::OK, resource(&row, &collection_path(&call))),
            Err(e) => error(&e),
        }
    }

    async fn completions(&self, call: RouteCall) -> RouteAnswer {
        let Some(caller) = caller(&call) else {
            return no_member();
        };
        let Some(id) = id_of(&call) else {
            return error(&FilesError::NotFound);
        };
        match self.files.complete(&caller, id).await {
            Ok(row) => document(StatusCode::OK, resource(&row, &collection_path(&call))),
            Err(e) => error(&e),
        }
    }

    async fn download_links(&self, call: RouteCall) -> RouteAnswer {
        let Some(caller) = caller(&call) else {
            return no_member();
        };
        let Some(id) = id_of(&call) else {
            return error(&FilesError::NotFound);
        };
        match self.files.download_link(&caller, id).await {
            Ok((_, link)) => document(
                StatusCode::CREATED,
                Resource::new(LINK_TYPE, crate::wire::wire(crate::wire::LINK, link.id))
                    .attribute("url", link.link.url.as_str())
                    .attribute("expiresAt", link.link.expires_at.to_string()),
            ),
            Err(e) => error(&e),
        }
    }
}

impl Api {
    /// The attachment's bytes as a download (kn-dev spec p4/16 C9): the parent read check, then
    /// the object streamed from the store with its size, `application/octet-stream` (a type every
    /// module route may answer) and `Content-Disposition: attachment` with the cleaned name.
    async fn content(&self, call: RouteCall) -> RouteAnswer {
        let Some(caller) = caller(&call) else {
            return no_member();
        };
        let Some(id) = id_of(&call) else {
            return error(&FilesError::NotFound);
        };
        match self.files.content(&caller, id).await {
            Ok((row, stream)) => {
                let mut answer = RouteAnswer::stream(
                    StatusCode::OK,
                    crate::sniff::OCTET_STREAM,
                    stream.size,
                    stream.body,
                );
                answer.content_disposition = Some(crate::names::content_disposition(&row.name));
                answer
            }
            Err(e) => error(&e),
        }
    }
}

/// A verified call that names no member (core always signs one for these routes): `403`.
fn no_member() -> RouteAnswer {
    answer(
        ErrorObject::new(
            StatusCode::FORBIDDEN,
            "FORBIDDEN",
            "The call names no member.",
        )
        .with_title("Forbidden"),
    )
}

/// The caller of a verified route call: its signed tenant and `caller.sub`, never anything the
/// request names.
///
/// Kn-dev spec p8/05 C9, p8/06 R7: a call a delegated token made carries the acting install in the
/// signed `caller.via`, and reaches only the `GET` of a `delegatedCallers` route. The edge and core
/// refuse every other method first; this is kn-files' own check, so a delegated write is refused
/// here too (`403`, as a call that names no member). Core decides the parent check of such a call
/// two-sided from the same signed `via` (`POST /internal/modules/record-access`), and its audit
/// events name the install (`actor.via`).
pub fn caller(call: &RouteCall) -> Option<Caller> {
    let tenant = kn_db::TenantId::from_uuid(call.context().tenant_id()?).ok()?;
    let claimed = call.caller()?;
    if !delegated_admits(call.method(), claimed.via.is_some()) {
        return None;
    }
    let user = Uuid::parse_str(&claimed.sub).ok()?;
    let via = match &claimed.via {
        Some(via) => Some(Uuid::parse_str(&via.user_id).ok()?),
        None => None,
    };
    let binding = match (&claimed.nid, &claimed.aid) {
        (Some(node), Some(assignment)) => Some((
            Uuid::parse_str(node).ok()?,
            Uuid::parse_str(assignment).ok()?,
        )),
        _ => None,
    };
    Some(Caller {
        tenant,
        creator: Creator::User(user),
        via,
        binding,
        assertion: call.context().assertion().clone(),
    })
}

/// Whether a route call of `method` is admitted: always without `caller.via`, only a `GET` with it.
fn delegated_admits(method: &Method, delegated: bool) -> bool {
    !delegated || *method == Method::GET
}

fn id_of(call: &RouteCall) -> Option<Uuid> {
    call.rest()
        .trim_start_matches('/')
        .split('/')
        .nth(1)
        .and_then(|id| crate::wire::stored(crate::wire::ATTACHMENT, id))
}

/// The call's own path (kn-jsonapi D8: links are path-absolute).
fn own_path(call: &RouteCall) -> String {
    url::Url::parse(&call.route().url)
        .map(|url| url.path().to_owned())
        .unwrap_or_default()
}

/// The collection's path, `…/attachments`, from any path below it.
fn collection_path(call: &RouteCall) -> String {
    let path = own_path(call);
    match path.find("/attachments") {
        Some(at) => format!("{}/attachments", &path[..at]),
        None => path,
    }
}

fn timestamp(at: Timestamp) -> Value {
    Value::String(at.to_string())
}

/// The served attributes (→ The attachment): never the object key, the store or a link.
pub fn attributes(row: &Attachment) -> Map<String, Value> {
    let (kind, id) = match row.created_by {
        Creator::User(id) => ("user", Some(crate::wire::wire(crate::wire::USER, id))),
        Creator::Module(id) => ("module", Some(crate::wire::wire(crate::wire::MODULE, id))),
        Creator::Guest => ("guest", None),
    };
    let mut map = Map::new();
    map.insert("collection".into(), json!(row.collection));
    map.insert("record".into(), json!(row.record));
    map.insert("name".into(), json!(row.name));
    map.insert("size".into(), json!(row.size));
    map.insert("declaredType".into(), json!(row.declared_type));
    map.insert("sha256".into(), json!(row.sha256));
    map.insert("contentType".into(), json!(row.content_type));
    map.insert("status".into(), json!(row.status.as_str()));
    map.insert("createdBy".into(), json!({"type": kind, "id": id}));
    map.insert("createdAt".into(), timestamp(row.created_at));
    map.insert(
        "storedAt".into(),
        row.stored_at.map_or(Value::Null, timestamp),
    );
    map
}

/// The relationship that names the user who attached a file.
const CREATED_BY_USER: &str = "createdByUser";

/// Who attached it, when a user did (kn-dev spec p8/25 R22): the timeline's actor.
fn creator_user(row: &Attachment) -> Option<Relationship> {
    match row.created_by {
        Creator::User(id) => Some(Relationship::to_one(Some(Identifier::new(
            "users",
            crate::wire::wire(crate::wire::USER, id),
        )))),
        Creator::Module(_) | Creator::Guest => None,
    }
}

fn resource(row: &Attachment, base: &str) -> Resource {
    let base = base.trim_end_matches('/');
    let id = crate::wire::wire(crate::wire::ATTACHMENT, row.id);
    let base = base.strip_suffix(&format!("/{id}")).unwrap_or(base);
    let resource = Resource::new(TYPE, id.clone())
        .attributes(attributes(row))
        .self_link(format!("{base}/{id}"));
    match creator_user(row) {
        Some(user) => resource.relationship(CREATED_BY_USER, user),
        None => resource,
    }
}

fn rendered(rendered: kn_jsonapi::Rendered) -> RouteAnswer {
    let (status, _, body) = rendered.into_parts();
    RouteAnswer::new(status, kn_jsonapi::MEDIA_TYPE, body)
}

fn document(status: StatusCode, resource: Resource) -> RouteAnswer {
    match resource.build() {
        Ok(data) => rendered(Document::resource(data).render(status)),
        Err(_) => RouteAnswer::empty(StatusCode::INTERNAL_SERVER_ERROR),
    }
}

fn answer(error: ErrorObject) -> RouteAnswer {
    rendered(kn_jsonapi::errors(
        error.status(),
        &[error],
        &ErrorMeta::default(),
    ))
}

fn parameter_error(parameter: &str, code: &str, detail: &str) -> RouteAnswer {
    answer(
        ErrorObject::new(StatusCode::BAD_REQUEST, code, detail)
            .with_title("Bad Request")
            .with_source(Source::Parameter(parameter.to_owned())),
    )
}

fn pointer_error(pointer: &str, code: &str, detail: &str) -> RouteAnswer {
    answer(
        ErrorObject::new(StatusCode::BAD_REQUEST, code, detail)
            .with_title("Bad Request")
            .with_source(Source::Pointer(pointer.to_owned())),
    )
}

/// The answer of `error` (kn-protocol `openapi/modules/kn-files.yaml`).
pub fn error(error: &FilesError) -> RouteAnswer {
    let object = |status: StatusCode, code: &str, title: &str, detail: &str| {
        ErrorObject::new(status, code, detail).with_title(title)
    };
    let e = match error {
        FilesError::NotFound => object(
            StatusCode::NOT_FOUND,
            "NOT_FOUND",
            "Not Found",
            "There is no such attachment, or its record is not one you can read.",
        ),
        FilesError::ParentNotEditable => object(
            StatusCode::FORBIDDEN,
            "ATTACHMENT_PARENT_NOT_EDITABLE",
            "Forbidden",
            "You may read this record but not edit it.",
        ),
        FilesError::Invalid { code, pointer } => {
            return pointer_error(pointer, code, "The value is not valid here.");
        }
        FilesError::TypeNotAllowed { sniffed } => {
            let e = object(
                StatusCode::UNPROCESSABLE_ENTITY,
                "ATTACHMENT_TYPE_NOT_ALLOWED",
                "Unprocessable Entity",
                "This type of file is not allowed.",
            );
            match sniffed {
                Some(kind) => e.with_meta("sniffedType", json!(kind)),
                None => e.with_source(Source::Pointer("/data/attributes/declaredType".into())),
            }
        }
        FilesError::TooLarge { limit } => object(
            StatusCode::UNPROCESSABLE_ENTITY,
            "ATTACHMENT_TOO_LARGE",
            "Unprocessable Entity",
            "The file is over the size limit.",
        )
        .with_source(Source::Pointer("/data/attributes/size".into()))
        .with_meta("limit", json!(limit)),
        FilesError::LimitReached { limit } => object(
            StatusCode::UNPROCESSABLE_ENTITY,
            "ATTACHMENT_LIMIT_REACHED",
            "Unprocessable Entity",
            "This record has as many attachments as allowed.",
        )
        .with_meta("limit", json!(limit)),
        FilesError::StorageFull { limit } => object(
            StatusCode::UNPROCESSABLE_ENTITY,
            "FILES_STORAGE_FULL",
            "Unprocessable Entity",
            "The tenant's file storage is full.",
        )
        .with_meta("limit", json!(limit)),
        FilesError::NotUploaded => object(
            StatusCode::CONFLICT,
            "ATTACHMENT_NOT_UPLOADED",
            "Conflict",
            "The file's bytes have not arrived yet.",
        ),
        FilesError::SizeMismatch => object(
            StatusCode::CONFLICT,
            "ATTACHMENT_SIZE_MISMATCH",
            "Conflict",
            "The stored file is not the size it was signed for; it is removed.",
        ),
        FilesError::ChecksumMismatch => object(
            StatusCode::CONFLICT,
            "ATTACHMENT_CHECKSUM_MISMATCH",
            "Conflict",
            "The stored file is not the one it was signed for; it is removed.",
        ),
        FilesError::Changed => object(
            StatusCode::CONFLICT,
            "ATTACHMENT_CHANGED",
            "Conflict",
            "The stored file changed during completion.",
        ),
        FilesError::NotStored => object(
            StatusCode::CONFLICT,
            "ATTACHMENT_NOT_STORED",
            "Conflict",
            "The attachment's upload is not complete.",
        ),
        FilesError::StoreUnavailable => object(
            StatusCode::FAILED_DEPENDENCY,
            "FILES_STORE_UNAVAILABLE",
            "Failed Dependency",
            "The file store is unavailable.",
        ),
        FilesError::AccessUnavailable => object(
            StatusCode::FAILED_DEPENDENCY,
            "FILES_ACCESS_UNAVAILABLE",
            "Failed Dependency",
            "The record access check is unavailable.",
        ),
        FilesError::Unavailable => object(
            StatusCode::SERVICE_UNAVAILABLE,
            "SERVICE_UNAVAILABLE",
            "Service Unavailable",
            "Try again shortly.",
        ),
    };
    answer(e)
}

/// A create body: `{data: {type: "attachments", attributes: {…}}}`. A missing or ill-typed
/// member is `400` at its pointer.
///
/// # Errors
/// The `400` answer.
pub fn create_input(body: &[u8]) -> Result<CreateInput, Box<RouteAnswer>> {
    create_input_of(body).map_err(Box::new)
}

#[allow(clippy::result_large_err, reason = "boxed once by `create_input`")]
fn create_input_of(body: &[u8]) -> Result<CreateInput, RouteAnswer> {
    let document: Value = serde_json::from_slice(body)
        .map_err(|_| pointer_error("", "INVALID_PAYLOAD", "The body is not a JSON document."))?;
    let data = document
        .get("data")
        .filter(|d| d.is_object())
        .ok_or_else(|| pointer_error("/data", "required", "data is required."))?;
    if data.get("type").and_then(Value::as_str) != Some(TYPE) {
        return Err(pointer_error(
            "/data/type",
            "const",
            "type must be attachments.",
        ));
    }
    let attributes = data
        .get("attributes")
        .and_then(Value::as_object)
        .ok_or_else(|| pointer_error("/data/attributes", "required", "attributes are required."))?;
    input_from(attributes, "/data/attributes")
        .map_err(|(pointer, code)| pointer_error(&pointer, code, "The value is not valid here."))
}

/// The create input of an attribute object (the route's attributes, the port's input), `at` the
/// object's pointer.
///
/// # Errors
/// `(pointer, constraint)` of the first missing or ill-typed member.
pub fn input_from(
    attributes: &Map<String, Value>,
    at: &str,
) -> Result<CreateInput, (String, &'static str)> {
    let text = |name: &str| -> Result<String, (String, &'static str)> {
        match attributes.get(name) {
            None | Some(Value::Null) => Err((format!("{at}/{name}"), "required")),
            Some(Value::String(value)) => Ok(value.clone()),
            Some(_) => Err((format!("{at}/{name}"), "type")),
        }
    };
    let size = match attributes.get("size") {
        None | Some(Value::Null) => return Err((format!("{at}/size"), "required")),
        Some(value) => value
            .as_u64()
            .ok_or_else(|| (format!("{at}/size"), "type"))?,
    };
    for name in attributes.keys() {
        if ![
            "collection",
            "record",
            "name",
            "size",
            "declaredType",
            "sha256",
        ]
        .contains(&name.as_str())
        {
            return Err((format!("{at}/{name}"), "additionalProperties"));
        }
    }
    Ok(CreateInput {
        collection: text("collection")?,
        record: text("record")?,
        name: text("name")?,
        size,
        declared_type: text("declaredType")?,
        sha256: text("sha256")?,
    })
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn a_create_body_is_checked_at_its_pointers() {
        let ok = br#"{"data":{"type":"attachments","attributes":{"collection":"c","record":"r","name":"a.pdf","size":3,"declaredType":"application/pdf","sha256":"x"}}}"#;
        assert_eq!(create_input(ok).ok().unwrap().size, 3);
        for (body, pointer) in [
            (
                r#"{"data":{"type":"attachments","attributes":{"record":"r","name":"a","size":3,"declaredType":"a/b","sha256":"x"}}}"#,
                "/data/attributes/collection",
            ),
            (
                r#"{"data":{"type":"attachments","attributes":{"collection":"c","record":"r","name":"a","size":"3","declaredType":"a/b","sha256":"x"}}}"#,
                "/data/attributes/size",
            ),
            (r#"{"data":{"type":"other","attributes":{}}}"#, "/data/type"),
        ] {
            let answer = create_input(body.as_bytes()).err().unwrap();
            let value: Value = serde_json::from_slice(&answer.body).unwrap();
            assert_eq!(value["errors"][0]["source"]["pointer"], pointer, "{body}");
        }
    }

    /// Kn-dev spec p8/25 R22: a file a user attached names them; a module's does not.
    #[test]
    fn a_users_file_names_who_attached_it() {
        let id = Uuid::now_v7();
        let mut row = Attachment {
            id: Uuid::now_v7(),
            tenant: Uuid::now_v7(),
            collection: "orders".into(),
            record: "r".into(),
            name: "a.pdf".into(),
            size: 3,
            declared_type: "application/pdf".into(),
            sha256: String::new(),
            content_type: None,
            status: crate::attachments::Status::Stored,
            created_by: Creator::User(id),
            created_at: Timestamp::UNIX_EPOCH,
            stored_at: None,
            etag: None,
        };
        let built = resource(&row, "/acme/modules/kn-files/attachments")
            .build()
            .unwrap();
        assert_eq!(
            built["relationships"]["createdByUser"]["data"],
            json!({"type": "users", "id": crate::wire::wire(crate::wire::USER, id)})
        );
        row.created_by = Creator::Module(id);
        let built = resource(&row, "/acme/modules/kn-files/attachments")
            .build()
            .unwrap();
        assert_eq!(built.get("relationships"), None);
    }

    /// Kn-dev spec p8/05 C9: a delegated call (signed `caller.via`) is admitted on `GET` only;
    /// a call without `via` keeps every method.
    #[test]
    fn a_delegated_call_reaches_get_only() {
        assert!(delegated_admits(&Method::GET, true));
        for method in [
            Method::POST,
            Method::DELETE,
            Method::PUT,
            Method::PATCH,
            Method::HEAD,
        ] {
            assert!(!delegated_admits(&method, true), "{method}");
            assert!(delegated_admits(&method, false), "{method}");
        }
    }
}

#[cfg(test)]
mod it;
