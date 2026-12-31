//! The exact native public-media routes (P6/15). Native admission is verified before these
//! handlers; each state-changing or public read asks Core's closed capability again. No guest
//! uses the ordinary attachment port or its member principal.
use crate::core::CoreError;
use crate::ops::{Files, FilesError};
use crate::public_media_state::{self as state, Intake, IntakePolicy, Intent, Refusal, Reserved};
use crate::store::{ObjectKey, ObjectStore, StoreError};
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use http::{Method, StatusCode};
use kn_db::TenantId;
use kn_module::routes::{RouteAnswer, RouteCall};
use serde::Deserialize;
use serde_json::{Map, Value, json};
use std::sync::Arc;
use subtle::ConstantTimeEq;
use uuid::Uuid;

const UPLOADS: &str = "public-media-uploads";
const COMPLETIONS: &str = "public-media-completions";
const LIST: &str = "public-media-list";
const CONTENT: &str = "public-media-content";
const PUBLICATIONS: &str = "public-media-publications";
const REVIEW_LIST: &str = "public-media-review-list";
const REVIEW_CONTENT: &str = "public-media-review-content";
const APPROVALS: &str = "public-media-approvals";
const REVOCATION: &str = "public-media-revocation";
const PAGE: usize = 50;
const MAX_BATCHES: usize = 8;

#[derive(Debug)]
enum Failure {
    Files(FilesError),
    Rate,
    BadRequest,
    Forbidden,
}
impl From<FilesError> for Failure {
    fn from(value: FilesError) -> Self {
        Self::Files(value)
    }
}
impl From<CoreError> for Failure {
    fn from(value: CoreError) -> Self {
        match value {
            CoreError::NotFound | CoreError::Refused(401 | 403) => {
                Self::Files(FilesError::NotFound)
            }
            CoreError::Refused(429) => Self::Rate,
            CoreError::Refused(400) => Self::BadRequest,
            _ => Self::Files(FilesError::Unavailable),
        }
    }
}
fn failure(value: Failure) -> RouteAnswer {
    match value {
        Failure::Files(error) => crate::api::error(&error),
        Failure::Rate => json_api(
            StatusCode::TOO_MANY_REQUESTS,
            json!({"errors":[{"status":"429","code":"RATE_LIMIT_EXCEEDED","title":"Too Many Requests"}]}),
        ),
        Failure::Forbidden => json_api(
            StatusCode::FORBIDDEN,
            json!({"errors":[{"status":"403","code":"FORBIDDEN","title":"Forbidden"}]}),
        ),
        Failure::BadRequest => json_api(
            StatusCode::BAD_REQUEST,
            json!({"errors":[{"status":"400","code":"INVALID_PAYLOAD","title":"Bad Request"}]}),
        ),
    }
}
fn json_api(status: StatusCode, value: Value) -> RouteAnswer {
    match serde_json::to_vec(&value) {
        Ok(bytes) => RouteAnswer::new(status, kn_jsonapi::MEDIA_TYPE, bytes),
        Err(_) => RouteAnswer::empty(StatusCode::INTERNAL_SERVER_ERROR),
    }
}
fn absent() -> Failure {
    FilesError::NotFound.into()
}
fn unavailable() -> Failure {
    FilesError::Unavailable.into()
}
fn tenant(call: &RouteCall) -> Result<TenantId, Failure> {
    call.context()
        .tenant_id()
        .and_then(|id| TenantId::from_uuid(id).ok())
        .ok_or_else(absent)
}
fn audit_actor(call: &RouteCall) -> Result<kn_audit::Actor, Failure> {
    if call.is_public() {
        return Ok(kn_audit::Actor::anonymous());
    }
    let caller = call.caller().ok_or(Failure::Forbidden)?;
    let user = Uuid::parse_str(&caller.sub).map_err(|_| Failure::Forbidden)?;
    let node = caller.node().ok_or(Failure::Forbidden)?;
    Ok(kn_audit::Actor::user(user).at(node, caller.assignment()))
}
fn id(value: &str) -> Result<Uuid, Failure> {
    let id = Uuid::parse_str(value).map_err(|_| absent())?;
    if id.is_nil() || id.to_string() != value {
        return Err(absent());
    }
    Ok(id)
}
fn path_id(call: &RouteCall, prefix: &str, suffix: &str) -> Result<Uuid, Failure> {
    id(call
        .rest()
        .strip_prefix(prefix)
        .and_then(|value| value.strip_suffix(suffix))
        .ok_or_else(absent)?)
}
fn request<T: for<'de> Deserialize<'de>>(
    call: &RouteCall,
    kind: &str,
    maximum: usize,
) -> Result<T, Failure> {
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
    if call.body().len() > maximum {
        return Err(Failure::BadRequest);
    }
    let doc: Document<T> = serde_json::from_slice(call.body()).map_err(|_| Failure::BadRequest)?;
    if doc.data.kind != kind {
        return Err(Failure::BadRequest);
    }
    Ok(doc.data.attributes)
}
fn encoded(call: &RouteCall) -> String {
    URL_SAFE_NO_PAD.encode(call.body())
}
fn deadline(call: &RouteCall) -> tokio::time::Instant {
    call.deadline()
        .map(tokio::time::Instant::from_std)
        .unwrap_or_else(|| tokio::time::Instant::now() + std::time::Duration::from_secs(15))
}
fn supported(mime: &str) -> bool {
    matches!(
        mime,
        "image/png" | "image/jpeg" | "image/gif" | "image/webp"
    )
}
fn sha256(bytes: &[u8]) -> String {
    crate::store::sigv4::sha256_hex(bytes)
}
fn digest_shape(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}
fn plain_caption(value: &str) -> bool {
    value.chars().count() <= 280
        && !value
            .chars()
            .any(|c| c.is_control() || matches!(c, '<' | '>'))
}
fn canonical_collection(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 100
        && value.as_bytes()[0].is_ascii_lowercase()
        && value
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'_' | b'-'))
}
fn upload_response(
    status: StatusCode,
    upload: Uuid,
    state: &str,
    public: Option<Uuid>,
) -> RouteAnswer {
    let mut attributes = json!({"status":state});
    if let Some(public) = public {
        attributes["publicId"] = json!(public);
    }
    json_api(
        status,
        json!({"data":{"type":"public-media-uploads","id":upload,"attributes":attributes}}),
    )
}
fn store_problem(error: StoreError) -> Failure {
    match error {
        StoreError::NotFound => FilesError::NotUploaded.into(),
        StoreError::PreconditionFailed => FilesError::Changed.into(),
        _ => FilesError::StoreUnavailable.into(),
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct UploadInput {
    collection: String,
    catalog_key: String,
    name: String,
    content_type: String,
    size: u64,
    sha256: String,
    caption: Option<String>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct CompletionInput {
    completion_secret: String,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct CommitAnswer {
    media_record_id: String,
    public_id: Uuid,
}
#[derive(Clone, Deserialize, serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct Binding {
    collection_id: Uuid,
    catalog_record_id: Uuid,
    policy_revision: Value,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Decision {
    public_id: Uuid,
    allowed: bool,
    max_object_bytes: Option<u64>,
    allow_caption: bool,
    allowed_types: Vec<String>,
}
#[derive(Deserialize)]
struct Decisions {
    records: Vec<Decision>,
    binding: Option<Binding>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct PublicationInput {
    collection: String,
    record: String,
    attachment_id: String,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct PublicationPolicy {
    policy: IntakePolicy,
    catalog_key: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ApprovalInput {
    decision: String,
}
#[derive(Clone, Deserialize, serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct ReviewBinding {
    collection_id: Uuid,
    policy_revision: Value,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ReviewDecision {
    upload_id: Uuid,
    allowed: bool,
    catalog_record: Option<String>,
    catalog_collection: Option<String>,
}
#[derive(Deserialize)]
struct Reviews {
    records: Vec<ReviewDecision>,
    binding: Option<ReviewBinding>,
}
impl Decision {
    fn admits(&self, row: &Intent) -> bool {
        self.public_id == row.public_id
            && self.allowed
            && self.max_object_bytes.is_some_and(|maximum| {
                u64::try_from(row.derivative_size).is_ok_and(|size| size <= maximum)
            })
            && row
                .derivative_type
                .as_ref()
                .is_some_and(|mime| self.allowed_types.contains(mime))
    }
}
/// The native media endpoints over the normal Files state and store port.
#[derive(Clone)]
pub struct Api {
    files: Files,
}
impl Api {
    /// Construct the public-media handlers. Only the approved native manifest registers them.
    pub fn new(files: Files) -> Self {
        Self { files }
    }

    /// Wire the four Guest route keys to the bounded native handlers.
    pub fn register(self, builder: kn_module::Builder) -> kn_module::Builder {
        let mut builder = builder;
        for key in [
            UPLOADS,
            COMPLETIONS,
            LIST,
            CONTENT,
            PUBLICATIONS,
            REVIEW_LIST,
            REVIEW_CONTENT,
            APPROVALS,
            REVOCATION,
        ] {
            let api = self.clone();
            builder = builder.route(key, move |call| {
                let api = api.clone();
                async move { api.serve(call, key).await }
            });
        }
        builder
    }
    async fn serve(&self, call: RouteCall, key: &str) -> RouteAnswer {
        let public = matches!(key, UPLOADS | COMPLETIONS | LIST | CONTENT);
        if call.is_public() != public || call.route().key != key || call.context().has_token() {
            return failure(absent());
        }
        if public
            && call.route().guest_media_admission
                != kn_jose::guest_media::GuestMediaAdmission::for_key(key)
        {
            return failure(absent());
        }
        if !public
            && call
                .caller()
                .is_none_or(|caller| !matches!(caller.user_type.as_str(), "INTERNAL" | "PORTAL"))
        {
            return failure(Failure::Forbidden);
        }
        let timeout = deadline(&call);
        let result = tokio::time::timeout_at(timeout, async {
            match key {
                UPLOADS => self.intake(&call).await,
                COMPLETIONS => self.complete(&call).await,
                LIST => self.list(&call).await,
                CONTENT => self.content(&call).await,
                PUBLICATIONS => self.publication(&call).await,
                REVIEW_LIST => self.review_list(&call).await,
                REVIEW_CONTENT => self.review_content(&call).await,
                APPROVALS => self.approval(&call).await,
                REVOCATION => self.revocation(&call).await,
                _ => Err(absent()),
            }
        })
        .await;
        match result {
            Ok(Ok(answer)) => answer,
            Ok(Err(error)) => failure(error),
            Err(_) => failure(unavailable()),
        }
    }
    async fn core<T: for<'de> Deserialize<'de>>(
        &self,
        call: &RouteCall,
        operation: Value,
    ) -> Result<T, Failure> {
        let Value::Object(operation) = operation else {
            return Err(unavailable());
        };
        let left = deadline(call).saturating_duration_since(tokio::time::Instant::now());
        if left.is_zero() {
            return Err(unavailable());
        }
        self.files
            .core()
            .public_media(
                call.context().assertion(),
                operation,
                left.min(self.files.settings().platform().check_timeout()),
            )
            .await
            .map_err(Into::into)
    }
    fn store(&self) -> Result<Arc<dyn ObjectStore>, Failure> {
        self.files
            .store_slot()
            .store()
            .ok_or_else(|| FilesError::StoreUnavailable.into())
    }

    async fn intake(&self, call: &RouteCall) -> Result<RouteAnswer, Failure> {
        if call.method() != Method::POST
            || call.rest() != "/public-media-uploads"
            || call.query().is_some()
        {
            return Err(absent());
        }
        let tenant = tenant(call)?;
        let input: UploadInput = request(call, "public-media-uploads", 16 * 1024)?;
        if !canonical_collection(&input.collection)
            || !kn_wire_id::is_wire_shaped(&input.catalog_key)
            || !digest_shape(&input.sha256)
            || !supported(&input.content_type)
            || input.size == 0
            || input
                .caption
                .as_deref()
                .is_some_and(|caption| !plain_caption(caption))
        {
            return Err(Failure::BadRequest);
        }
        let name = crate::names::clean(&input.name).map_err(|_| Failure::BadRequest)?;
        // Preview resolves the exact stable policy before any storage reservation, and Core's
        // second call repeats the policy and Guest parent authorization under its receipt lock.
        let policy: IntakePolicy = self
            .core(
                call,
                json!({"operation":"prepareIntake","body":encoded(call)}),
            )
            .await?;
        let intake = Intake {
            collection: &input.collection,
            name: &name,
            size: input.size,
            content_type: &input.content_type,
            sha256: &input.sha256,
            caption: input.caption.as_deref(),
        };
        let reservation = match state::reserve(&self.files, tenant, &policy, &intake).await? {
            Ok(value) => value,
            Err(Refusal::Attempts | Refusal::Pending | Refusal::Bytes) => {
                return Err(Failure::Rate);
            }
            Err(Refusal::Policy) => return Err(absent()),
        };
        let upload = reservation.upload_id;
        let reply:Result<Reserved,Failure>=self.core(call,json!({"operation":"reserve","uploadId":upload,"attachmentId":reservation.attachment_id,"publicId":reservation.public_id,"body":encoded(call)})).await;
        let receipt = match reply {
            Ok(value) => value,
            Err(error) => {
                state::cancel(&self.files, tenant, upload, audit_actor(call)?).await?;
                return Err(error);
            }
        };
        if let Err(error) = state::bind(&self.files, tenant, &reservation, &receipt).await {
            state::cancel(&self.files, tenant, upload, audit_actor(call)?).await?;
            return Err(error.into());
        }
        let now = jiff::Timestamp::now();
        let expiry = receipt.expires_at.as_second().min(policy.expires_at);
        let ttl = u32::try_from(expiry.saturating_sub(now.as_second())).map_err(|_| absent())?;
        if ttl == 0 {
            state::cancel(&self.files, tenant, upload, audit_actor(call)?).await?;
            return Err(absent());
        }
        let store = self.store()?;
        let key = ObjectKey::attachment(tenant.as_uuid(), reservation.attachment_id);
        let checksum = crate::store::s3::checksum_b64(&input.sha256).ok_or(Failure::BadRequest)?;
        let link = store.presign_put(&key, input.size, &checksum, ttl, now);
        let headers: Map<String, Value> = link
            .headers
            .into_iter()
            .map(|(key, value)| (key, Value::String(value)))
            .collect();
        Ok(json_api(
            StatusCode::CREATED,
            json!({"data":{"type":"public-media-uploads","id":upload,"attributes":{"status":"PENDING","expiresAt":link.expires_at.to_string()},"meta":{"upload":{"url":link.url.as_str(),"method":"PUT","headers":headers,"expiresAt":link.expires_at.to_string()},"completionSecret":reservation.secret.expose()}}}),
        ))
    }

    async fn intent(&self, tenant: TenantId, upload: Uuid) -> Result<Intent, Failure> {
        let mut tx = self.files.begin(tenant).await?;
        let row = state::read(&mut tx, upload, false)
            .await?
            .ok_or_else(absent)?;
        tx.commit().await.map_err(|_| unavailable())?;
        Ok(row)
    }
    async fn verify_original(
        &self,
        tenant: TenantId,
        row: &Intent,
        maximum: u64,
    ) -> Result<(bytes::Bytes, String), Failure> {
        let store = self.store()?;
        let key = ObjectKey::attachment(tenant.as_uuid(), row.attachment_id);
        let size = u64::try_from(row.original_size).map_err(|_| unavailable())?;
        if size > maximum {
            return Err(FilesError::TooLarge { limit: maximum }.into());
        }
        let head = store.head(&key).await.map_err(store_problem)?;
        if head.size != size {
            return Err(FilesError::SizeMismatch.into());
        }
        let expected =
            crate::store::s3::checksum_b64(&row.original_digest).ok_or_else(unavailable)?;
        if head.checksum_sha256.as_deref() != Some(expected.as_str()) {
            return Err(FilesError::ChecksumMismatch.into());
        }
        if row
            .original_etag
            .as_ref()
            .is_some_and(|etag| etag != &head.etag)
        {
            return Err(FilesError::Changed.into());
        }
        let bytes = store
            .get_range(&key, size, &head.etag)
            .await
            .map_err(store_problem)?;
        if bytes.len() as u64 != size || sha256(&bytes) != row.original_digest {
            return Err(FilesError::ChecksumMismatch.into());
        }
        let sniffed = crate::sniff::sniff(&bytes, &row.original_type);
        if sniffed != row.original_type {
            return Err(FilesError::TypeNotAllowed {
                sniffed: Some(sniffed),
            }
            .into());
        }
        Ok((bytes, head.etag))
    }
    async fn derive(
        &self,
        call: &RouteCall,
        tenant: TenantId,
        row: &Intent,
        policy: &IntakePolicy,
    ) -> Result<String, Failure> {
        let (bytes, etag) = self
            .verify_original(tenant, row, policy.max_object_bytes)
            .await?;
        let derived = crate::public_image::derive(
            bytes,
            row.original_type.clone(),
            usize::try_from(policy.max_object_bytes).map_err(|_| unavailable())?,
            deadline(call),
        )
        .await
        .map_err(|error| match error {
            crate::public_image::ImageError::Deadline => unavailable(),
            crate::public_image::ImageError::Limit => FilesError::TooLarge {
                limit: policy.max_object_bytes,
            }
            .into(),
            crate::public_image::ImageError::Invalid => {
                FilesError::TypeNotAllowed { sniffed: None }.into()
            }
        })?;
        let size = derived.bytes.len() as u64;
        let digest = sha256(&derived.bytes);
        state::reserve_derivative(
            &self.files,
            tenant,
            row.upload_id,
            &etag,
            size,
            derived.content_type,
            &digest,
            policy.max_tenant_bytes,
        )
        .await?;
        let store = self.store()?;
        let key = ObjectKey::public_derivative(tenant.as_uuid(), row.public_id);
        let checksum = crate::store::s3::checksum_b64(&digest).ok_or_else(unavailable)?;
        match store.put_immutable(&key, derived.bytes, &checksum).await {
            Ok(()) | Err(StoreError::PreconditionFailed) => {}
            Err(error) => return Err(store_problem(error)),
        }
        let head = store.head(&key).await.map_err(store_problem)?;
        if head.size != size || head.checksum_sha256.as_deref() != Some(checksum.as_str()) {
            return Err(FilesError::Changed.into());
        }
        state::verified(
            &self.files,
            tenant,
            row.upload_id,
            &head.etag,
            policy.moderated,
            audit_actor(call)?,
        )
        .await
        .map_err(Into::into)
    }
    async fn complete(&self, call: &RouteCall) -> Result<RouteAnswer, Failure> {
        if call.method() != Method::POST || call.query().is_some() {
            return Err(absent());
        }
        let tenant = tenant(call)?;
        let upload = path_id(call, "/public-media-uploads/", "/completions")?;
        let input: CompletionInput = request(call, "public-media-completions", 2048)?;
        let row = self.intent(tenant, upload).await?;
        if !row.admits_secret(&input.completion_secret, jiff::Timestamp::now().as_second())
            || !matches!(
                row.state.as_str(),
                "PENDING" | "AWAITING_APPROVAL" | "READY" | "COMMITTING" | "PUBLISHED"
            )
        {
            return Err(absent());
        }
        let receipt = row.receipt_id.ok_or_else(absent)?;
        let policy: IntakePolicy = self
            .core(
                call,
                json!({"operation":"prepareCompletion","uploadId":upload,"receiptId":receipt}),
            )
            .await?;
        if policy.collection_id != row.collection_id
            || policy.catalog_record_id != row.catalog_record_id
        {
            return Err(absent());
        }
        let current = if row.state == "PENDING" {
            self.derive(call, tenant, &row, &policy).await?
        } else {
            row.state.clone()
        };
        if current == "AWAITING_APPROVAL" {
            return Ok(upload_response(
                StatusCode::OK,
                upload,
                "AWAITING_APPROVAL",
                None,
            ));
        }
        if current == "PUBLISHED" {
            return Ok(upload_response(
                StatusCode::OK,
                upload,
                "PUBLISHED",
                Some(row.public_id),
            ));
        }
        if policy.moderated {
            return Err(absent());
        }
        self.commit_guest(call, tenant, upload, false, None).await
    }
    async fn verify_stored_versions(&self, tenant: TenantId, row: &Intent) -> Result<(), Failure> {
        let store = self.store()?;
        for (key, size, digest, etag) in [
            (
                ObjectKey::attachment(tenant.as_uuid(), row.attachment_id),
                row.original_size,
                Some(row.original_digest.as_str()),
                row.original_etag.as_deref(),
            ),
            (
                ObjectKey::public_derivative(tenant.as_uuid(), row.public_id),
                row.derivative_size,
                row.derivative_digest.as_deref(),
                row.derivative_etag.as_deref(),
            ),
        ] {
            let (Some(digest), Some(etag)) = (digest, etag) else {
                return Err(absent());
            };
            let size = u64::try_from(size).map_err(|_| unavailable())?;
            let head = store.head(&key).await.map_err(store_problem)?;
            if head.size != size
                || head.etag != etag
                || head.checksum_sha256 != crate::store::s3::checksum_b64(digest)
            {
                return Err(FilesError::Changed.into());
            }
        }
        Ok(())
    }
    async fn commit_guest(
        &self,
        call: &RouteCall,
        tenant: TenantId,
        upload: Uuid,
        moderator: bool,
        body: Option<String>,
    ) -> Result<RouteAnswer, Failure> {
        let row = state::committing(&self.files, tenant, upload, moderator).await?;
        let receipt = row.receipt_id.ok_or_else(absent)?;
        self.verify_stored_versions(tenant, &row).await?;
        let mut operation = json!({"operation":"commit","uploadId":upload,"receiptId":receipt,"verified":{"attachmentId":row.attachment_id,"size":row.original_size,"sha256":row.original_digest,"contentType":row.original_type,"etag":row.original_etag}});
        if let Some(body) = body {
            operation["body"] = json!(body)
        }
        let result: CommitAnswer = self.core(call, operation).await?;
        if result.public_id != row.public_id
            || row.media_record.as_deref() != Some(result.media_record_id.as_str())
        {
            return Err(unavailable());
        }
        state::publish(
            &self.files,
            tenant,
            upload,
            receipt,
            result.public_id,
            &result.media_record_id,
            audit_actor(call)?,
        )
        .await?;
        Ok(upload_response(
            StatusCode::OK,
            upload,
            "PUBLISHED",
            Some(result.public_id),
        ))
    }

    async fn decisions(&self, call: &RouteCall, ids: &[Uuid]) -> Result<Decisions, Failure> {
        self.core(
            call,
            json!({"operation":"readPublishedParent","publicIds":ids}),
        )
        .await
    }
    async fn list(&self, call: &RouteCall) -> Result<RouteAnswer, Failure> {
        if call.method() != Method::GET || call.rest() != "/public-media" {
            return Err(absent());
        }
        let tenant = tenant(call)?;
        let binding = self
            .decisions(call, &[])
            .await?
            .binding
            .ok_or_else(absent)?;
        let pairs = call.query_pairs();
        let cursor = pairs
            .iter()
            .find(|(key, _)| key == "cursor")
            .map(|(_, value)| value.as_str());
        let mut after = cursor
            .map(|cursor| self.decode_cursor(tenant, &binding, cursor))
            .transpose()?;
        if let Some(cursor) = after {
            if !self
                .decisions(call, &[cursor])
                .await?
                .records
                .iter()
                .any(|entry| entry.public_id == cursor && entry.allowed)
            {
                return Err(absent());
            }
        }
        let mut items = Vec::new();
        let mut next = None;
        for _ in 0..MAX_BATCHES {
            let candidates = state::gallery(
                &self.files,
                tenant,
                binding.collection_id,
                binding.catalog_record_id,
                after,
            )
            .await?;
            if candidates.is_empty() {
                break;
            }
            let ids: Vec<Uuid> = candidates.iter().map(|row| row.public_id).collect();
            let decisions = self.decisions(call, &ids).await?;
            let length = candidates.len();
            for row in candidates {
                after = Some(row.public_id);
                let Some(decision) = decisions
                    .records
                    .iter()
                    .find(|decision| decision.admits(&row))
                else {
                    continue;
                };
                if items.len() == PAGE {
                    next = items
                        .last()
                        .and_then(|value: &Value| value["id"].as_str())
                        .and_then(|value| Uuid::parse_str(value).ok())
                        .map(|id| self.cursor(tenant, &binding, id))
                        .transpose()?;
                    break;
                }
                let slug = call.tenant_slug().ok_or_else(absent)?;
                let mut attributes = json!({"contentUrl":format!("/{slug}/modules/kn-files/public-media/{}/content",row.public_id),"contentType":row.derivative_type,"size":row.derivative_size});
                if decision.allow_caption
                    && let Some(caption) = row.caption
                {
                    attributes["caption"] = json!(caption)
                }
                items.push(
                    json!({"type":"public-media","id":row.public_id,"attributes":attributes}),
                );
            }
            if next.is_some() || length < PAGE {
                break;
            }
        }
        let mut document = json!({"data":items});
        if let Some(next) = next {
            document["meta"] = json!({"nextCursor":next});
        }
        state::audit_read(
            &self.files,
            tenant,
            binding.collection_id,
            None,
            audit_actor(call)?,
        )
        .await?;
        Ok(json_api(StatusCode::OK, document))
    }
    fn cursor_mac(
        &self,
        tenant: TenantId,
        binding: &Binding,
        public: Uuid,
    ) -> Result<[u8; 32], Failure> {
        let context = serde_json::to_vec(
            &json!({"tenant":tenant.as_uuid(),"binding":binding,"publicId":public}),
        )
        .map_err(|_| unavailable())?;
        self.files
            .core()
            .public_media_cursor_mac(&context)
            .map_err(Into::into)
    }
    fn cursor(&self, tenant: TenantId, binding: &Binding, public: Uuid) -> Result<String, Failure> {
        let mut bytes = public.as_bytes().to_vec();
        bytes.extend_from_slice(&self.cursor_mac(tenant, binding, public)?);
        Ok(URL_SAFE_NO_PAD.encode(bytes))
    }
    fn decode_cursor(
        &self,
        tenant: TenantId,
        binding: &Binding,
        value: &str,
    ) -> Result<Uuid, Failure> {
        if value.len() != 64 {
            return Err(absent());
        }
        let bytes = URL_SAFE_NO_PAD.decode(value).map_err(|_| absent())?;
        if bytes.len() != 48 || URL_SAFE_NO_PAD.encode(&bytes) != value {
            return Err(absent());
        }
        let public = Uuid::from_slice(&bytes[..16]).map_err(|_| absent())?;
        if !bool::from(
            self.cursor_mac(tenant, binding, public)?
                .ct_eq(&bytes[16..]),
        ) {
            return Err(absent());
        }
        Ok(public)
    }
    async fn content(&self, call: &RouteCall) -> Result<RouteAnswer, Failure> {
        if call.method() != Method::GET || call.query().is_some() {
            return Err(absent());
        }
        let tenant = tenant(call)?;
        let public = path_id(call, "/public-media/", "/content")?;
        let row = state::public(&self.files, tenant, public)
            .await?
            .ok_or_else(absent)?;
        let size = u64::try_from(row.derivative_size).map_err(|_| absent())?;
        if !self
            .decisions(call, &[public])
            .await?
            .records
            .iter()
            .any(|decision| decision.admits(&row))
        {
            return Err(absent());
        }
        let etag = row.derivative_etag.as_deref().ok_or_else(absent)?;
        let mime = row
            .derivative_type
            .clone()
            .filter(|mime| supported(mime))
            .ok_or_else(absent)?;
        let key = ObjectKey::public_derivative(tenant.as_uuid(), public);
        let stream =
            self.store()?
                .get_stream_version(&key, etag)
                .await
                .map_err(|error| match error {
                    StoreError::NotFound | StoreError::PreconditionFailed => absent(),
                    _ => unavailable(),
                })?;
        if stream.size != size {
            return Err(absent());
        }
        state::audit_read(
            &self.files,
            tenant,
            row.collection_id,
            Some(&row),
            audit_actor(call)?,
        )
        .await?;
        Ok(RouteAnswer::stream(StatusCode::OK, mime, size, stream.body))
    }
    async fn publication(&self, call: &RouteCall) -> Result<RouteAnswer, Failure> {
        if call.method() != Method::POST
            || call.rest() != "/public-media-publications"
            || call.query().is_some()
        {
            return Err(absent());
        }
        let tenant = tenant(call)?;
        let member = call
            .caller()
            .and_then(|caller| Uuid::parse_str(&caller.sub).ok())
            .ok_or(Failure::Forbidden)?;
        let input: PublicationInput = request(call, "public-media-publications", 16 * 1024)?;
        let attachment_id = crate::wire::stored(crate::wire::ATTACHMENT, &input.attachment_id)
            .ok_or(Failure::BadRequest)?;
        let mut tx = self.files.begin(tenant).await?;
        let attachment = crate::attachments::get(&mut tx, attachment_id)
            .await
            .map_err(FilesError::from)?
            .ok_or_else(absent)?;
        tx.commit().await.map_err(|_| unavailable())?;
        if attachment.collection != input.collection || attachment.record != input.record {
            return Err(absent());
        }
        let preview: PublicationPolicy = self
            .core(
                call,
                json!({"operation":"preparePublication","body":encoded(call)}),
            )
            .await?;
        let ids = state::reserve_member(&self.files, tenant, &preview.policy, &attachment, member)
            .await?;
        let receipt:state::MemberReceipt=match self.core(call,json!({"operation":"registerPublication","uploadId":ids.upload_id,"publicId":ids.public_id,"attachmentId":ids.attachment_id,"collection":input.collection,"record":input.record,"catalogKey":preview.catalog_key,"body":encoded(call)})).await {
            Ok(receipt)=>receipt, Err(error)=>{state::cancel(&self.files,tenant,ids.upload_id,audit_actor(call)?).await?;return Err(error)}
        };
        state::bind_member(&self.files, tenant, ids.upload_id, &receipt).await?;
        let row = self.intent(tenant, ids.upload_id).await?;
        let current = self.derive(call, tenant, &row, &preview.policy).await?;
        if current == "AWAITING_APPROVAL" {
            return Ok(upload_response(
                StatusCode::OK,
                ids.upload_id,
                "AWAITING_APPROVAL",
                None,
            ));
        }
        if receipt.state != "AUTHORIZED" {
            return Err(absent());
        }
        let row = state::committing(&self.files, tenant, ids.upload_id, false).await?;
        self.verify_stored_versions(tenant, &row).await?;
        state::publish(
            &self.files,
            tenant,
            row.upload_id,
            receipt.receipt_id,
            ids.public_id,
            row.media_record.as_deref().ok_or_else(absent)?,
            audit_actor(call)?,
        )
        .await?;
        Ok(upload_response(
            StatusCode::OK,
            row.upload_id,
            "PUBLISHED",
            Some(ids.public_id),
        ))
    }
    async fn reviews(&self, call: &RouteCall, ids: &[Uuid]) -> Result<Reviews, Failure> {
        self.core(call, json!({"operation":"reviewIntent","uploadIds":ids}))
            .await
    }
    fn review_mac(
        &self,
        call: &RouteCall,
        binding: &ReviewBinding,
        published: bool,
        upload: Uuid,
    ) -> Result<[u8; 32], Failure> {
        let context=serde_json::to_vec(&json!({"tenant":tenant(call)?.as_uuid(),"user":call.caller().map(|caller|caller.sub),"binding":binding,"published":published,"uploadId":upload})).map_err(|_|unavailable())?;
        self.files
            .core()
            .public_media_cursor_mac(&context)
            .map_err(Into::into)
    }
    async fn review_list(&self, call: &RouteCall) -> Result<RouteAnswer, Failure> {
        if call.method() != Method::GET || call.rest() != "/public-media-uploads" {
            return Err(absent());
        }
        let tenant = tenant(call)?;
        let binding = self.reviews(call, &[]).await?.binding.ok_or_else(absent)?;
        let pairs = call.query_pairs();
        let published = pairs
            .iter()
            .any(|(key, value)| key == "status" && value == "published");
        let mut after = if let Some((_, cursor)) = pairs.iter().find(|(key, _)| key == "cursor") {
            if cursor.len() != 64 {
                return Err(absent());
            }
            let bytes = URL_SAFE_NO_PAD.decode(cursor).map_err(|_| absent())?;
            if bytes.len() != 48 || URL_SAFE_NO_PAD.encode(&bytes) != *cursor {
                return Err(absent());
            }
            let upload = Uuid::from_slice(&bytes[..16]).map_err(|_| absent())?;
            if !bool::from(
                self.review_mac(call, &binding, published, upload)?
                    .ct_eq(&bytes[16..]),
            ) || !self
                .reviews(call, &[upload])
                .await?
                .records
                .iter()
                .any(|decision| decision.upload_id == upload && decision.allowed)
            {
                return Err(absent());
            }
            Some(upload)
        } else {
            None
        };
        let mut items = Vec::new();
        let mut next = None;
        for _ in 0..MAX_BATCHES {
            let candidates =
                state::review_batch(&self.files, tenant, binding.collection_id, after, published)
                    .await?;
            if candidates.is_empty() {
                break;
            }
            let count = candidates.len();
            let ids: Vec<_> = candidates.iter().map(|row| row.upload_id).collect();
            let review = self.reviews(call, &ids).await?;
            for row in candidates {
                after = Some(row.upload_id);
                let Some(decision) = review
                    .records
                    .iter()
                    .find(|decision| decision.upload_id == row.upload_id && decision.allowed)
                else {
                    continue;
                };
                if items.len() == PAGE {
                    let last = items
                        .last()
                        .and_then(|value: &Value| value["id"].as_str())
                        .and_then(|value| Uuid::parse_str(value).ok())
                        .ok_or_else(unavailable)?;
                    let mut bytes = last.as_bytes().to_vec();
                    bytes.extend_from_slice(&self.review_mac(call, &binding, published, last)?);
                    next = Some(URL_SAFE_NO_PAD.encode(bytes));
                    break;
                }
                let slug = call.tenant_slug().ok_or_else(absent)?;
                let mut attributes = json!({"status":row.state,"origin":row.origin,"caption":row.caption,"catalogRecord":decision.catalog_record,"catalogCollection":decision.catalog_collection,"createdAt":jiff::Timestamp::from_second(row.created_at).map_err(|_|unavailable())?.to_string(),"expiresAt":jiff::Timestamp::from_second(row.review_expiry).map_err(|_|unavailable())?.to_string(),"contentUrl":format!("/{slug}/modules/kn-files/public-media-uploads/{}/content",row.upload_id)});
                if published {
                    attributes["publicId"] = json!(row.public_id)
                }
                items.push(json!({"type":"public-media-uploads","id":row.upload_id,"attributes":attributes}));
            }
            if next.is_some() || count < PAGE {
                break;
            }
        }
        let mut document = json!({"data":items});
        if let Some(next) = next {
            document["meta"] = json!({"nextCursor":next})
        }
        state::audit_read(
            &self.files,
            tenant,
            binding.collection_id,
            None,
            audit_actor(call)?,
        )
        .await?;
        Ok(json_api(StatusCode::OK, document))
    }
    async fn review_content(&self, call: &RouteCall) -> Result<RouteAnswer, Failure> {
        if call.method() != Method::GET || call.query().is_some() {
            return Err(absent());
        }
        let tenant = tenant(call)?;
        let upload = path_id(call, "/public-media-uploads/", "/content")?;
        if !self
            .reviews(call, &[upload])
            .await?
            .records
            .iter()
            .any(|decision| decision.upload_id == upload && decision.allowed)
        {
            return Err(absent());
        }
        let row = self.intent(tenant, upload).await?;
        if !matches!(row.state.as_str(), "AWAITING_APPROVAL" | "PUBLISHED") {
            return Err(absent());
        }
        let etag = row.original_etag.as_deref().ok_or_else(absent)?;
        let size = u64::try_from(row.original_size).map_err(|_| absent())?;
        let key = ObjectKey::attachment(tenant.as_uuid(), row.attachment_id);
        let stream = self
            .store()?
            .get_stream_version(&key, etag)
            .await
            .map_err(store_problem)?;
        if stream.size != size || !supported(&row.original_type) {
            return Err(absent());
        }
        state::audit_read(
            &self.files,
            tenant,
            row.collection_id,
            Some(&row),
            audit_actor(call)?,
        )
        .await?;
        Ok(RouteAnswer::stream(
            StatusCode::OK,
            row.original_type,
            size,
            stream.body,
        ))
    }
    async fn approval(&self, call: &RouteCall) -> Result<RouteAnswer, Failure> {
        if call.method() != Method::POST || call.query().is_some() {
            return Err(absent());
        }
        let tenant = tenant(call)?;
        let upload = path_id(call, "/public-media-uploads/", "/approvals")?;
        let input: ApprovalInput = request(call, "public-media-approvals", 16 * 1024)?;
        if !matches!(input.decision.as_str(), "approve" | "reject") {
            return Err(Failure::BadRequest);
        }
        if !self
            .reviews(call, &[upload])
            .await?
            .records
            .iter()
            .any(|decision| decision.upload_id == upload && decision.allowed)
        {
            return Err(Failure::Forbidden);
        }
        let row = self.intent(tenant, upload).await?;
        let receipt = row.receipt_id.ok_or_else(absent)?;
        if input.decision == "reject" {
            let op = if row.origin == "guest" {
                "cancel"
            } else {
                "approvePublication"
            };
            let _:Value=self.core(call,json!({"operation":op,"uploadId":upload,"receiptId":receipt,"body":encoded(call)})).await?;
            state::reject(&self.files, tenant, upload, receipt, audit_actor(call)?).await?;
            return Ok(upload_response(StatusCode::OK, upload, "REJECTED", None));
        }
        if row.origin == "guest" {
            return self
                .commit_guest(call, tenant, upload, true, Some(encoded(call)))
                .await;
        }
        let row = state::committing(&self.files, tenant, upload, true).await?;
        self.verify_stored_versions(tenant, &row).await?;
        let approved:state::MemberReceipt=self.core(call,json!({"operation":"approvePublication","uploadId":upload,"receiptId":receipt,"body":encoded(call)})).await?;
        if approved.receipt_id != receipt
            || approved.public_id != row.public_id
            || approved.state != "AUTHORIZED"
        {
            return Err(absent());
        }
        state::publish(
            &self.files,
            tenant,
            upload,
            receipt,
            row.public_id,
            row.media_record.as_deref().ok_or_else(absent)?,
            audit_actor(call)?,
        )
        .await?;
        Ok(upload_response(
            StatusCode::OK,
            upload,
            "PUBLISHED",
            Some(row.public_id),
        ))
    }
    async fn revocation(&self, call: &RouteCall) -> Result<RouteAnswer, Failure> {
        if call.method() != Method::DELETE || call.query().is_some() {
            return Err(absent());
        }
        let tenant = tenant(call)?;
        let public = path_id(call, "/public-media-publications/", "")?;
        let row = state::public(&self.files, tenant, public)
            .await?
            .ok_or_else(absent)?;
        let receipt = row.receipt_id.ok_or_else(absent)?;
        let _: Value = self
            .core(
                call,
                json!({"operation":"revokePublication","publicId":public}),
            )
            .await?;
        state::revoke(&self.files, tenant, public, receipt, audit_actor(call)?).await?;
        Ok(RouteAnswer::empty(StatusCode::NO_CONTENT))
    }
}
