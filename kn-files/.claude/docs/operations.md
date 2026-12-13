# kn-files operations

The operator's view of kn-files (kn-dev spec [p6/04](../../../specs/p6/04-files-attachments.md)).
Every value below is a platform setting (`kn config set` or the setup UI), applied from
`ConfigChanged` without a restart.

## The store (C3)

kn-files needs one S3-compatible bucket. Until every one of these is set, the store answers
its self-test and is on another site than the platform, every route that needs the store is
`424 FILES_STORE_UNAVAILABLE` and readiness logs the reason code.

| Setting | Default | What |
|---|---|---|
| `files.store.endpoint` | — | The URL kn-files calls (in-cluster). Set it last: the self-test runs once the store is complete. |
| `files.store.public-endpoint` | the endpoint | The URL links are signed for, reached by browsers and modules. Its registrable domain must differ from every platform origin (`platform.public-base-url`, `platform.ui-base-url`), else `FILES_STORE_SAME_SITE`. |
| `files.store.bucket` | — | The bucket. |
| `files.store.region` | `us-east-1` | The SigV4 region. |
| `files.store.path-style` | `true` | Path-style URLs; `false` for virtual-host buckets. |
| `files.store.credential` | — | The platform credential (type `kn-files-s3-access-key`) that holds the access key. A change of the credential itself rebuilds the store (`platform-credentials` `ConfigChanged`). |
| `files.store.connect-timeout-ms`, `files.store.request-timeout-ms` | 2000, 5000 | Every store call's deadlines. |

The store settings are guard settings: only a platform admin writes them.

**Key policy.** The key needs exactly `s3:PutObject`, `s3:GetObject` and `s3:DeleteObject` on
`<bucket>/t/*`, and `s3:ListBucket` on the bucket with the condition `s3:prefix` `t/*` (without
it a missing key answers `403`, which kn-files treats as an error, never as missing). No
bucket-admin right.

**Self-test.** On every rebuild kn-files writes a probe under `t/_probe/`, checks the store refuses
a body whose `x-amz-checksum-sha256` is not the signed one, refuses a second `PUT` under
`If-None-Match: *`, returns the stored checksum on `HEAD`, and answers `404` for a missing key. A
store that fails one is `FILES_STORE_UNSAFE`: not used.

**CORS.** Browsers `PUT` uploads to the store directly; a reader of the attachments view
downloads through kn-files' `content` route instead (below), so a browser `GET`s the store only
for a presigned link another caller handed out. Allow the platform's app origins, the
methods `GET`, `PUT` and `HEAD`, the request headers `Content-Type`, `Content-Length`,
`x-amz-checksum-sha256` and `If-None-Match`, and expose `ETag`. A store without per-bucket CORS
(MinIO) sets it server-wide. Add the store's public origin to `edge.connect-origins` so the shell's
CSP lets the browser reach it.

**Downloads (kn-dev spec p4/16 C9).** `GET /modules/kn-files/attachments/{id}/content` checks the
caller may read the parent (core's record-access check, `404` otherwise), then streams the stored
object through kn-files and the edge without buffering it: `Content-Length` is the row's size,
`Content-Type` `application/octet-stream`, `Content-Disposition: attachment` with the cleaned
name. The store's `GET` has `files.store.connect-timeout-ms` and, per chunk,
`files.store.request-timeout-ms` as its read timeout, never a total deadline, so a large file is
not cut off; the module route's own `timeoutMs` bounds the time to the first byte. An object
whose size differs from its row's is `424 FILES_STORE_UNAVAILABLE`. Each download is audited as
`files.attachment.download-link-issued`.

## Limits (C4)

| Setting | Default | Scopes |
|---|---|---|
| `files.max-upload-bytes` | 25 MiB | platform, tier, tenant |
| `files.max-upload-bytes-ceiling` | 100 MiB | platform: caps the tenant value |
| `files.max-attachments-per-record` | 100 | platform, tier, tenant |
| `files.max-tenant-bytes` | 10 GiB | platform, tier, tenant; a tenant admin cannot raise it |
| `files.allowed-types` | images, PDF, text, CSV, archives, office and ODF documents, mp4, mpeg, mail (`message/rfc822`: kn-support's raw copies and forwarded mail, spec p6/05 C14; sniffed as mail only when declared so and its first line is a header field) | platform, tier, tenant; HTML, SVG, scripts and `*/*` are never allowed |
| `files.upload-url-ttl-seconds`, `files.download-url-ttl-seconds` | 300, 60 | platform |
| `files.core.check-timeout-ms` | 2000 | platform: the record-access check's deadline |

## What a `424` means

- `FILES_STORE_UNAVAILABLE`: the store is unconfigured, on the platform's site, failed its
  self-test, its credential could not be read, or a call to it failed or timed out. The log line
  `kn-files' store is not usable` names the code.
- `FILES_ACCESS_UNAVAILABLE`: core's record-access check failed or timed out. Nothing was allowed.

## Cleanup

- **Record deletes (C11).** The durable consumer `kn-files-record-deletes` on `KELTA_RECORDS`
  (created by `kn migrate` / `kn-files migrate`, step `provision-files-consumer`) moves a deleted
  record's attachments to `DELETING`. It filters `kelta.record.changed.>` and
  `kelta.record.erased.>`: an offboarding's erasure (kn-dev spec p9/12 R47, `records.erased`, up to
  500 ids of one collection) moves each named record's attachments to `DELETING` the same way.
  `kelta.record.purged.>` is not taken: a purged record's attachments are held for the export
  until the erasure. A migrate after an upgrade updates the existing durable's filters in place
  (`nats consumer info KELTA_RECORDS kn-files-record-deletes` shows both). After 10 deliveries a message is dropped with a warning;
  the sweep's parent check finds what it missed.
- **The sweep (C12).** The job `kn-files.sweep` runs every 15 minutes per tenant. It checks up to
  500 parents (gone record or collection: `parent-gone`), expires `PENDING` rows older than the
  upload TTL + 15 minutes, finishes `DELETING` rows whose upload link has expired (object, then
  row), and compares up to 100 stored objects' `ETag`s (`mismatch`). One run stops within 240 s
  and 5 s before its assertion expires; what it did not reach waits for the next run.
