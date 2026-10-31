//! HTTP / SSO sessions in NATS JetStream KV.
//!
//! Today kelta-auth keeps HTTP sessions in Redis through Spring Session (indexed repository,
//! namespace `kelta:auth:session`, idle 30 min before sign-in and 8 h after, a per-user index for
//! the OIDC `SessionRegistry` and for "sign out everywhere"), plus the SSO session
//! `kelta:auth:sso:<uuid>` (8 h). This module is the replacement shape:
//!
//! * **Idle expiry.** Two ways, chosen by [`TtlMode`]:
//!   * [`TtlMode::BucketPerClass`] works on NATS 2.10: one bucket per idle class, `max_age` =
//!     the idle timeout, history 1. Every write is a new message, and `max_age` counts from the
//!     newest message of a key, so a *touch* (a re-put) slides the expiry. This is a real
//!     sliding idle timeout, but only one per bucket.
//!   * [`TtlMode::PerKey`] needs NATS >= 2.11 (`allow_msg_ttl`): one bucket, each write carries
//!     a `Nats-TTL` header. A 2.10 server ignores the header (see `ttl-probe`).
//! * **Session fixation.** Signing in creates a *new* key in the signed-in class and deletes the
//!   anonymous one, like Spring Security's `changeSessionId`.
//! * **Per-user index without an index.** A signed-in key is `u.<tenant>.<user>.<sid>`, so "all
//!   sessions of one user" is a subject-filtered watch (`u.<tenant>.<user>.*`), served by the
//!   server's subject index. No second key to keep in step.
//! * **Concurrent writers.** A touch is a compare-and-set on the revision the caller read
//!   ([`Error::Conflict`] on a lost race), not last-writer-wins.

use std::collections::BTreeMap;
use std::time::Duration;

use async_nats::HeaderMap;
use async_nats::jetstream::{self, kv};
use bytes::Bytes;
use futures::StreamExt as _;
use serde::{Deserialize, Serialize};

use crate::error::{Error, Result, nats, with_timeout};
use crate::now_ms;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TtlMode {
    BucketPerClass,
    PerKey,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionClass {
    Anonymous,
    SignedIn,
}

#[derive(Debug, Clone)]
pub struct SessionConfig {
    pub mode: TtlMode,
    pub anonymous_idle: Duration,
    pub signed_in_idle: Duration,
    pub replicas: usize,
    pub op_timeout: Duration,
    /// Bucket name prefix, so concurrent spike runs do not share buckets.
    pub prefix: String,
}

impl Default for SessionConfig {
    fn default() -> Self {
        Self {
            mode: TtlMode::BucketPerClass,
            anonymous_idle: Duration::from_secs(30 * 60),
            signed_in_idle: Duration::from_secs(8 * 3600),
            replicas: 1,
            op_timeout: Duration::from_secs(1),
            prefix: "kn_sess".into(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Session {
    pub tenant_id: Option<String>,
    pub user_id: Option<String>,
    pub created_ms: u64,
    pub touched_ms: u64,
    /// Opaque attributes (saved authorization request, MFA step, federation state...).
    pub attrs: BTreeMap<String, serde_json::Value>,
}

/// A session as read: its key (what the cookie names) and the revision to CAS against.
#[derive(Debug, Clone)]
pub struct Stored {
    pub key: String,
    pub revision: u64,
    pub session: Session,
}

pub struct SessionStore {
    cfg: SessionConfig,
    js: jetstream::Context,
    anon: kv::Store,
    signed: kv::Store,
    /// Bucket name of the per-key bucket (for raw TTL publishes).
    per_key_bucket: Option<String>,
}

fn class_of(key: &str) -> SessionClass {
    if key.starts_with("u.") {
        SessionClass::SignedIn
    } else {
        SessionClass::Anonymous
    }
}

impl SessionStore {
    pub async fn ensure(js: &jetstream::Context, cfg: SessionConfig) -> Result<Self> {
        let mk = |bucket: String, max_age: Duration, markers: Option<Duration>| kv::Config {
            bucket,
            history: 1,
            max_age,
            num_replicas: cfg.replicas,
            storage: jetstream::stream::StorageType::File,
            limit_markers: markers,
            ..Default::default()
        };
        match cfg.mode {
            TtlMode::BucketPerClass => {
                let anon = js
                    .create_or_update_key_value(mk(
                        format!("{}_anon", cfg.prefix),
                        cfg.anonymous_idle,
                        None,
                    ))
                    .await
                    .map_err(nats("create anon bucket"))?;
                let signed = js
                    .create_or_update_key_value(mk(
                        format!("{}_user", cfg.prefix),
                        cfg.signed_in_idle,
                        None,
                    ))
                    .await
                    .map_err(nats("create signed-in bucket"))?;
                Ok(Self {
                    js: js.clone(),
                    anon,
                    signed,
                    per_key_bucket: None,
                    cfg,
                })
            }
            TtlMode::PerKey => {
                // max_age stays as a backstop at the longest class; per-message TTLs do the work.
                let name = format!("{}_ttl", cfg.prefix);
                let store = js
                    .create_or_update_key_value(mk(
                        name.clone(),
                        cfg.signed_in_idle,
                        Some(Duration::from_secs(1)),
                    ))
                    .await
                    .map_err(nats("create per-key bucket"))?;
                Ok(Self {
                    js: js.clone(),
                    anon: store.clone(),
                    signed: store,
                    per_key_bucket: Some(name),
                    cfg,
                })
            }
        }
    }

    fn store(&self, class: SessionClass) -> &kv::Store {
        match class {
            SessionClass::Anonymous => &self.anon,
            SessionClass::SignedIn => &self.signed,
        }
    }

    fn idle(&self, class: SessionClass) -> Duration {
        match class {
            SessionClass::Anonymous => self.cfg.anonymous_idle,
            SessionClass::SignedIn => self.cfg.signed_in_idle,
        }
    }

    /// Writes `value` to `key`: create-only when `expected` is `Some(0)`, CAS when `Some(rev)`,
    /// blind when `None`. In per-key mode the write carries the class's idle TTL.
    async fn write(&self, key: &str, value: Bytes, expected: Option<u64>) -> Result<u64> {
        let class = class_of(key);
        let t = self.cfg.op_timeout;
        if let Some(bucket) = &self.per_key_bucket {
            let mut h = HeaderMap::new();
            h.insert(
                async_nats::header::NATS_MESSAGE_TTL,
                self.idle(class).as_secs().to_string().as_str(),
            );
            if let Some(rev) = expected {
                h.insert(
                    async_nats::header::NATS_EXPECTED_LAST_SUBJECT_SEQUENCE,
                    rev.to_string().as_str(),
                );
            }
            let subject = format!("$KV.{bucket}.{key}");
            let js = self.js.clone();
            return with_timeout("session write", t, async move {
                let ack = js
                    .publish_with_headers(subject, h, value)
                    .await
                    .map_err(nats("session publish"))?
                    .await
                    .map_err(|e| {
                        let msg = e.to_string();
                        if msg.contains("wrong last sequence") {
                            Error::Conflict {
                                key: key.to_owned(),
                            }
                        } else {
                            Error::Nats {
                                op: "session publish ack",
                                msg,
                            }
                        }
                    })?;
                Ok(ack.sequence)
            })
            .await;
        }
        let store = self.store(class);
        with_timeout("session write", t, async {
            match expected {
                None => store.put(key, value).await.map_err(nats("session put")),
                Some(0) => store.create(key, value).await.map_err(|e| match e.kind() {
                    kv::CreateErrorKind::AlreadyExists => Error::Conflict {
                        key: key.to_owned(),
                    },
                    _ => Error::Nats {
                        op: "session create",
                        msg: e.to_string(),
                    },
                }),
                Some(rev) => store
                    .update(key, value, rev)
                    .await
                    .map_err(|e| match e.kind() {
                        kv::UpdateErrorKind::WrongLastRevision => Error::Conflict {
                            key: key.to_owned(),
                        },
                        _ => Error::Nats {
                            op: "session update",
                            msg: e.to_string(),
                        },
                    }),
            }
        })
        .await
    }

    pub async fn create_anonymous(
        &self,
        attrs: BTreeMap<String, serde_json::Value>,
    ) -> Result<Stored> {
        let now = now_ms();
        let session = Session {
            tenant_id: None,
            user_id: None,
            created_ms: now,
            touched_ms: now,
            attrs,
        };
        let key = format!("a.{}", uuid::Uuid::new_v4().simple());
        let revision = self
            .write(&key, Bytes::from(serde_json::to_vec(&session)?), Some(0))
            .await?;
        Ok(Stored {
            key,
            revision,
            session,
        })
    }

    /// Creates a signed-in session for (tenant, user) and deletes `previous` (if any): a new
    /// key on sign-in, never the anonymous one promoted in place.
    pub async fn sign_in(
        &self,
        previous: Option<&Stored>,
        tenant: &str,
        user: &str,
    ) -> Result<Stored> {
        let now = now_ms();
        let mut attrs = previous
            .map(|p| p.session.attrs.clone())
            .unwrap_or_default();
        attrs.insert("authenticated".into(), serde_json::Value::Bool(true));
        let session = Session {
            tenant_id: Some(tenant.into()),
            user_id: Some(user.into()),
            created_ms: now,
            touched_ms: now,
            attrs,
        };
        let key = format!("u.{tenant}.{user}.{}", uuid::Uuid::new_v4().simple());
        let revision = self
            .write(&key, Bytes::from(serde_json::to_vec(&session)?), Some(0))
            .await?;
        if let Some(p) = previous {
            self.revoke(&p.key).await?;
        }
        Ok(Stored {
            key,
            revision,
            session,
        })
    }

    pub async fn read(&self, key: &str) -> Result<Option<Stored>> {
        let store = self.store(class_of(key));
        let entry = with_timeout("session read", self.cfg.op_timeout, async {
            store.entry(key).await.map_err(nats("session entry"))
        })
        .await?;
        match entry {
            Some(e) if e.operation == kv::Operation::Put => {
                let session: Session = serde_json::from_slice(&e.value)?;
                Ok(Some(Stored {
                    key: key.to_owned(),
                    revision: e.revision,
                    session,
                }))
            }
            _ => Ok(None),
        }
    }

    /// Slides the idle expiry (and saves attribute changes): CAS on the revision read.
    pub async fn touch(&self, stored: &Stored) -> Result<Stored> {
        let mut session = stored.session.clone();
        session.touched_ms = now_ms();
        let revision = self
            .write(
                &stored.key,
                Bytes::from(serde_json::to_vec(&session)?),
                Some(stored.revision),
            )
            .await?;
        Ok(Stored {
            key: stored.key.clone(),
            revision,
            session,
        })
    }

    pub async fn revoke(&self, key: &str) -> Result<()> {
        let store = self.store(class_of(key));
        with_timeout("session revoke", self.cfg.op_timeout, async {
            store.delete(key).await.map_err(nats("session delete"))
        })
        .await
    }

    /// Every live signed-in session key of one user (subject-filtered, server side).
    pub async fn sessions_of_user(&self, tenant: &str, user: &str) -> Result<Vec<String>> {
        let store = self.signed.clone();
        let filter = format!("{}u.{tenant}.{user}.*", store.prefix);
        with_timeout("sessions of user", self.cfg.op_timeout * 3, async move {
            // An ordered, headers-only consumer delivering the last message per matching subject.
            // Its creation reply says how many match, so an empty result costs one round trip.
            let consumer = store
                .stream
                .create_consumer(jetstream::consumer::pull::OrderedConfig {
                    filter_subject: filter,
                    deliver_policy: jetstream::consumer::DeliverPolicy::LastPerSubject,
                    headers_only: true,
                    ..Default::default()
                })
                .await
                .map_err(nats("session index consumer"))?;
            let mut pending = consumer.cached_info().num_pending;
            let mut keys = Vec::new();
            if pending == 0 {
                return Ok(keys);
            }
            let mut msgs = consumer
                .messages()
                .await
                .map_err(nats("session index messages"))?;
            while pending > 0 {
                let Some(m) = msgs.next().await else { break };
                let m = m.map_err(nats("session index message"))?;
                pending -= 1;
                let deleted = m
                    .headers
                    .as_ref()
                    .and_then(|h| h.get("KV-Operation"))
                    .is_some_and(|v| v.as_str() == "DEL" || v.as_str() == "PURGE");
                if !deleted && let Some(k) = m.subject.as_str().strip_prefix(store.prefix.as_str())
                {
                    keys.push(k.to_owned());
                }
            }
            Ok(keys)
        })
        .await
    }

    /// "Sign out everywhere" for one user; returns how many sessions were ended.
    pub async fn revoke_user(&self, tenant: &str, user: &str) -> Result<usize> {
        let keys = self.sessions_of_user(tenant, user).await?;
        for k in &keys {
            self.revoke(k).await?;
        }
        Ok(keys.len())
    }
}
