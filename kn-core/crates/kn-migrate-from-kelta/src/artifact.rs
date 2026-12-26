//! Synthetic-only authenticated migration diagnostic artifacts. The partial row projection and
//! UUIDv7 identity map are usable in the synthetic target test adapter. This partial artifact
//! cannot be used as a real migration manifest until the complete mappers and gates exist.

mod envelope;

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use kn_config::Secret;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use uuid::Uuid;
use zeroize::Zeroizing;

use crate::connection::{protected_file, target};
use crate::report::{ArtifactEvidence, Blocker, SourceEvidence};
use envelope::{Reader, Writer};

const MAX_ROWS: u64 = 10_000;
const KIND: &str = "synthetic-partial-v4";
pub(crate) const PUBLIC_DATASETS: &[&str] = &[
    "tenant",
    "profile",
    "profile_system_permission",
    "profile_object_permission",
    "profile_field_permission",
    "profile_custom_rules",
    "group_membership",
    "user_group",
    "record_share",
    "delegated_admin_scope",
    "platform_user",
    "collection",
    "field",
    "user_credential",
    "password_history",
    "user_api_token",
    "password_policy",
];

#[derive(Deserialize)]
struct SourceUserProfile<'a> {
    profile_id: Option<&'a str>,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Header {
    kind: String,
    run_id: Uuid,
    source_tag: String,
    source_commit: String,
    source_history_digest: String,
    source_schema_digest: String,
    snapshot: String,
    snapshot_time: String,
    target_platform_commit: String,
    target_distribution_sha256: String,
    tenant_slug: String,
    tenant_id: String,
    expected_counts: BTreeMap<String, u64>,
    physical_collections: BTreeMap<String, String>,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Record {
    pub(crate) dataset: String,
    pub(crate) legacy_id: String,
    pub(crate) target_id: Uuid,
    // PostgreSQL's native JSON text is encrypted as a string. Do not parse/re-encode numeric
    // data on export. A future mapper will use type tags and canonical normalized projection.
    pub(crate) row_json: String,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct FinalManifest {
    row_count: u64,
    dataset_counts: BTreeMap<String, u64>,
    payload_sha256: String,
    dataset_sha256: BTreeMap<String, String>,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", tag = "type", content = "data")]
enum Frame {
    Header(Box<Header>),
    Record(Record),
    End(FinalManifest),
}

fn key(path: &Path) -> Result<Secret<[u8; 32]>, Blocker> {
    let code = "ARTIFACT_KEY_INVALID";
    let bytes = protected_file(path, code)?;
    let array: [u8; 32] = bytes.expose().as_slice().try_into().map_err(|_| Blocker::new(code))?;
    if array == [0; 32] {
        return Err(Blocker::new(code));
    }
    Ok(Secret::new(array))
}

fn hash_hex(digest: Sha256) -> String {
    digest.finalize().iter().map(|byte| format!("{byte:02x}")).collect()
}

fn pending(digest: &mut Sha256, encoded: &[u8]) {
    digest.update((encoded.len() as u64).to_be_bytes());
    digest.update(encoded);
}

/// Private run identity map. Legacy identity is qualified by logical resource so equal source
/// IDs in different resources remain distinct. It is persisted inside the immutable encrypted
/// artifact. A future importer will persist the same mapping in transactional stage receipts.
struct Accounting {
    counts: BTreeMap<String, u64>,
    identities: BTreeSet<(String, String)>,
    target_ids: BTreeSet<Uuid>,
    digest: Sha256,
    dataset_digests: BTreeMap<String, Sha256>,
    rows: u64,
}

impl Accounting {
    fn new(expected: &BTreeMap<String, u64>) -> Self {
        Self {
            counts: expected.keys().map(|name| (name.clone(), 0)).collect(),
            identities: BTreeSet::new(),
            target_ids: BTreeSet::new(),
            digest: Sha256::new(),
            dataset_digests: expected
                .keys()
                .map(|name| {
                    let mut digest = Sha256::new();
                    pending(&mut digest, name.as_bytes());
                    (name.clone(), digest)
                })
                .collect(),
            rows: 0,
        }
    }

    fn add(&mut self, record: &Record, encoded: &[u8], code: &'static str) -> Result<(), Blocker> {
        let Some(count) = self.counts.get_mut(&record.dataset) else {
            return Err(Blocker::new(code));
        };
        if self.rows >= MAX_ROWS
            || record.legacy_id.is_empty()
            || record.target_id.get_version_num() != 7
            || !self
                .identities
                .insert((record.dataset.clone(), record.legacy_id.clone()))
            || !self.target_ids.insert(record.target_id)
        {
            return Err(Blocker::new(code));
        }
        *count += 1;
        self.rows += 1;
        pending(&mut self.digest, encoded);
        let dataset = self
            .dataset_digests
            .get_mut(&record.dataset)
            .ok_or_else(|| Blocker::new(code))?;
        pending(dataset, encoded);
        Ok(())
    }

    fn finish(self) -> FinalManifest {
        FinalManifest {
            row_count: self.rows,
            dataset_counts: self.counts,
            payload_sha256: hash_hex(self.digest),
            dataset_sha256: self
                .dataset_digests
                .into_iter()
                .map(|(name, digest)| (name, hash_hex(digest)))
                .collect(),
        }
    }
}

pub(crate) struct Snapshot {
    pub(crate) marker: String,
    pub(crate) time: String,
}

fn source_schema_digest() -> String {
    let mut digest = Sha256::new();
    digest.update(include_bytes!("../contracts/source-schema-v227.json"));
    hash_hex(digest)
}

pub(crate) struct ArtifactDatasets {
    pub(crate) counts: BTreeMap<String, u64>,
    /// Authenticated dataset label -> source collection ID correspondence from the same snapshot.
    pub(crate) physical_collections: BTreeMap<String, String>,
}

pub(crate) struct Export {
    header: Secret<Header>,
    writer: Writer,
    accounting: Accounting,
}

impl Export {
    pub(crate) fn start(
        path: &Path,
        key_path: &Path,
        source: &SourceEvidence,
        tenant_slug: &str,
        tenant_id: &str,
        snapshot: Snapshot,
        datasets: ArtifactDatasets,
    ) -> Result<Self, Blocker> {
        let ArtifactDatasets {
            counts: expected_counts,
            physical_collections,
        } = datasets;
        let code = "ARTIFACT_EXPORT_FAILED";
        if expected_counts
            .values()
            .try_fold(0_u64, |sum, count| sum.checked_add(*count))
            .is_none_or(|count| count > MAX_ROWS)
        {
            return Err(Blocker::new("SYNTHETIC_ARTIFACT_LIMIT"));
        }
        let key = key(key_path)?;
        let target = target::Release::load()?;
        let run_id = Uuid::now_v7();
        let header = Header {
            kind: KIND.to_owned(),
            run_id,
            source_tag: source.tag.clone(),
            source_commit: source.commit.clone(),
            source_history_digest: source.history_digest.clone(),
            source_schema_digest: source_schema_digest(),
            snapshot: snapshot.marker,
            snapshot_time: snapshot.time,
            target_platform_commit: target.platform_commit,
            target_distribution_sha256: target.distribution_sha256,
            tenant_slug: tenant_slug.to_owned(),
            tenant_id: tenant_id.to_owned(),
            expected_counts,
            physical_collections,
        };
        let accounting = Accounting::new(&header.expected_counts);
        let mut writer = Writer::create(path, &key, run_id)?;
        let frame = Frame::Header(Box::new(header));
        let encoded = secret_json(&frame, code)?;
        let Frame::Header(header) = frame else {
            return Err(Blocker::new(code));
        };
        writer.frame(encoded)?;
        Ok(Self {
            header: Secret::new(*header),
            writer,
            accounting,
        })
    }

    pub(crate) fn record(
        &mut self,
        dataset: &str,
        legacy_id: Secret<String>,
        row_json: Secret<String>,
    ) -> Result<(), Blocker> {
        let code = "ARTIFACT_EXPORT_FAILED";
        let frame = Secret::new(Frame::Record(Record {
            dataset: dataset.to_owned(),
            legacy_id: legacy_id.expose().clone(),
            target_id: Uuid::now_v7(),
            row_json: row_json.expose().clone(),
        }));
        let encoded = secret_json(frame.expose(), code)?;
        let Frame::Record(record) = frame.expose() else {
            return Err(Blocker::new(code));
        };
        self.accounting.add(record, encoded.as_ref(), code)?;
        self.writer.frame(encoded)
    }

    pub(crate) fn finish(mut self) -> Result<ArtifactEvidence, Blocker> {
        let code = "ARTIFACT_EXPORT_FAILED";
        let manifest = self.accounting.finish();
        if manifest.dataset_counts != self.header.expose().expected_counts {
            return Err(Blocker::new(code));
        }
        let evidence = ArtifactEvidence {
            run_id: self.header.expose().run_id,
            row_count: manifest.row_count,
            dataset_count: manifest.dataset_counts.len(),
            integrity_verified: false,
        };
        self.writer.frame(secret_json(&Frame::End(manifest), code)?)?;
        self.writer.finish()?;
        Ok(evidence)
    }
}

fn secret_json(frame: &Frame, code: &'static str) -> Result<Zeroizing<Vec<u8>>, Blocker> {
    serde_json::to_vec(frame)
        .map(Zeroizing::new)
        .map_err(|_| Blocker::new(code))
}

/// Independent verification opens the file from scratch, checks AEAD-authenticated frame order,
/// the expected source and target commitments, and recomputes identity-map uniqueness, counts,
/// and the payload digest. This verifies artifact integrity, never target DB reconciliation.
pub(crate) fn verify(
    path: &Path,
    key_path: &Path,
    release: &crate::source::Release,
    source_tag: &str,
    tenant_slug: &str,
) -> Result<(ArtifactEvidence, Result<crate::identity_mapper::Evidence, Blocker>), Blocker> {
    let mut identity = crate::identity_mapper::Projection::default();
    let verified = verify_with(path, key_path, release, source_tag, tenant_slug, |record| {
        identity.accept(record)
    })?;
    let projection = identity.finish(&verified.snapshot_time).map(|plan| plan.evidence());
    Ok((verified.evidence, projection))
}

pub(crate) struct VerifiedArtifact {
    pub(crate) evidence: ArtifactEvidence,
    pub(crate) snapshot_time: String,
    #[cfg(feature = "synthetic-target")]
    pub(crate) commitment: [u8; 32],
    #[cfg(feature = "synthetic-target")]
    pub(crate) source_commit: String,
    #[cfg(feature = "synthetic-target")]
    pub(crate) physical_collections: BTreeMap<String, String>,
}

pub(crate) fn verify_with(
    path: &Path,
    key_path: &Path,
    release: &crate::source::Release,
    source_tag: &str,
    tenant_slug: &str,
    mut on_record: impl FnMut(&Record) -> Result<(), Blocker>,
) -> Result<VerifiedArtifact, Blocker> {
    let code = "ARTIFACT_INTEGRITY_FAILED";
    let key = key(key_path)?;
    let expected_target = target::Release::load()?;
    let mut reader = Reader::open(path, &key)?;
    let Some(encoded) = reader.frame()? else {
        return Err(Blocker::new(code));
    };
    #[cfg(feature = "synthetic-target")]
    let mut commitment = {
        let mut digest = Sha256::new();
        pending(&mut digest, encoded.as_ref());
        digest
    };
    let header: Frame = serde_json::from_slice(encoded.as_ref()).map_err(|_| Blocker::new(code))?;
    let Frame::Header(header) = header else {
        return Err(Blocker::new(code));
    };
    let header = Secret::new(header);
    let h = header.expose();
    if h.kind != KIND
        || h.run_id != reader.run_id()
        || h.run_id.get_version_num() != 7
        || h.source_tag != source_tag
        || h.tenant_slug != tenant_slug
        || h.tenant_id.is_empty()
        || h.snapshot.is_empty()
        || h.snapshot_time.is_empty()
        || h.source_schema_digest != source_schema_digest()
        || h.target_platform_commit != expected_target.platform_commit
        || h.target_distribution_sha256 != expected_target.distribution_sha256
        || h.expected_counts
            .values()
            .try_fold(0_u64, |sum, count| sum.checked_add(*count))
            .is_none_or(|count| count > MAX_ROWS)
        || h.source_history_digest.len() != 64
        || !h.source_history_digest.bytes().all(|b| b.is_ascii_hexdigit())
        || !release.accepts_evidence(&h.source_tag, &h.source_commit, &h.source_history_digest)
        || h.expected_counts.get("public.tenant") != Some(&1)
        || h.expected_counts
            .get("public.password_policy")
            .is_none_or(|count| *count > 1)
        || PUBLIC_DATASETS
            .iter()
            .any(|table| !h.expected_counts.contains_key(&format!("public.{table}")))
    {
        return Err(Blocker::new(code));
    }
    let physical_count = h
        .expected_counts
        .len()
        .checked_sub(PUBLIC_DATASETS.len())
        .ok_or_else(|| Blocker::new(code))?;
    let physical_ids: BTreeSet<_> = h.physical_collections.values().collect();
    if h.physical_collections.len() != physical_count
        || physical_ids.len() != physical_count
        || physical_ids.iter().any(|id| id.is_empty())
        || (1..=physical_count).any(|ordinal| {
            !h.expected_counts
                .contains_key(&format!("physical.collection-{ordinal}"))
                || !h
                    .physical_collections
                    .contains_key(&format!("physical.collection-{ordinal}"))
        })
    {
        return Err(Blocker::new(code));
    }
    let mut accounting = Accounting::new(&h.expected_counts);
    let mut users = BTreeSet::new();
    let mut profiles = BTreeSet::new();
    let mut collections = BTreeSet::new();
    loop {
        let Some(encoded) = reader.frame()? else {
            return Err(Blocker::new(code));
        };
        let frame = Secret::new(serde_json::from_slice::<Frame>(encoded.as_ref()).map_err(|_| Blocker::new(code))?);
        match frame.expose() {
            Frame::Header(_) => return Err(Blocker::new(code)),
            Frame::Record(record) => {
                let row = Secret::new(
                    serde_json::from_str::<serde_json::Value>(&record.row_json).map_err(|_| Blocker::new(code))?,
                );
                if row.expose().get("id").and_then(serde_json::Value::as_str) != Some(record.legacy_id.as_str()) {
                    return Err(Blocker::new(code));
                }
                if let Some(row_tenant) = row.expose().get("tenant_id").and_then(serde_json::Value::as_str)
                    && row_tenant != h.tenant_id
                {
                    return Err(Blocker::new(code));
                }
                if record.dataset == "public.tenant" && record.legacy_id != h.tenant_id {
                    return Err(Blocker::new(code));
                }
                let row = row.expose();
                match record.dataset.as_str() {
                    "public.tenant" | "public.password_policy" => {}
                    "public.profile" => {
                        profiles.insert(record.legacy_id.clone());
                    }
                    "public.profile_system_permission"
                    | "public.profile_object_permission"
                    | "public.profile_field_permission"
                    | "public.profile_custom_rules" => {
                        #[derive(Deserialize)]
                        struct SourceGrant {
                            profile_id: String,
                        }
                        let grant: SourceGrant =
                            serde_json::from_str(&record.row_json).map_err(|_| Blocker::new(code))?;
                        if !profiles.contains(&grant.profile_id) {
                            return Err(Blocker::new(code));
                        }
                    }
                    "public.group_membership"
                    | "public.user_group"
                    | "public.record_share"
                    | "public.delegated_admin_scope" => {}
                    "public.platform_user" => {
                        // This is a legacy SQL row, never an authorization claim. Decode its
                        // optional foreign key through the source-row type and refuse malformed values.
                        let user = SourceUserProfile::deserialize(row).map_err(|_| Blocker::new(code))?;
                        if let Some(profile) = user.profile_id
                            && !profiles.contains(profile)
                        {
                            return Err(Blocker::new(code));
                        }
                        users.insert(record.legacy_id.clone());
                    }
                    "public.collection" => {
                        collections.insert(record.legacy_id.clone());
                    }
                    "public.field" => {
                        if row
                            .get("collection_id")
                            .and_then(serde_json::Value::as_str)
                            .is_none_or(|id| !collections.contains(id))
                        {
                            return Err(Blocker::new(code));
                        }
                    }
                    "public.user_credential" | "public.password_history" | "public.user_api_token" => {
                        if row
                            .get("user_id")
                            .and_then(serde_json::Value::as_str)
                            .is_none_or(|id| !users.contains(id))
                        {
                            return Err(Blocker::new(code));
                        }
                    }
                    dataset
                        if dataset
                            .strip_prefix("physical.collection-")
                            .is_some_and(|n| n.parse::<usize>().is_ok_and(|n| n > 0)) => {}
                    _ => return Err(Blocker::new(code)),
                }
                if matches!(
                    record.dataset.as_str(),
                    "public.profile"
                        | "public.platform_user"
                        | "public.collection"
                        | "public.field"
                        | "public.user_api_token"
                        | "public.profile_system_permission"
                        | "public.profile_object_permission"
                        | "public.profile_field_permission"
                        | "public.profile_custom_rules"
                        | "public.group_membership"
                        | "public.user_group"
                        | "public.record_share"
                        | "public.delegated_admin_scope"
                        | "public.password_policy"
                ) && row.get("tenant_id").and_then(serde_json::Value::as_str) != Some(h.tenant_id.as_str())
                {
                    return Err(Blocker::new(code));
                }
                accounting.add(record, encoded.as_ref(), code)?;
                on_record(record)?;
            }
            Frame::End(recorded) => {
                let independently_computed = accounting.finish();
                if independently_computed.row_count != recorded.row_count
                    || independently_computed.dataset_counts != recorded.dataset_counts
                    || independently_computed.dataset_counts != h.expected_counts
                    || independently_computed.payload_sha256 != recorded.payload_sha256
                    || independently_computed.dataset_sha256 != recorded.dataset_sha256
                    || !h.physical_collections.values().all(|id| collections.contains(id))
                    || reader.frame()?.is_some()
                {
                    return Err(Blocker::new(code));
                }
                return Ok(VerifiedArtifact {
                    evidence: ArtifactEvidence {
                        run_id: h.run_id,
                        row_count: recorded.row_count,
                        dataset_count: recorded.dataset_counts.len(),
                        integrity_verified: true,
                    },
                    snapshot_time: h.snapshot_time.clone(),
                    #[cfg(feature = "synthetic-target")]
                    commitment: {
                        pending(&mut commitment, encoded.as_ref());
                        commitment.finalize().into()
                    },
                    #[cfg(feature = "synthetic-target")]
                    source_commit: h.source_commit.clone(),
                    #[cfg(feature = "synthetic-target")]
                    physical_collections: h.physical_collections.clone(),
                });
            }
        }
    }
}
