//! Closed request and original signed body parsing for the native media receipt capability.

use std::sync::OnceLock;

use axum::http::StatusCode;
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use core_authz::error::ApiError;
use serde::Deserialize;
use serde_json::Value;
use uuid::Uuid;

const REQUEST_SCHEMA: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../../kn-protocol/schemas/internal/kn-files-public-media.v1.schema.json"
));
const BODY_SCHEMA: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../../kn-protocol/schemas/modules/public-media-requests.v1.schema.json"
));
pub(super) const MAX_BODY: usize = 64 * 1024;
const MAX_ORIGINAL: usize = 16 * 1024;

#[derive(Deserialize)]
#[serde(
    tag = "operation",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub(super) enum Request {
    PrepareIntake {
        assertion: String,
        body: String,
    },
    PreparePublication {
        assertion: String,
        body: String,
    },
    PrepareCompletion {
        assertion: String,
        upload_id: Uuid,
        receipt_id: Uuid,
    },
    Reserve {
        assertion: String,
        upload_id: Uuid,
        attachment_id: Uuid,
        public_id: Uuid,
        body: String,
    },
    Commit {
        assertion: String,
        upload_id: Uuid,
        receipt_id: Uuid,
        verified: VerifiedBytes,
        body: Option<String>,
    },
    RegisterPublication {
        assertion: String,
        upload_id: Uuid,
        public_id: Uuid,
        attachment_id: Uuid,
        collection: String,
        record: String,
        catalog_key: String,
        body: String,
    },
    ReviewIntent {
        assertion: String,
        upload_ids: Vec<Uuid>,
    },
    ApprovePublication {
        assertion: String,
        upload_id: Uuid,
        receipt_id: Uuid,
        body: String,
    },
    ReadPublishedParent {
        assertion: String,
        public_ids: Vec<Uuid>,
    },
    Cancel {
        assertion: String,
        upload_id: Uuid,
        receipt_id: Uuid,
        body: Option<String>,
    },
    CompensatePristine {
        assertion: String,
        upload_id: Uuid,
        receipt_id: Uuid,
    },
    RevokePublication {
        assertion: String,
        public_id: Uuid,
    },
}

impl Request {
    pub(super) fn assertion(&self) -> &str {
        match self {
            Self::PrepareIntake { assertion, .. }
            | Self::PreparePublication { assertion, .. }
            | Self::PrepareCompletion { assertion, .. }
            | Self::Reserve { assertion, .. }
            | Self::Commit { assertion, .. }
            | Self::RegisterPublication { assertion, .. }
            | Self::ReviewIntent { assertion, .. }
            | Self::ApprovePublication { assertion, .. }
            | Self::ReadPublishedParent { assertion, .. }
            | Self::Cancel { assertion, .. }
            | Self::CompensatePristine { assertion, .. }
            | Self::RevokePublication { assertion, .. } => assertion,
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct VerifiedBytes {
    pub attachment_id: Uuid,
    pub size: u64,
    pub sha256: String,
    pub content_type: String,
    pub etag: String,
}

fn invalid(pointer: &str) -> ApiError {
    ApiError::at(
        StatusCode::BAD_REQUEST,
        "INVALID_PAYLOAD",
        "The public-media request is invalid",
        pointer,
    )
}

fn schema(
    source: &str,
    cache: &'static OnceLock<Result<jsonschema::Validator, ()>>,
) -> Result<&'static jsonschema::Validator, ApiError> {
    cache
        .get_or_init(|| {
            let document = serde_json::from_str(source).map_err(|_| ())?;
            jsonschema::options()
                .should_validate_formats(true)
                .build(&document)
                .map_err(|_| ())
        })
        .as_ref()
        .map_err(|_| ApiError::busy(&"native media schema unavailable"))
}

pub(super) fn parse(bytes: &[u8]) -> Result<Request, ApiError> {
    static VALIDATOR: OnceLock<Result<jsonschema::Validator, ()>> = OnceLock::new();
    if bytes.len() > MAX_BODY {
        return Err(invalid(""));
    }
    let request = serde_json::from_slice(bytes).map_err(|_| invalid(""))?;
    let value = serde_json::from_slice(bytes).map_err(|_| invalid(""))?;
    let validator = schema(REQUEST_SCHEMA, &VALIDATOR)?;
    if let Some(error) = validator.iter_errors(&value).next() {
        return Err(invalid(&error.instance_path().to_string()));
    }
    Ok(request)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Intake {
    pub collection: String,
    pub catalog_key: String,
    pub name: String,
    pub content_type: String,
    pub size: u64,
    pub sha256: String,
    pub caption: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Publication {
    pub collection: String,
    pub record: String,
    pub attachment_id: String,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(super) enum Decision {
    Approve,
    Reject,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Document<T> {
    data: Resource<T>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Resource<T> {
    #[serde(rename = "type")]
    kind: String,
    attributes: T,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Approval {
    decision: Decision,
}

fn original<T: for<'de> Deserialize<'de>>(encoded: &str, hash: &str, kind: &str) -> Result<T, ApiError> {
    static VALIDATOR: OnceLock<Result<jsonschema::Validator, ()>> = OnceLock::new();
    if encoded.is_empty() || encoded.len() > 21_846 {
        return Err(invalid("/body"));
    }
    let bytes = URL_SAFE_NO_PAD.decode(encoded).map_err(|_| invalid("/body"))?;
    if bytes.len() > MAX_ORIGINAL || URL_SAFE_NO_PAD.encode(&bytes) != encoded || kn_jose::sha256_b64url(&bytes) != hash
    {
        return Err(ApiError::unauthorized());
    }
    let doc: Document<T> = serde_json::from_slice(&bytes).map_err(|_| invalid("/body"))?;
    if doc.data.kind != kind {
        return Err(invalid("/body/data/type"));
    }
    let value: Value = serde_json::from_slice(&bytes).map_err(|_| invalid("/body"))?;
    if let Some(error) = schema(BODY_SCHEMA, &VALIDATOR)?.iter_errors(&value).next() {
        return Err(invalid(&format!("/body{}", error.instance_path())));
    }
    Ok(doc.data.attributes)
}

pub(super) fn intake(body: &str, hash: &str) -> Result<Intake, ApiError> {
    let input: Intake = original(body, hash, "public-media-uploads")?;
    if input.name.trim().is_empty()
        || input
            .caption
            .as_ref()
            .is_some_and(|caption| caption.chars().any(|ch| ch.is_control() || matches!(ch, '<' | '>')))
    {
        return Err(invalid("/body/data/attributes"));
    }
    Ok(input)
}

pub(super) fn publication(body: &str, hash: &str) -> Result<Publication, ApiError> {
    original(body, hash, "public-media-publications")
}

pub(super) fn approval(body: &str, hash: &str) -> Result<Decision, ApiError> {
    let input: Approval = original(body, hash, "public-media-approvals")?;
    Ok(input.decision)
}
