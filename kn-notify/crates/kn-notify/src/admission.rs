//! Enqueue admission: the public send, the port and the flow action. Caller variables/addresses have no serializable or Debug path.
use core_api::{
    ApiError,
    body::{self, Target},
};
use core_metadata::{FieldError, WriteError};
use kn_config::Secret;
use serde_json::{Map, Value};
use uuid::Uuid;
/// Opaque source-record linkage; notification delivery never reads the referenced record.
pub struct Record {
    /// Collection name.
    pub kind: String,
    /// Record identity.
    pub id: Uuid,
}
/// Validated mail input, whose sensitive fields are never logged.
pub struct Send {
    /// Single addr-spec.
    pub recipient: Secret<String>,
    /// Stable template key.
    pub key: String,
    /// Optional normalized lookup locale.
    pub locale: Option<String>,
    /// Caller variables before template-schema validation.
    pub variables: Secret<Value>,
    /// Optional opaque linkage.
    pub record: Option<Record>,
    /// The message's org node (kn-dev spec p9/08 R19): the public caller's `nid`, or a
    /// kn-identity port call's `orgNode`; `None` is the root. Stored as given.
    pub org_node: Option<Uuid>,
}
struct Bytes {
    size: usize,
    max: usize,
}
impl std::io::Write for Bytes {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        if bytes.len() > self.max.saturating_sub(self.size) {
            return Err(std::io::Error::other("variables byte limit"));
        }
        self.size += bytes.len();
        Ok(bytes.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}
/// Counts compact JSON bytes without creating another unbounded serialization buffer.
pub fn fits(value: &Value, max: usize) -> bool {
    serde_json::to_writer(Bytes { size: 0, max }, value).is_ok()
}
/// Template keys have dotted lower-case identifier segments, no empty segment or user path.
pub fn key(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 100
        && value.split('.').all(|part| {
            let mut bytes = part.bytes();
            bytes.next().is_some_and(|byte| byte.is_ascii_lowercase())
                && bytes
                    .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_')
        })
}
/// The public collection-name grammar used for opaque record linkage: kn-core's `^[a-z][a-z0-9_-]*$`.
pub fn collection(value: &str) -> bool {
    let mut bytes = value.bytes();
    value.len() <= 100
        && bytes.next().is_some_and(|byte| byte.is_ascii_lowercase())
        && bytes.all(|byte| {
            byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-' || byte == b'_'
        })
}
fn field(name: &str, code: &str, text: &str) -> ApiError {
    WriteError::Validation(vec![FieldError::new(name, code, text)]).into()
}
fn pointer(at: &str, code: &str, text: &str) -> ApiError {
    field("record", code, text).with_source(kn_jsonapi::Source::Pointer(at.to_owned()))
}
fn record(value: Value, at: &str) -> Result<Option<Record>, ApiError> {
    if value.is_null() {
        return Ok(None);
    }
    let Some(object) = value.as_object() else {
        return Err(pointer(
            at,
            "type",
            "Record linkage must be a resource identifier or null",
        ));
    };
    if object
        .keys()
        .any(|name| !matches!(name.as_str(), "type" | "id" | "meta"))
    {
        return Err(pointer(
            at,
            "unknown",
            "Record linkage has an unsupported member",
        ));
    }
    let kind = object
        .get("type")
        .and_then(Value::as_str)
        .filter(|value| collection(value))
        .ok_or_else(|| {
            pointer(
                &format!("{at}/type"),
                "type",
                "Record type must be a collection name",
            )
        })?
        .to_owned();
    let id = object
        .get("id")
        .and_then(Value::as_str)
        .and_then(|id| kn_wire_id::decode(id).ok().map(|(_, uuid)| uuid))
        .filter(|id| !id.is_nil())
        .ok_or_else(|| pointer(&format!("{at}/id"), "format", "Record id must be a wire id"))?;
    Ok(Some(Record { kind, id }))
}
fn attributes(
    mut attrs: Map<String, Value>,
    record: Option<Record>,
    max: usize,
) -> Result<Send, ApiError> {
    let mut errors = Vec::new();
    for name in attrs.keys() {
        if !matches!(name.as_str(), "to" | "templateKey" | "locale" | "variables") {
            errors.push(FieldError::new(
                name,
                "unknown",
                "Unsupported email attribute",
            ));
        }
    }
    let recipient = attrs
        .remove("to")
        .and_then(|value| value.as_str().map(str::to_owned))
        .filter(|value| crate::smtp::address(value).is_some());
    if recipient.is_none() {
        errors.push(FieldError::new(
            "to",
            "format",
            "Recipient must be one addr-spec of at most 254 characters",
        ));
    }
    let template = attrs
        .remove("templateKey")
        .and_then(|value| value.as_str().map(str::to_owned))
        .filter(|value| key(value));
    if template.is_none() {
        errors.push(FieldError::new(
            "templateKey",
            "pattern",
            "Template key must use dotted lower-case identifiers",
        ));
    }
    let locale = match attrs.remove("locale") {
        None => None,
        Some(Value::String(value)) => {
            let tag = crate::locale::normalize(&value);
            if tag.is_none() {
                errors.push(FieldError::new(
                    "locale",
                    "format",
                    "Locale must be a valid language tag",
                ));
            }
            tag
        }
        Some(_) => {
            errors.push(FieldError::new("locale", "type", "Locale must be a string"));
            None
        }
    };
    let variables = attrs
        .remove("variables")
        .unwrap_or_else(|| Value::Object(Map::new()));
    if let Some(object) = variables.as_object() {
        for reserved in ["tenant", "recipient"] {
            if object.contains_key(reserved) {
                errors.push(FieldError::new(
                    &format!("variables/{reserved}"),
                    "reserved",
                    "Reserved render context cannot be overridden",
                ));
            }
        }
    } else {
        errors.push(FieldError::new(
            "variables",
            "type",
            "Variables must be an object",
        ));
    }
    if !fits(&variables, max) {
        errors.push(FieldError::new(
            "variables",
            "maxBytes",
            "Variables exceed the configured byte limit",
        ));
    }
    if !errors.is_empty() {
        return Err(WriteError::Validation(errors).into());
    }
    Ok(Send {
        recipient: Secret::new(
            recipient.ok_or_else(|| field("to", "required", "Recipient is required"))?,
        ),
        key: template
            .ok_or_else(|| field("templateKey", "required", "Template key is required"))?,
        locale,
        variables: Secret::new(variables),
        record,
        org_node: None,
    })
}
/// Public POST write rules reuse Core's shared JSON:API type/id parser, then validate only the
/// notification-specific attributes/linkage. Negotiation/assertion binding run separately.
pub fn public(bytes: &[u8], max: usize) -> Result<Send, ApiError> {
    let mut data = body::resource_object(bytes, Target::Create("email-messages"))?;
    let attrs = match data.remove("attributes") {
        None => Map::new(),
        Some(Value::Object(attrs)) => attrs,
        Some(_) => return Err(field("_record", "type", "Attributes must be an object")),
    };
    let mut related = None;
    if let Some(value) = data.remove("relationships") {
        let Some(mut relationships) = value.as_object().cloned() else {
            return Err(pointer(
                "/data/relationships",
                "type",
                "Relationships must be an object",
            ));
        };
        if let Some(name) = relationships.keys().find(|name| name.as_str() != "record") {
            return Err(pointer(
                &format!("/data/relationships/{name}"),
                "unknown",
                "Unsupported email relationship",
            ));
        }
        if let Some(value) = relationships.remove("record") {
            let Some(mut relationship) = value.as_object().cloned() else {
                return Err(pointer(
                    "/data/relationships/record",
                    "type",
                    "Relationship must be an object",
                ));
            };
            let value = relationship.remove("data").ok_or_else(|| {
                pointer(
                    "/data/relationships/record/data",
                    "required",
                    "Record linkage data is required",
                )
            })?;
            if relationship
                .keys()
                .any(|name| !matches!(name.as_str(), "links" | "meta"))
            {
                return Err(pointer(
                    "/data/relationships/record",
                    "unknown",
                    "Unsupported relationship member",
                ));
            }
            related = record(value, "/data/relationships/record/data")?;
        }
    }
    if data
        .keys()
        .any(|name| !matches!(name.as_str(), "type" | "links" | "meta"))
    {
        return Err(pointer("/data", "unknown", "Unsupported resource member"));
    }
    attributes(attrs, related, max)
}
/// The `send` input of the port `kn-notify.send` (kn-protocol
/// `schemas/ports/kn-notify.send.v1.schema.json`, kn-dev spec p4/07 C22, and `.v2`, spec p6/06
/// C13): closed, spec p2/07's checks for each member. Version 2 adds the six header members of
/// [`Headers`], each checked against its grammar before anything is stored; a version 1 call
/// that names one is refused like any unknown member. Each refusal is a field error at its
/// member (`/to`, `/record/id`, `/references/2`): the send's own members first, then the
/// headers'.
pub fn port(input: &Value, max: usize, version: u64) -> Result<(Send, Headers), ApiError> {
    port_from(input, max, version, false)
}

/// [`port`] for a caller that may name the message's node (kn-dev spec p9/08 R19): only
/// kn-identity's system call, which passes the recipient's default node as `orgNode`, a UUID
/// (`format at /orgNode` otherwise), stored as given. For any other caller `orgNode` is an unknown
/// member (`unknown at /orgNode`) until slice 06 gives module calls their node.
pub fn port_from(
    input: &Value,
    max: usize,
    version: u64,
    names_node: bool,
) -> Result<(Send, Headers), ApiError> {
    let Some(object) = input.as_object() else {
        return Err(field("_record", "type", "The input must be an object"));
    };
    let mut object = object.clone();
    let org_node = if names_node {
        match object.remove("orgNode") {
            None => None,
            Some(value) => Some(
                value
                    .as_str()
                    .filter(|text| text.len() == 36)
                    .and_then(|text| Uuid::try_parse(text).ok())
                    .ok_or_else(|| field("orgNode", "format", "The org node must be a UUID"))?,
            ),
        }
    } else {
        None
    };
    let headers = if version >= 2 {
        Headers::take(&mut object)
    } else {
        Ok(Headers::default())
    };
    let record = object
        .remove("record")
        .map(|value| record(value, "/record"))
        .transpose()?
        .flatten();
    let mut send = attributes(object, record, max)?;
    send.org_node = org_node;
    let headers = headers.map_err(|errors| ApiError::from(WriteError::Validation(errors)))?;
    Ok((send, headers))
}

/// `autoSubmitted` (kn-dev spec p6/06 C13): the `Auto-Submitted` header of the message.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AutoSubmitted {
    /// `auto-generated`: the default, and every mail before version 2.
    #[default]
    Generated,
    /// `auto-replied`.
    Replied,
    /// `no`: a human's mail; no `Auto-Submitted` header is written.
    No,
}

impl AutoSubmitted {
    /// The stored and served value.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Generated => "auto-generated",
            Self::Replied => "auto-replied",
            Self::No => "no",
        }
    }
    /// A stored or given value; anything else is `None`.
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "auto-generated" => Some(Self::Generated),
            "auto-replied" => Some(Self::Replied),
            "no" => Some(Self::No),
            _ => None,
        }
    }
}

/// The header members of `kn-notify.send` version 2 (kn-dev spec p6/06 C13), checked. Stored on
/// the message and used by every delivery attempt. No Debug: addresses are the caller's data.
#[derive(Default)]
pub struct Headers {
    /// `replyTo`: one addr-spec.
    pub reply_to: Option<String>,
    /// `fromName`: the display name for this message in place of `notify.from.name`.
    pub from_name: Option<String>,
    /// `fromAddress`: one addr-spec. The tenant relay rule needs the tenant's settings: the port
    /// checks it (`ports::from_address`).
    pub from_address: Option<String>,
    /// `inReplyTo`: one msg-id.
    pub in_reply_to: Option<String>,
    /// `references`: 1–20 msg-ids joined by single spaces.
    pub references: Option<String>,
    /// `autoSubmitted`.
    pub auto_submitted: AutoSubmitted,
}

/// The most msg-ids of `references`.
const MAX_REFERENCES: usize = 20;
/// The most characters of `references` joined by single spaces (RFC 5322's line limit).
const MAX_REFERENCES_CHARS: usize = 998;
/// The most characters of `fromName`.
const MAX_FROM_NAME: usize = 100;

/// One byte of a msg-id's left or right part: `[!-;=?-~]` (printable ASCII but space, `<`, `>`).
fn msg_id_byte(byte: u8) -> bool {
    matches!(byte, b'!'..=b';' | b'=' | b'?'..=b'~')
}

/// A msg-id (kn-dev spec p6/06 C13): `<` + 1–250 of `[!-;=?-~]` + `@` + 1–250 of the same + `>`.
pub fn msg_id(value: &str) -> bool {
    let Some(inner) = value
        .strip_prefix('<')
        .and_then(|rest| rest.strip_suffix('>'))
    else {
        return false;
    };
    let bytes = inner.as_bytes();
    bytes.iter().all(|byte| msg_id_byte(*byte))
        && bytes.iter().enumerate().any(|(at, byte)| {
            *byte == b'@' && (1..=250).contains(&at) && (1..=250).contains(&(bytes.len() - at - 1))
        })
}

/// `fromName`: 1–100 characters, no control character.
pub fn display_name(value: &str) -> bool {
    let count = value.chars().count();
    (1..=MAX_FROM_NAME).contains(&count) && !value.chars().any(char::is_control)
}

/// One string member of the headers: absent, a value that passes `check`, or a refusal.
fn header(
    object: &mut Map<String, Value>,
    errors: &mut Vec<FieldError>,
    name: &str,
    check: fn(&str) -> bool,
    code: &str,
    detail: &str,
) -> Option<String> {
    match object.remove(name) {
        None => None,
        Some(Value::String(value)) if check(&value) => Some(value),
        Some(Value::String(_)) => {
            errors.push(FieldError::new(name, code, detail));
            None
        }
        Some(_) => {
            errors.push(FieldError::new(name, "type", "The member must be a string"));
            None
        }
    }
}

fn addr_spec(value: &str) -> bool {
    crate::smtp::address(value).is_some()
}

impl Headers {
    /// Removes and checks the six members; each refusal is a field error at its member.
    fn take(object: &mut Map<String, Value>) -> Result<Self, Vec<FieldError>> {
        let mut errors = Vec::new();
        let reply_to = header(
            object,
            &mut errors,
            "replyTo",
            addr_spec,
            "format",
            "Reply-To must be one addr-spec of at most 254 characters",
        );
        let from_name = header(
            object,
            &mut errors,
            "fromName",
            display_name,
            "format",
            "The sender name must be 1-100 characters without a control character",
        );
        let from_address = header(
            object,
            &mut errors,
            "fromAddress",
            addr_spec,
            "format",
            "The From address must be one addr-spec of at most 254 characters",
        );
        let in_reply_to = header(
            object,
            &mut errors,
            "inReplyTo",
            msg_id,
            "format",
            "In-Reply-To must be one msg-id",
        );
        let auto_submitted = header(
            object,
            &mut errors,
            "autoSubmitted",
            |value| AutoSubmitted::parse(value).is_some(),
            "enum",
            "Auto-Submitted must be auto-generated, auto-replied or no",
        );
        let references = match object.remove("references") {
            None => None,
            Some(Value::Array(items)) => {
                if items.is_empty() || items.len() > MAX_REFERENCES {
                    errors.push(FieldError::new(
                        "references",
                        "size",
                        "References must hold 1-20 msg-ids",
                    ));
                }
                let mut ids = Vec::with_capacity(items.len());
                for (at, item) in items.iter().enumerate() {
                    match item.as_str() {
                        Some(id) if msg_id(id) => ids.push(id),
                        _ => errors.push(FieldError::new(
                            &format!("references/{at}"),
                            "format",
                            "Each reference must be one msg-id",
                        )),
                    }
                }
                let joined = ids.join(" ");
                if joined.len() > MAX_REFERENCES_CHARS {
                    errors.push(FieldError::new(
                        "references",
                        "maxLength",
                        "References joined by spaces must be at most 998 characters",
                    ));
                }
                Some(joined)
            }
            Some(_) => {
                errors.push(FieldError::new(
                    "references",
                    "type",
                    "References must be an array of msg-ids",
                ));
                None
            }
        };
        if !errors.is_empty() {
            return Err(errors);
        }
        Ok(Self {
            reply_to,
            from_name,
            from_address,
            in_reply_to,
            references,
            auto_submitted: auto_submitted
                .as_deref()
                .and_then(AutoSubmitted::parse)
                .unwrap_or_default(),
        })
    }
}
/// What a flow's email step links its mail to (kn-dev spec p3/10 C9).
pub enum Link {
    /// `record` absent: the run's record, or none.
    Run,
    /// `record: null`: none.
    None,
    /// The record the step names, stored as given and not read.
    Given(Record),
}
/// A flow's `notify.email` parameters.
pub struct Tool {
    /// The send context, without its linkage.
    pub send: Send,
    /// The linkage the step asks for.
    pub link: Link,
}
/// The email step's resolved parameters (kn-protocol `notify.email.v1` input), which core
/// already checked against the tool's `inputSchema`: the send's own members plus `record`. Each
/// refusal is a field error at its member (`/to`, `/variables/tenant`, `/record/id`).
pub fn tool(parameters: &Value, max: usize) -> Result<Tool, ApiError> {
    let Some(object) = parameters.as_object() else {
        return Err(field("_record", "type", "Parameters must be an object"));
    };
    let mut object = object.clone();
    let link = match object.remove("record") {
        None => Link::Run,
        Some(value) => match record(value, "/record")? {
            None => Link::None,
            Some(record) => Link::Given(record),
        },
    };
    let send = attributes(object, None, max)?;
    Ok(Tool { send, link })
}
/// Converts every variable-schema violation into the shared JSON:API field envelope. Static
/// details deliberately omit schema literals and caller values, including secret const/patterns.
pub fn variables(schema: &Value, value: &Value, backtrack_limit: usize) -> Result<(), ApiError> {
    let errors: Vec<FieldError> =
        core_catalogs::json_schema::validate(schema, value, backtrack_limit)
            .into_iter()
            .map(|error| {
                FieldError::new(
                    &format!("variables{}", error.path),
                    error.code,
                    "Variable does not satisfy the template schema constraint",
                )
            })
            .collect();
    if errors.is_empty() {
        Ok(())
    } else {
        Err(WriteError::Validation(errors).into())
    }
}
#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use serde_json::json;
    fn body(attrs: Value) -> Vec<u8> {
        serde_json::to_vec(&json!({"data":{"type":"email-messages","attributes":attrs}})).unwrap()
    }
    #[test]
    fn collection_names_follow_core_grammar() {
        for name in ["users", "note_parts", "acc-p230", "a1"] {
            assert!(collection(name), "{name}");
        }
        for name in ["", "Users", "1a", "_a", "a.b", "a/b", &"a".repeat(101)] {
            assert!(!collection(name), "{name}");
        }
    }
    #[test]
    fn request_fields_cannot_override_reserved_context_or_use_header_injection() {
        let err=public(&body(json!({"to":"Ada <ada@example.com>","templateKey":"user.invite","variables":{"tenant":{},"recipient":{}}})),65536).err().unwrap();
        let errors = err.errors();
        assert_eq!(errors.len(), 3);
        assert!(public(&body(json!({"to":"ada@example.com\r\nBcc:other@example.com","templateKey":"user.invite"})),65536).is_err());
        let parsed = public(
            &body(json!({"to":"ada@example.com","templateKey":"user.invite","locale":"en-US"})),
            65536,
        )
        .unwrap();
        assert_eq!(parsed.locale.as_deref(), Some("en-us"));
        assert_eq!(parsed.variables.expose(), &json!({}));
    }
    #[test]
    fn shared_type_and_id_rules_run_before_attribute_checks() {
        let err = public(br#"{"data":{"type":"wrong","id":"provided"}}"#, 65536)
            .err()
            .unwrap();
        assert_eq!(err.errors()[0]["code"], "TYPE_CONFLICT");
        let err = public(
            br#"{"data":{"type":"email-messages","id":"provided"}}"#,
            65536,
        )
        .err()
        .unwrap();
        assert_eq!(err.errors()[0]["code"], "CLIENT_ID_UNSUPPORTED");
    }
    #[test]
    fn variables_are_counted_as_compact_utf8_and_schema_errors_do_not_echo_secrets() {
        let vars = json!({"secret":"é".repeat(20)});
        assert!(!fits(&vars, 30));
        assert!(fits(&vars, 60));
        let err = variables(
            &json!({"type":"object","properties":{"secret":{"const":"SECRET-EXPECTED"}}}),
            &json!({"secret":"SECRET-ACTUAL"}),
            1000000,
        )
        .err()
        .unwrap();
        let text = serde_json::to_string(&err.errors()).unwrap();
        assert!(!text.contains("SECRET-"));
        assert!(text.contains("variables/secret"));
    }
    #[test]
    fn the_port_input_is_closed_and_record_linkage_is_opaque() {
        let id = Uuid::now_v7();
        let mut input = json!({"to":"ada@example.com","templateKey":"user.invite","locale":"en_US","record":{"type":"users","id":kn_wire_id::encode(kn_wire_id::Prefix::parse("usr").unwrap(), id)}});
        let (parsed, _) = port(&input, 65536, 1).unwrap();
        assert_eq!(parsed.record.unwrap().id, id);
        assert_eq!(parsed.locale.as_deref(), Some("en-us"));
        for member in ["tenantId", "source", "idempotencyKey", "unexpected"] {
            input[member] = "kn-identity".into();
            assert!(port(&input, 65536, 1).is_err(), "{member}");
            input.as_object_mut().unwrap().remove(member);
        }
        assert!(port(&json!([]), 65536, 1).is_err());
    }
}
