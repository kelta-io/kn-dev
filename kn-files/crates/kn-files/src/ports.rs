//! The port `kn-files.attachments` v1 (kn-dev spec p6/04 C9, kn-protocol
//! `schemas/ports/kn-files.attachments.v1.schema.json`): `create`, `complete`, `get`, `list`,
//! `download-link`, `delete`, each the route's operation as plain JSON. The principal is the
//! calling install's service principal, the signed `caller.sub` of the call (never the unsigned
//! body's `caller.tenantModule`), so a module attaches only to records its own grants may edit.
//! The bytes never cross the port: the module `PUT`s to the upload link itself. **Security path**.
use crate::api::{attributes, input_from};
use crate::attachments::{Attachment, Creator};
use crate::ops::{Caller, Files, FilesError, MAX_PAGE};
use kn_module::Call;
use kn_module::ports::{PortCall, PortError};
use serde_json::{Map, Value, json};
use uuid::Uuid;

/// The port.
pub const PORT: &str = "kn-files.attachments";
/// Its operations.
pub const OPERATIONS: [&str; 6] = [
    "create",
    "complete",
    "get",
    "list",
    "download-link",
    "delete",
];

type Input = Map<String, Value>;

/// The port's error of `error`: `Files.*`, or `Unavailable` (`503`) for kn-files' own failure.
pub fn port_error(error: &FilesError) -> PortError {
    let business = |name: &str, cause: String| PortError::business(name, cause);
    match error {
        FilesError::NotFound => business("Files.NotFound", "NOT_FOUND".into()),
        FilesError::ParentNotEditable => {
            business("Files.Forbidden", "ATTACHMENT_PARENT_NOT_EDITABLE".into())
        }
        FilesError::Invalid { code, pointer } => business(
            "Files.Invalid",
            format!("{code} at {}", port_pointer(pointer)),
        ),
        FilesError::TooLarge { limit } => business(
            "Files.TooLarge",
            format!("ATTACHMENT_TOO_LARGE limit {limit}"),
        ),
        FilesError::TypeNotAllowed { sniffed } => business(
            "Files.TypeNotAllowed",
            sniffed.map_or_else(
                || "ATTACHMENT_TYPE_NOT_ALLOWED at /declaredType".to_owned(),
                |s| format!("ATTACHMENT_TYPE_NOT_ALLOWED sniffed {s}"),
            ),
        ),
        FilesError::LimitReached { limit } => business(
            "Files.LimitReached",
            format!("ATTACHMENT_LIMIT_REACHED limit {limit}"),
        ),
        FilesError::StorageFull { limit } => business(
            "Files.StorageFull",
            format!("FILES_STORAGE_FULL limit {limit}"),
        ),
        FilesError::NotUploaded => business("Files.NotUploaded", "ATTACHMENT_NOT_UPLOADED".into()),
        FilesError::SizeMismatch => business("Files.Invalid", "ATTACHMENT_SIZE_MISMATCH".into()),
        FilesError::ChecksumMismatch => {
            business("Files.Invalid", "ATTACHMENT_CHECKSUM_MISMATCH".into())
        }
        FilesError::Changed => business("Files.Invalid", "ATTACHMENT_CHANGED".into()),
        FilesError::NotStored => business("Files.Invalid", "ATTACHMENT_NOT_STORED".into()),
        FilesError::StoreUnavailable => {
            business("Files.Unavailable", "FILES_STORE_UNAVAILABLE".into())
        }
        FilesError::AccessUnavailable => {
            business("Files.Unavailable", "FILES_ACCESS_UNAVAILABLE".into())
        }
        FilesError::Unavailable => PortError::Unavailable,
    }
}

/// A route pointer (`/data/attributes/size`) as the port input's (`/size`).
fn port_pointer(pointer: &str) -> &str {
    pointer
        .strip_prefix("/data/attributes")
        .filter(|p| !p.is_empty())
        .unwrap_or(pointer)
}

fn invalid(pointer: &str, code: &str) -> PortError {
    PortError::business("Files.Invalid", format!("{code} at {pointer}"))
}

/// The caller of a verified port call: its tenant and the signed `caller.sub`, a `SERVICE`
/// principal. A call without either is `Files.NotFound`.
pub fn caller<B>(call: &Call<B>) -> Result<Caller, PortError> {
    let not_found = || port_error(&FilesError::NotFound);
    let tenant = call
        .tenant_id()
        .and_then(|id| kn_db::TenantId::from_uuid(id).ok())
        .ok_or_else(not_found)?;
    let principal = call
        .caller()
        .filter(|caller| caller.user_type == "SERVICE")
        .and_then(|caller| Uuid::parse_str(&caller.sub).ok())
        .ok_or_else(not_found)?;
    Ok(Caller {
        tenant,
        creator: Creator::Module(principal),
        via: None,
        binding: None,
        assertion: call.context().assertion().clone(),
    })
}

fn output(row: &Attachment) -> Value {
    let mut map = attributes(row);
    map.insert(
        "id".into(),
        json!(crate::wire::wire(crate::wire::ATTACHMENT, row.id)),
    );
    Value::Object(map)
}

fn id_of(input: &Input) -> Result<Uuid, PortError> {
    match input.get("id") {
        Some(Value::String(id)) => {
            crate::wire::stored(crate::wire::ATTACHMENT, id).ok_or_else(|| invalid("/id", "format"))
        }
        None | Some(Value::Null) => Err(invalid("/id", "required")),
        Some(_) => Err(invalid("/id", "type")),
    }
}

fn text<'a>(input: &'a Input, name: &str) -> Result<&'a str, PortError> {
    match input.get(name) {
        Some(Value::String(value)) if !value.is_empty() => Ok(value),
        None | Some(Value::Null) => Err(invalid(&format!("/{name}"), "required")),
        Some(_) => Err(invalid(&format!("/{name}"), "type")),
    }
}

/// Runs `op` for the call: the operation's output, or its port error.
async fn run(files: &Files, op: &str, call: Call<PortCall<Input>>) -> Result<Value, PortError> {
    let caller = caller(&call)?;
    let input = call.into_body().input;
    let map = |e: FilesError| port_error(&e);
    match op {
        "create" => {
            let create =
                input_from(&input, "").map_err(|(pointer, code)| invalid(&pointer, code))?;
            let created = files.create(&caller, create).await.map_err(map)?;
            let mut out = output(&created.attachment);
            if let Value::Object(members) = &mut out {
                members.insert(
                    "upload".into(),
                    json!({
                        "url": created.upload.url.as_str(),
                        "method": "PUT",
                        "headers": created.upload.headers.iter().map(|(k, v)| (k.clone(), Value::String(v.clone()))).collect::<Map<_, _>>(),
                        "expiresAt": created.upload.expires_at.to_string(),
                    }),
                );
            }
            Ok(out)
        }
        "complete" => Ok(output(
            &files.complete(&caller, id_of(&input)?).await.map_err(map)?,
        )),
        "get" => Ok(output(
            &files.get(&caller, id_of(&input)?).await.map_err(map)?,
        )),
        "list" => {
            let (collection, record) = (text(&input, "collection")?, text(&input, "record")?);
            let size = match input.get("pageSize") {
                None | Some(Value::Null) => 20,
                Some(value) => value
                    .as_u64()
                    .and_then(|v| u32::try_from(v).ok())
                    .filter(|v| (1..=MAX_PAGE).contains(v))
                    .ok_or_else(|| invalid("/pageSize", "maximum"))?,
            };
            let after = match input.get("after") {
                None | Some(Value::Null) => None,
                Some(Value::String(id)) => Some(
                    crate::wire::stored(crate::wire::ATTACHMENT, id)
                        .ok_or_else(|| invalid("/after", "format"))?,
                ),
                Some(_) => return Err(invalid("/after", "type")),
            };
            let page = files
                .list(&caller, collection, record, after, size)
                .await
                .map_err(map)?;
            Ok(json!({
                "attachments": page.rows.iter().map(output).collect::<Vec<_>>(),
                "next": page.next,
            }))
        }
        "download-link" => {
            let (_, link) = files
                .download_link(&caller, id_of(&input)?)
                .await
                .map_err(map)?;
            Ok(
                json!({"url": link.link.url.as_str(), "expiresAt": link.link.expires_at.to_string()}),
            )
        }
        "delete" => {
            files.delete(&caller, id_of(&input)?).await.map_err(map)?;
            Ok(json!({}))
        }
        _ => Err(PortError::Unavailable),
    }
}

/// The six operations, registered on `builder`.
pub fn register(files: Files, mut builder: kn_module::Builder) -> kn_module::Builder {
    for op in OPERATIONS {
        let files = files.clone();
        builder = builder.port_op::<Input, Value, _, _>(PORT, op, move |call| {
            let files = files.clone();
            async move { run(&files, op, call).await }
        });
    }
    builder
}

#[cfg(test)]
mod it;
