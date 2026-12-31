# P6.04 — kn-files: attachments (security)

> **Amended by [p4/16](../p4/16-retire-module-code-ui.md) C9** (C15): attachments is a view.
>
> **Status:** ✅ Built 2026-11-22: kelta-io/kn-dev#739, merged after Craig's review (security); §10 lists what it changed in this spec. Drafted 2026-11-19. Craig approved the Phase 6 slice list on 2026-11-19 and decided
> its Q1 the same day: the tenants due to move use support mailboxes, so support (05–07) is built,
> and it needs this slice first (`README.md` → Slices). **Security slice**: the reviewer bot
> reviewed this spec on kelta-io/kn-dev#697, and §9 answers each finding. Its code PRs add
> `kn-files/` (listed whole: the presign, the store credential and the access checks), a kn-core
> internal route (the record-access check, C6, under the listed
> `kn-core/crates/kn-core/src/internal/`), `CallContext::assertion()` in kn-sdk-rust's listed
> `kn-module` (C6) and a kn-edge placeholder (kn-edge is listed whole). They wait for Craig's review (CLAUDE.md rule 10). §7 →
> Security paths holds the new `.github/security-paths.yaml` entries, added by the PR that adds the
> files.
> **Repos:** kn-files (new), kn-core, kn-protocol, kn-edge, kn-sdk-rust (`kn-module`, C6),
> kn-dev (`kn/`, compose, `acceptance/`) (monorepo directories) · **Extractor session:** p6/04
> extraction, 2026-11-19 · **Implementer session:** a later session, not this one.
> **Reference:** `kelta-io/kelta` at `2fe937b2c8a1649e5d80c64e7c352473b20c64f9` (checkout
> `~/GitHub/emf`). Trust the code at that SHA over any doc. It shows what users need done, not how
> Kelta Next does it.

Reference prefixes: W = `kelta-worker/src/main/java/io/kelta/worker`, M =
`kelta-worker/src/main/resources/db/migration`, UI = `kelta-ui/app/src`. Short names: `AUC` =
`W/controller/AttachmentUploadController.java`, `FC` = `W/controller/FileController.java`, `ACH`
= `W/listener/AttachmentCleanupHook.java`, `AUE` = `W/advice/AttachmentUrlEnricher.java`, `ACT` =
`W/service/mailbox/AttachmentContentType.java`, `MIS` =
`W/service/mailbox/inbound/MailboxIngestService.java`, `MC` = `W/controller/MailboxController.java`,
`S3C` = `W/config/S3ConfigProperties.java`.

## 1. Scope

Inventory row: `files.attachments`. The other `files.*` rows (`files.notes`,
`files.file-serving`, `files.image-transforms`, `files.media-fields`) stay `later` (`README.md` →
Not in Phase 6); this slice keeps their seam (§4).

People and modules attach files to records. A user who may edit a record uploads a file to it; a
user who may read the record lists its files and downloads them; deleting the record deletes its
files. The bytes never pass through the platform's services: the client uploads straight to an
S3-compatible store with a short-lived presigned `PUT`, and downloads with a short-lived presigned
`GET`. Each tenant sets its own size limit and type allow-list.

**Support is the first consumer.** Slice 05's kn-support parses inbound mail and stores each MIME
attachment on its message record through this slice's port (C9). Slice 06's console shows them with
this slice's component (C15). No tenant due to move has record attachments today, so the record
attachment UI is the same component, placed by an admin where wanted; nothing seeds it.

The slice adds:

- **kn-files**, a new directory `kn-files/` of kn-dev: a v2 **platform** module on `kn-module`,
  `runtime: native`, a distribution module composed by `kn serve` (as kn-observability, spec
  p5/17 C9, C28), with its own Postgres schema `files` (as kn-notify's `notify`);
- the store port inside kn-files: `ObjectStore` (presign `PUT` and `GET`, `HEAD`, a ranged `GET`,
  `DELETE`), one S3 adapter (SigV4), MinIO in the test stacks (C3);
- kn-files' module routes `/{slug}/modules/kn-files/attachments/**` (C7) and its port
  `kn-files.attachments` v1 (C9);
- kn-core's **record-access check** for native platform modules (C6): the one way kn-files asks
  core whether a caller may read or edit a record. Core decides; kn-files never filters on its own
  (README design call 4);
- cleanup on record delete: kn-files consumes `KELTA_RECORDS` deletes itself, as native modules
  consume their streams (spec p4/05 C5), with a per-tenant sweep as the backstop (C11, C12);
- settings: the store (platform), the size limit and type allow-list (tenant), the tenant's byte
  budget (protected) (C4);
- the shell component `kn-files.attachments` (C15) and kn-edge's `{connectOrigins}` placeholder
  for the shell's `connect-src` (C16);
- MinIO, pinned by digest, in a new Phase 6 test overlay (C17).

Black-box cases: `acceptance/platform-modules/tests/files.spec.ts` with
`support/files.ts`, `forSlice('p6/04')`: drafts that typecheck and list. Routes, attribute names
and error codes are this spec's; the implementer may correct a case in the slice's PR with the spec.
They join the Phase 6 gate through slice 11.

### Production usage (read 2026-11-19, aggregates only)

Read-only aggregates from the reference's production database, in one `BEGIN READ ONLY`
transaction: counts only, no tenant identifiers.

| Table | Rows | Tenants | Detail |
|---|---:|---:|---|
| `mailbox_attachment` | 21 | 1 | 1 mailbox, 1 attachment per message at most. All 21 are `application/zip` DMARC aggregate reports (sniffed and declared), 0.8 KiB each, 17 KB in all. First 2026-09-02, last 2026-09-11: 0 in the last 30 days, 21 in the last 90. `scan_status` `UNKNOWN` on all 21: nothing ever scanned. |
| `mailbox_message` | 45 | — | 21 in the last 30 days; 44 carry a stored raw MIME copy. |
| `file_attachment` | 22 | 2 | Neither tenant is due to move. 3 collections; 8.3 MB in all, largest 6.5 MB; 17 `image/jpeg`, 3 `application/pdf`, 1 `image/png`, 1 `video/quicktime`. 2 rows were never finalized (the upload never arrived). Last 2026-07-13. |
| `POST /api/attachments/upload-url` | 0 requests in 30 days (inventory `usage`) | | |

So the slice is sized for support mail: small files, few per message, a handful a day. The
record path is the same mechanism and costs nothing extra.

### Terms

| Term | Meaning |
|---|---|
| attachment | One file on one record: a row of `files.attachment` (C5) and at most one object in the store. |
| parent | The record an attachment belongs to: a collection name and a record id. Collection names are immutable (spec p1/03), so the pair never moves. |
| caller | Who acts: a user (a route call's `caller.sub`) or a tenant module install's service principal (a port call's `caller`). |
| store | The S3-compatible object store behind kn-files' `ObjectStore` port. One bucket for the platform. |
| object key | `t/<tenantId>/a/<attachmentId>`. Built by kn-files from ids only; never from a name or any client input. |
| upload link, download link | A presigned `PUT` or `GET` URL of one object, valid for a setting's seconds. A bearer capability: never logged, never stored, answered with `Cache-Control: no-store`. |
| sniffed type | The type kn-files reads from the object's first 8 KiB (C10). The only type kn-files serves or checks after upload. |
| effective limit | `min(files.max-upload-bytes, files.max-upload-bytes-ceiling)` (C4). |

### The attachment

Rows of kn-files' table `files.attachment` (tenant-scoped, `tenant_id` with RLS, read and written
only in a `TenantTx`, rule 4). Served as JSON:API resources of type `attachments`.

| Attribute | Type | Rule |
|---|---|---|
| `collection` | string | Required at create. The parent's collection name. Immutable. |
| `record` | string | Required at create. The parent's record id. Immutable. |
| `name` | string | Required. 1–255 characters after cleaning: Unicode NFC, any path before the last `/` or `\` removed, control characters and bidi overrides (U+202A–U+202E, U+2066–U+2069) removed. Kept as cleaned; never part of the object key. |
| `size` | integer | Required. 1 to the effective limit. The exact byte count the upload link is signed for. |
| `declaredType` | string | Required. `type/subtype`, lowercased, parameters dropped. The client's claim: checked at create, shown, never served (C10). |
| `sha256` | string | Required. Lowercase hex SHA-256 of the bytes. The upload link is signed for it (C8). |
| `contentType` | string or null | Set at completion from the sniffed type (C10); `null` while `PENDING`. |
| `status` | enum | `PENDING`, `STORED`, `DELETING` (→ Lifecycle). |
| `createdBy` | object | `{type: user \| module, id}`: the caller at create. |
| `createdAt`, `storedAt` | timestamp | `storedAt` set at completion. |

Never served: the object key, the store's endpoint and bucket, any link outside the one response
that issues it.

### Lifecycle

```
create ──► PENDING ──complete (checksum, size, sniffed type allowed)──► STORED
              │  ├──complete, sniffed type not allowed──► DELETING (422)
              │  ├──delete, or the parent deleted or gone──► DELETING
              │  └──not completed in TTL + 15 min──► DELETING
STORED ──delete, or the parent deleted, or the parent gone──► DELETING
DELETING ──after its upload link expired (createdAt + upload TTL)──► object deleted, then row
```

`DELETING` exists so a crash between the row change and the object delete loses nothing, and so a
row never goes before its upload link expires: a link signed at create still works on an empty key
until then (B2 in §9). The object is deleted only once `createdAt + files.upload-url-ttl-seconds`
has passed, so a late `PUT` lands before the delete, never after it. Until its row is gone, a
`DELETING` row counts toward the tenant's byte budget and the parent's count. Reads serve no
`DELETING` row.

### Routes

Module routes of kn-files (spec p4/06), under the tenant's base:
`/{slug}/modules/kn-files/attachments/**`. JSON:API 1.1 (CLAUDE.md rule 2). Every route is
`auth: required`, `kind: http` (spec p5/17 C20) and declares the permission `KN_FILES__USE` (C14).
Every answer is `Cache-Control: no-store`.

| Method | Path | Parent access | Does |
|---|---|---|---|
| GET | `/attachments?filter[collection]=…&filter[record]=…` | read | The parent's `STORED` attachments, newest first, `page[size]` ≤ 100. Both filters are required (`400` at the missing parameter). |
| POST | `/attachments` | update | Create (→ Create). `201` with the `PENDING` resource and `meta.upload`. |
| GET | `/attachments/{id}` | read | One attachment, any status. |
| POST | `/attachments/{id}/completions` | update | Complete the upload (→ Complete). `200` with the `STORED` resource. A `STORED` attachment answers `200` again with no store call (idempotent). |
| POST | `/attachments/{id}/download-links` | read | `201`, type `attachment-download-links`: `{url, expiresAt}` (→ Download). `409 ATTACHMENT_NOT_STORED` unless `STORED`. |
| DELETE | `/attachments/{id}` | update | `204` (→ Delete). |

Access, for every route (C6, C7): an attachment id that does not exist, belongs to another tenant,
or whose parent the caller cannot read is `404 NOT_FOUND`; a parent the caller can read but not
update, on an update route, is `403 ATTACHMENT_PARENT_NOT_EDITABLE`. The checks run before any
other lookup's result is used, so a `404` says nothing about whether the attachment exists.

### Create

`POST /attachments`, `{data: {type: "attachments", attributes: {collection, record, name, size,
declaredType, sha256}}}`. Checks, in order; the first that fails answers and nothing is written:

1. The body: a missing or ill-typed member is `400` at its pointer; `sha256` not 64 hex characters
   is `400 pattern`; a `name` empty after cleaning is `400 minLength`.
2. The parent: read, then update (C6): `404`, then `403 ATTACHMENT_PARENT_NOT_EDITABLE`.
3. The store is configured, its credential readable and its self-test passed (C3), else `424
   FILES_STORE_UNAVAILABLE` (a module's `5xx` body never reaches the client, spec p4/06 C16; `424`
   as spec p5/17 C17).
4. `declaredType` matches `files.allowed-types` (C10), else `422 ATTACHMENT_TYPE_NOT_ALLOWED` at
   `/data/attributes/declaredType`.
5. `size` ≤ the effective limit, else `422 ATTACHMENT_TOO_LARGE` at `/data/attributes/size`, with
   `meta.limit`.
6. In one `TenantTx` holding the tenant's attachment lock (`pg_advisory_xact_lock(class, key)`
   with the class constant `0x6b6e6669` (`knfi`), distinct from kn-db's classes, and the tenant's
   key): the parent's `PENDING`, `STORED` and `DELETING` count is below
   `files.max-attachments-per-record`, else `422 ATTACHMENT_LIMIT_REACHED`; the tenant's bytes in
   every status plus `size` fit `files.max-tenant-bytes`, else `422 FILES_STORAGE_FULL` with
   `meta.limit`. Then the row is inserted, `PENDING`, with a UUIDv7 id, and an audit event is
   written to the outbox in the same transaction (→ Events).

The created resource's `meta.upload` (`data.meta.upload`) is `{url, method: "PUT", headers, expiresAt}` (C8). `headers` are the
exact headers the signature covers: `Content-Type: application/octet-stream`, `Content-Length`,
`x-amz-checksum-sha256` (base64 of the digest) and `If-None-Match: *`. A browser cannot set
`Content-Length` (a forbidden header for `fetch`); it sends the exact body, so the length matches,
and the component sends the other three (C15).

### Complete

`POST /attachments/{id}/completions`, no body. On a `PENDING` attachment:

1. Access (update) as above.
2. `HEAD` the object with `x-amz-checksum-mode: ENABLED`. A `404` is `409 ATTACHMENT_NOT_UPLOADED`
   (the row stays `PENDING`); a `403` or any other failure is a store error, never "missing". The
   size must equal `size` and the stored `x-amz-checksum-sha256` must equal `sha256`, else `409
   ATTACHMENT_SIZE_MISMATCH` or `409 ATTACHMENT_CHECKSUM_MISMATCH`, and the row becomes `DELETING`.
   The answer's `ETag` is kept.
3. A ranged `GET` of bytes 0–8191 with `If-Match: <ETag>`, so the bytes sniffed are the object
   checked; a `412` is `409 ATTACHMENT_CHANGED`. Sniff (C10). A sniffed type outside
   `files.allowed-types` now: the row becomes `DELETING` (reason `type-refused`), and the answer is
   `422 ATTACHMENT_TYPE_NOT_ALLOWED` with `meta.sniffedType`.
4. In one `TenantTx`: the row becomes `STORED` with `contentType`, `storedAt` and the `ETag`, only
   if still `PENDING` (a concurrent delete wins: `404`), and the audit event is written to the
   outbox.

A store failure or timeout in steps 2–3 is `424 FILES_STORE_UNAVAILABLE` and changes nothing. A
second `PUT` after completion is refused by the store (`If-None-Match: *`, checked by the
self-test, C3), and the sweep's `ETag` comparison is the backstop (C12 step 4).

### Download

`POST /attachments/{id}/download-links` presigns a `GET` of the object for
`files.download-url-ttl-seconds`, with the signed response overrides
`response-content-type=<contentType>` and `response-content-disposition=attachment;
filename="<ASCII fallback>"; filename*=UTF-8''<RFC 5987 encoding of name>` (the fallback keeps
printable ASCII other than `"` and `\`, and is `attachment` when nothing is left). Every download
is an attachment: there is no inline case. The link is served from the store's public origin, never
the platform's site (C3). A navigation cannot send `If-Match`, so the link cannot pin the object's
version; the object cannot change after completion (C3's self-test, C8), and the sweep compares
each `STORED` object's `ETag` with the stored one as a backstop (C12 step 4). Each issued link
writes its audit event, committed before the link is answered (→ Events). The resource has an `id`
(a UUIDv7, not stored); the answer is `201` with no `Location`, since the link is not a resource
that can be read again.

### Delete

`DELETE /attachments/{id}` (a `PENDING` or `STORED` attachment): in one `TenantTx` the row becomes
`DELETING` and the audit event is written. After commit, when its upload link has expired, the
object is deleted (a `404` from the store counts as deleted) and the row is removed; otherwise the
sweep does both once it has. The answer is `204`, and the attachment is gone from every read at
once.

### Events

| Event | Where | When |
|---|---|---|
| audit `files.attachment.created`, `.stored`, `.deleted`, `.download-link-issued` (tenant scope; entries of kn-protocol's audit catalog `schemas/events/event-types.v1.yaml` with `producers: ["kn-files"]`) | `KN_AUDIT`, through kn-files' outbox (`files.outbox`, the `kn-outbox` shape kn-notify uses), committed in the transaction of the change, and before the answer | create, complete, every move to `DELETING`, each download link |

Actor: the caller, or `system` for a delete by the parent's delete or the sweep. Target `{type:
attachment, id}`. Details `{collection, record, size, contentType}`; `.deleted` adds `reason`
(`caller`, `parent-deleted`, `parent-gone`, `expired`, `type-refused`, `mismatch`). No event carries a link, a name, an object
key or a digest. kn-files publishes no record events: attachments are not records of a collection.

## 2. Behavior to keep

| # | Rule | Reference |
|---|---|---|
| R1 | An upload is two steps: ask for an upload link with the file's name, size and type, then confirm; the server checks the bytes arrived before it records the file as uploaded. | `AUC:24-33`, `:136-229`, `:245-311` |
| R2 | Attaching to a record (asking for a link, confirming) needs edit access to the record; a record that is missing or that the caller cannot read answers `404`, never `403`; one the caller can read but not edit answers `403`. | `AUC:35-40`, `:110-134` |
| R3 | Listing and downloading a record's attachments needs read access to that record, not just to the tenant. | `MC:322-329` (membership of the attachment's own mailbox); `FC` is the tenant-only path this rule replaces (§3 C7) |
| R4 | A file over the size limit is refused before any upload link is issued. | `AUC:179-185`; `S3C:39-40` (50 MiB) |
| R5 | A file that would take the tenant over its storage budget is refused. | `AUC:187-206` (`storageGb`, default 10) |
| R6 | Confirming an upload whose bytes never arrived is refused, and a confirmed upload cannot be confirmed into a second state. | `AUC:276-292` |
| R7 | The object key is built by the server from the tenant and ids and never contains a path from the client. | `AUC:208-212` (it used the sanitized name; §3 C5 drops the name) |
| R8 | The type the server records and serves is read from the bytes, not taken from the client's claim; the claim is kept for display. | `ACT:1-35`, `M/V195__mailbox_attachment_sniffing.sql` |
| R9 | A download is always an attachment (`Content-Disposition: attachment`), never rendered in the app's origin, with the name encoded so it cannot break the header (RFC 6266, RFC 5987). | `MC:289-313`, `:371-400` |
| R10 | Deleting a record deletes its attachments' bytes and rows. | `ACH:20-113` |
| R11 | Deleting an attachment removes its bytes and its row; a store failure never leaves the row visible. | `AUC:315-375` |
| R12 | Links are short-lived and the store's credential stays server-side. (Today 15 minutes; the defaults become 5 minutes for uploads and 1 minute for downloads, C4.) | `S3C:42-43`, `AUE:96-104` |
| R13 | A module (support) stores many attachments for one message, bounded in count and size. The per-record count and size here bound every caller; support's own per-message bounds (today 20 files, 25 MiB each) are slice 05's. | `MIS:102-106`, `:216-252` |
| R14 | Another tenant's attachment answers `404`. | `FC:89-95`; `MC:322-324` |

## 3. Deliberate changes

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C1 | **kn-files is a native platform module in kn-dev** (`kn-files/`), with its own schema `files`, composed by `kn serve` and run as its own binary in the split topology, as kn-observability is (spec p5/17 C9, C28). It registers its version at migrate (`core_modules::seed::register`, spec p4/07 C27). `distribution.yaml` pins its image. Its bootstrap variables are listed as spec p5/17 C28 lists kn-observability's: `DATABASE_URL`, `NATS_URL`, `KN_CORE_INTERNAL_URL`, `KN_INTERNAL_TOKEN` and the listener address; `kn serve` supplies them. No install and no consent for tenants: a tenant uses it through its routes, and a tenant module through its port (C9). | no | README → Each module: the `ModuleBlobs` seam, credential reads and event consumption are a platform module's. Today attachments live in the worker with raw JDBC (`AUC:58-87`). |
| C2 | **Attachments are kn-files' rows, not records of a core collection.** `files.attachment` holds metadata; the bytes are objects. They are reached only through kn-files' routes and port, never the records API. | yes: `/api/attachments` is gone | An attachment's access is its parent's (R2, R3). A collection would get its own grants and its own list, which is the gap `FC` had (R3). |
| C3 | **The store is a port with one S3 adapter.** `ObjectStore` in kn-files (`presign_put`, `presign_get`, `head`, `get_range`, `delete`); the adapter signs AWS SigV4 itself with `aws-sigv4` (or an equivalent maintained crate) over kn-files' `reqwest` client, path-style or virtual-host per setting. Every call has a deadline (C13). Platform settings (scope `platform`, `guard: true`, `files.` namespace): `files.store.endpoint` (the URL kn-files calls), `files.store.public-endpoint` (the URL links are signed for; default the endpoint), `files.store.bucket`, `files.store.region` (default `us-east-1`), `files.store.path-style` (default `true`), `files.store.credential` (`x-kn-ref` to `platform-credentials`). **Site check:** a public endpoint whose registrable domain (Public Suffix List, the `psl` crate's pinned list) equals that of any platform origin setting (`platform.public-base-url`, `platform.ui-base-url`, `edge.isolated-ui.origin`, the issuer base) is refused at write (`422 FILES_STORE_SAME_SITE`), and the check runs again when any of those settings changes (kn-files then reports not ready until fixed): links must never serve a tenant's bytes from the app's site, where cookies and `SameSite` would treat them as first-party. **Self-test:** at a store-settings or credential change and at startup, kn-files writes a probe object under `t/_probe/` and checks that the store refuses a wrong `x-amz-checksum-sha256` (`400 BadDigest`) and a second conditional `PUT` (`412`), that `HEAD` with checksum mode returns the checksum, and that a missing key answers `404`; then deletes the probe. A store that fails is refused at write (`422 FILES_STORE_UNSAFE`) or, at startup, makes kn-files not ready, and every route answers `424 FILES_STORE_UNAVAILABLE`. Integrity and immutability are checked, never assumed from "S3-compatible". **Key policy:** the credential needs `s3:PutObject`, `GetObject`, `DeleteObject` on `t/*` and `s3:ListBucket` with the condition `s3:prefix` `t/*` (without it a missing key answers `403`, not `404`); the adapter treats a `403` as an error, never as missing. The bucket's CORS (`PUT`, `GET` from the platform's origins) and lifecycle are the operator's (documented in `kn-files/.claude/docs/operations.md`); kn-files holds no bucket-admin right. | no (operators) | Rule 6: none of these is needed before the settings service is reachable, so none is bootstrap config. Rule 1: an operator moves the store without a deploy. Today's two endpoints (`S3C:22-25`) are kept as the endpoint and the public endpoint. |
| C4 | **Limits are settings** (definitions in `package/platform/setting-definitions.json`, owner `module:kn-files`). Tenant-settable (`allowedScopes` platform, tier, tenant): `files.max-upload-bytes` (1–4294967296, default 26214400, 25 MiB), `files.allowed-types` (array of `type/subtype` or `type/*`, 1–100 entries; default below), `files.max-attachments-per-record` (1–1000, default 100). Protected (`protected: true`: a tenant-scope write needs the platform-admin grant): `files.max-tenant-bytes` (default 10737418240, 10 GiB). Platform only: `files.max-upload-bytes-ceiling` (1–5368709120, the S3 single-`PUT` limit; default 104857600, 100 MiB; the effective limit is the smaller), `files.upload-url-ttl-seconds` (60–3600, default 300), `files.download-url-ttl-seconds` (10–3600, default 60). Default allow-list: `image/png`, `image/jpeg`, `image/gif`, `image/webp`, `image/heic`, `application/pdf`, `text/plain`, `text/csv`, `application/zip`, `application/gzip`, the OOXML document, spreadsheet and presentation types, the ODF text, spreadsheet and presentation types, `video/mp4`, `video/quicktime`, `audio/mpeg`, `message/rfc822` (amended by p6/05 C14: forwarded mail and raw copies of inbound mail). kn-files reads them with kn-sdk-rust's settings client and applies changes only from `ConfigChanged` (rule 3). | yes | Rule 1; the brief's tenant settings. Today one server-wide 50 MiB (`S3C:39-40`), a three-entry deny-list (`AUC:51-55`) and a governor value (`AUC:187-201`). 25 MiB matches today's mailbox limit (`MIS:104-105`). |
| C5 | **The object key holds ids only**: `t/<tenantId>/a/<attachmentId>`. The name is metadata. One prefix per tenant makes a tenant's purge one prefix delete (§4). | no | R7 without the name: today's key held the sanitized name, so two files differing only in non-ASCII characters collided in meaning and the name leaked into storage paths. |
| C6 | **Core answers record-access checks for native platform modules** (kn-core, `crates/kn-core/src/internal/record_access.rs`; kn-protocol `openapi/internal/modules.yaml`). `POST /internal/modules/record-access` on core's internal listener (`KN_INTERNAL_TOKEN` opens the listener only). Body: `{assertion, collection, records: [id, …] (1–100), action: read \| update \| exists}`. **The caller and the tenant come from `assertion`, never the body.** (1) *The assertion.* kn-sdk-rust's `kn-module` keeps the compact JWS of the verified call: `CallContext::assertion() -> &Secret<String>` (no `Debug`, `Display` or `Serialize`), so kn-files forwards the exact assertion core sent it. Core re-verifies it with spec p4/02's checks that apply to a forwarded call: `typ`, `alg` and `kid` on the `module-call` ring (`next`, `current`, `previous`), `iss` (`{platform.public-base-url}/api/modules`), `kpv`, `exp` and `iat` with the 30 s skew, and `aud` = `kn-native://<module>` of a non-withdrawn distribution version whose manifest declares the new capability `recordAccess: true` (only kn-files does). It does not run M12's replay guard (kn-files consumed the `jti` when it verified the call, and one call may check twice) nor `htu` against this request, and it never accepts an assertion past `exp`: the answer can only be about a call core made in the last assertion lifetime (`modules.calls.assertion-ttl-seconds`, default 30). (2) *The principal*, by the assertion's `htu` path below the native base: `/routes/…` → `caller.sub` with `caller.user_type` `INTERNAL` or `PORTAL`; `/ports/…` → `caller.sub` with `user_type` `SERVICE` (the calling install's service principal, signed in the `caller` claim, never the unsigned body's `caller.tenantModule`); `/jobs/…` → no principal, and only `exists`. Any other path, a `SYSTEM` caller, `exists` on a route or port assertion, or `read`/`update` on a job assertion is `403`. This makes p4/02 C8's `caller` claim authority for this one check; p4/02 C8's sentence "information only, no authority" gains "except for spec p6/04 C6's record-access check". (3) *The decision.* In one `TenantTx` of the assertion's tenant as that principal, exactly the decision a `GET` (read) or an empty `PATCH` (update) of each record would get: collection grants, owner scope (spec p2/25), row predicates (spec p2/14); it writes nothing. Answer `{records: [{id, allowed}]}`; `allowed` is `false` for a record that does not exist and for one the principal cannot read, so the two are never told apart. `exists` answers `{collectionExists, records: [{id, exists}]}`; `collectionExists` is answered only for `exists`. It is `false` only when the database holds no such collection: C12's sweep then deletes for good, so a question core cannot answer (the tenant's authorization is reloading) is a `5xx`, never `false`. Errors: a bad, expired or foreign assertion is `401`; a body error is `400`. kn-files calls it with `files.core.check-timeout-ms` (platform, 100–10000, default 2000) and treats a timeout or a `5xx` as `424 FILES_ACCESS_UNAVAILABLE`, never as allowed. | no | README design call 4: who sees what is core's rule. A native module has no principal token, so it cannot ask the records API as the caller (spec p5/13 C24). Binding the answer to core's own assertion, unexpired and with its principal chosen by the call kind, means kn-files can ask only about the caller and tenant of a call core made to it within the last 30 s, never an arbitrary user or tenant, and no other module can ask at all. |
| C7 | **Read access to the parent is required for every read** (list, get, download link), and update access for create, complete and delete. Each route declares `timeoutMs` 15000 and `maxBodyBytes` 16384 (the JSON bodies only; bytes never reach a route). `FC`'s tenant-wide path (`/api/files/**`, any user of the tenant reads any key) is not built. | yes | R2, R3. |
| C8 | **The upload link is signed for exactly one write.** SigV4 query presign of `PUT /<bucket>/<key>` with the signed headers `content-type: application/octet-stream`, `content-length: <size>`, `x-amz-checksum-sha256: <base64 digest>` and `if-none-match: *`, expiring after `files.upload-url-ttl-seconds`. The store refuses another size, other bytes, or a second write to the key: a store that does not is refused by C3's self-test, and completion checks the stored checksum anyway. The pinned MinIO (C17) supports checksums and conditional `PUT`. The stored object's type is always `application/octet-stream`, so the store never hands back a claimed type. | yes | R1, R4 enforced by the store, not trusted to the client. Today's link signed only the content type (`AUC:215-216`), so any size and any bytes could be written, and rewritten until expiry. |
| C9 | **The port `kn-files.attachments` v1** (kn-protocol `schemas/ports/kn-files.attachments.v1.schema.json`), `runtime: native`, `timeoutMs` 10000. Operations `create`, `complete`, `get`, `list`, `download-link`, `delete`, each with the route's input and output as plain JSON objects (the attributes, plus `upload` or `{url, expiresAt}`), and errors `Files.NotFound`, `Files.Forbidden`, `Files.Invalid` (`cause`: the code and pointer), `Files.TooLarge`, `Files.TypeNotAllowed`, `Files.LimitReached`, `Files.StorageFull`, `Files.NotUploaded`, `Files.Unavailable`. The access checks are C6's with the calling install's service principal: a module attaches only to records its own grants may edit (kn-support: its message records). The bytes never cross the port (its cap is 256 KiB, spec p4/07 C13): the module `PUT`s to the upload link itself. | yes (modules) | One mechanism for every caller. Today support wrote bytes straight to S3 inside the worker (`MIS:216-252`). |
| C10 | **One sniffer, one allow-list, checked twice.** At create, `declaredType` must match the allow-list (an early refusal). At completion, kn-files sniffs the first 8 KiB: today's signatures (`ACT`), plus `ftyp` brands (`qt  ` → `video/quicktime`, `heic`/`heix` → `image/heic`, else `video/mp4`), the first zip entry name (`[Content_Types].xml` → the OOXML type named by `declaredType` when it is one of the three OOXML types, `mimetype` → its content when that is one of the six ODF types of C4, else `application/zip`), a declared `message/rfc822` whose first 8 KiB hold no NUL and whose first line is a header field (`^[!-9;-~]+:`) → `message/rfc822`, 8-bit bytes allowed (amended by p6/05 C14), and valid UTF-8 with no NUL and no leading markup (`<`) → `text/plain`, refined to `text/csv` when declared. Anything else is `application/octet-stream`. The sniffed type must match the allow-list, else the upload is refused and removed. The allow-list's validation refuses, at write, any entry that **covers** a never-allowed type: `text/html`, `application/xhtml+xml`, `image/svg+xml`, `text/xml`, `application/xml`, `text/javascript`, `application/javascript`, `text/css`, `application/x-msdownload`, `application/vnd.microsoft.portable-executable`, `application/x-executable`, `application/x-mach-binary`, and `application/octet-stream` (every unrecognized byte stream, executables included). So `*/*`, `text/*`, `image/*` and `application/*` are refused too; an exact type or a wildcard whose top-level type holds none of these (`video/*`, `audio/*`) is allowed. The answer is `422 FILES_TYPE_NEVER_ALLOWED` at the entry's pointer. | yes | R8. An allow-list instead of today's three-entry deny-list (`AUC:51-55`); a type that can run in a browser is never allowed, so no "serve as" downgrade is needed (`ACT:serveAs`). |
| C11 | **Cleanup on record delete is kn-files' own stream consumer.** A durable JetStream consumer `kn-files-record-deletes` on `KELTA_RECORDS` (subjects `kelta.record.changed.>`, explicit ack, ack wait 30 s, max deliver 10 with backoff `[1, 5, 30, 120, 600]` s). For a `DELETED` change, in one `TenantTx` of the event's tenant, every row of that parent becomes `DELETING`, with the audit events; the message is acked after commit; the objects are deleted after the ack once their upload links have expired, and anything left is the sweep's (C12). Other change types are acked with no database work. Idempotent: a repeated event finds no row to change. | no | The brief's "cleanup on record delete through event delivery". Core's fan-out serves `http` installs only; a native module consumes its stream itself (spec p4/05 C5). A record delete's event is published through core's outbox (rule 8), so none is lost. |
| C12 | **The per-tenant sweep** `kn-files.sweep`: a native module job type (spec p4/07 C14, C21), `timeoutSeconds` 300, with a `scheduled-jobs` row `kn-files-sweep` every 15 minutes seeded by kn-files' package. Each run, in its tenant's `TenantTx`s, under a wall-clock budget of 240 s that also ends 5 s before the job assertion's `exp` (C6), stopping between items when either is near: (1) **first**, while the assertion is fresh, check up to 500 parents of `STORED` rows, oldest checked first (a `checkedAt` column), with C6's `exists`: a parent that no longer exists, or whose collection no longer exists, has its rows marked `DELETING` (reason `parent-gone`); (2) mark `PENDING` rows older than `files.upload-url-ttl-seconds` + 15 minutes `DELETING` (reason `expired`); (3) finish every `DELETING` row whose upload link has expired, including those step 1 or 2 just marked: object delete, then row, at most 8 at a time; (4) for up to 100 `STORED` rows, oldest compared first, `HEAD` the object and compare its `ETag` with the stored one: a different object is marked `DELETING` (reason `mismatch`). Each step takes at most 500 rows per run. | no | The backstop for a delete event that does not name every removed record (a collection deleted, a cascade path), and the two never-finished uploads prod shows today. Design call 7: every sweep is a job type with a seeded schedule. The order and the budget keep the run inside its timeout and its assertion. |
| C13 | **Every remote call has a deadline** (rule 8): store calls `files.store.connect-timeout-ms` (platform, default 2000) and `files.store.request-timeout-ms` (default 5000) per call; C6's check `files.core.check-timeout-ms`; the vault read 5 s (spec p5/17 C18); NATS fetches the consumer's ack wait. No retry inside a request; the sweep and the consumer redeliver. A presign is local computation: no remote call. | no | Rule 8. |
| C14 | **The permission `KN_FILES__USE`** ("Attach, list, download and delete files on records you may read or edit"), category `Records`, `setupGrade: false`, granted to every seeded `INTERNAL` profile by kn-files' `profile-system-permissions`; not to portal profiles (no portal page attaches files today; an admin may grant it). An admin takes it from a profile to turn attachments off for it. It never widens access: the parent checks always apply. | yes | Spec p4/06 C1: a required route declares a permission. |
| C15 | **The shell component `kn-files.attachments`** (kn-files' module UI, spec p4/08, `registerComponent` with its descriptor; props `collection` and `record`, bound from the record page). It lists the parent's attachments, uploads (the browser computes SHA-256 with WebCrypto, which holds the file in memory, so the component refuses a file over 2 GiB before asking; creates; `PUT`s the exact file to the link with `Content-Type`, `x-amz-checksum-sha256` and `If-None-Match` and `credentials: 'omit'`, never `Content-Length`, which a browser sets itself; completes), downloads (asks for a link, then navigates to it), and deletes with a confirm. It shows the upload and delete controls only when the create route would not answer `403`; the server decides either way. kn-files' package places it nowhere: an admin places it in the builder, and slice 06's seeded message view is its first use. | yes | README → Definition of done: a module page is a catalog component in a view. Today `UI/components/AttachmentsSection` was hard-wired into the record page. |
| C16 | **kn-edge's `shell` profile gains `{connectOrigins}`**, filled from the platform setting `edge.connect-origins` (origins only, as `edge.image-origins`, spec p2/05 D11; default `[]`), so the shell's `connect-src` can name the store's public origin for the browser's `PUT`. The setting's exposure is `client`: the UI core uploads to no other origin (spec p2/46 R44). `connect-src 'self' {issuerOrigin} {connectOrigins}`. Downloads are navigations and need no CSP change. A platform with a stored `edge.response-headers` keeps its own `shell` profile (spec p4/06 C11): `kn migrate` warns when a stored `shell` profile lacks `{connectOrigins}` while `edge.connect-origins` is set, and the operator note says so. | no (operators) | A browser `PUT` to the store is a `connect-src` fetch. A generic origin list, not a kn-files setting read by the edge: the edge reads no module's settings. |
| C17 | **MinIO in a Phase 6 test overlay.** `compose/overlays/p6.test.yaml` (`x-kn-phase: 6`) adds MinIO pinned by digest in `distribution.yaml`, a one-shot that creates the bucket, its CORS and a least-privilege key (C3's policy: `s3:PutObject`, `GetObject`, `DeleteObject` on `t/*`, `s3:ListBucket` with `s3:prefix` `t/*`), and kn-files' settings and credential through `fixtures.sh` (tmpfs secrets). `fixtures.sh` sets tenant A's `kn-files-sweep` schedule to every minute, so the sweep cases finish within their 200 s wait. `compose/overlays/p6.yaml` adds kn-files to the split topology. Slice 11 adds the gate overlays. | no | README design call 11: real software, pinned, no internet. |

## 4. Not ported

| What | Why | Evidence |
|---|---|---|
| `GET /api/files/**` (serve any key of the tenant, inline for images and PDF) | Tenant-wide access and inline rendering in the app's origin; replaced by download links per attachment (C7, R9). `files.file-serving` stays `later`. | `FC:36-41`; 0 requests |
| `downloadUrl` injected into every `attachments` resource | A link per list item to everyone who lists; links are asked for one at a time (→ Download). | `AUE` |
| `storageKey` in responses | Internal; never served (→ The attachment). | `AUC:221-226` |
| Uploader-only delete | Delete follows update access to the parent (C7), §5 Q1. | `AUC:335-347` |
| `scan_status` and a virus scanner | Nothing ever scanned (21 of 21 `UNKNOWN`). Support's provider verdict (SES `virusVerdict`) stays support's: slice 05 stores no attachment of a mail that failed it. A scanner is one slice when a tenant needs one; its seam is a status between `PENDING` and `STORED`. | prod; `MIS:116-153` |
| Raw MIME copies of inbound mail | Slice 05 decides whether to keep them. It does (p6/05 C14): each is an attachment of its inbound-event record, and C4 and C10 gain `message/rfc822`. | `MIS:97-100`; 44 rows |
| Notes files, media fields, image transforms | `later` (`README.md` → Not in Phase 6); their seam is this slice's store and presign port. | 0 requests |
| Moving `ModuleBlobs` (module UI bundles) to the store | They stay in Postgres (spec p4/01 C15): small, read through core's index and cache (spec p4/08 C6), and needed before any module is reachable. The `ObjectStore` port is the seam if they outgrow it. | spec p4/08 X6 |
| A tenant's purge of its objects at decommission | Tenant decommission does not purge data yet. The `t/<tenantId>/` prefix makes it one prefix delete in the slice that adds purging. | — |

## 5. Decisions

- **Q1. Who may delete an attachment?** Today only the user who uploaded it (`AUC:335-347`), so
  an admin cannot remove a file a leaver attached, and a module's files cannot be removed by any
  user. *Recommendation:* anyone who may edit the parent record (the same check as attaching), with
  `files.attachment.deleted` in the audit log naming who. **Decided as recommended** (Craig, 2026-11-19:
  "Yes, as recommended"). The spec and its cases are written to it.

Every other call above is a design call.

## 6. Test map

Black-box cases are `acceptance/platform-modules/tests/files.spec.ts › P6.04 kn-files attachments
› …` (shortened `F ›`). Internal rules are tests beside the code.

| Rule | Test | Where |
|---|---|---|
| R1, C8 | `F › upload › create, PUT and complete stores the file and lists it` | black-box |
| R1, C8 | `F › upload › the link refuses bytes of another size or digest` | black-box |
| C8 | `F › upload › the link cannot write the object twice` | black-box |
| R6 | `F › upload › completing before the bytes arrive is 409 ATTACHMENT_NOT_UPLOADED` | black-box |
| R6 | `F › upload › completing twice answers the same STORED attachment` | black-box |
| R2, C7 | `F › access › a record the member cannot read is 404 for every route` | black-box |
| R2, C7 | `F › access › a readable record the member cannot edit is 403 for create and delete` | black-box |
| C7, Q1 | `F › access › an editor who did not upload may delete` | black-box |
| R3, C7 | `F › access › listing needs both filters` | black-box |
| R14 | `F › access › another tenant's attachment is 404` | black-box |
| C14 | `kn_files::package::tests::every_route_needs_kn_files_use` (each route declares the permission) and core's generic check `kn_core::modules_it::native_installs::without_kn_mcp_use_is_403` | kn-files, kn-core integration |
| — | `F › access › anonymous is 401` | black-box |
| R4, C4 | `F › limits › a file over the tenant's size limit is 422 ATTACHMENT_TOO_LARGE` | black-box |
| C4 | `F › limits › the platform ceiling caps a larger tenant value` | black-box |
| C4 | `F › limits › the per-record count is 422 ATTACHMENT_LIMIT_REACHED` | black-box |
| R5, C4 | `F › limits › the tenant byte budget is 422 FILES_STORAGE_FULL and a tenant admin cannot raise it` | black-box |
| C10 | `F › types › a declared type outside the allow-list is 422 at create` | black-box |
| R8, C10 | `F › types › bytes that sniff outside the allow-list are refused at completion and removed` | black-box |
| R8, C10 | `F › types › contentType is the sniffed type and declaredType the claim` | black-box |
| C10 | `F › types › the allow-list never takes html, svg or */*` (asserts `FILES_TYPE_NEVER_ALLOWED` at the entry's pointer; `*/*` is refused earlier by the value's `pattern`, at the same pointer) | black-box |
| C10 | `F › types › a wildcard that covers a never-allowed type is refused` (`text/*`, `image/*`, `application/*`; `video/*` is accepted) | black-box |
| R9 | `F › download › the link downloads the bytes as an attachment with the encoded name` | black-box |
| R9, C3 | `F › download › the link is on the store's site, not the platform's` | black-box |
| R12 | `F › download › a link expires` (`files.download-url-ttl-seconds` 10) | black-box |
| — | `F › download › a PENDING attachment has no link` | black-box |
| R11 | `F › delete › delete removes the row and the bytes` | black-box |
| R10, C11 | `F › delete › deleting the record removes its attachments` | black-box |
| C12 | `F › delete › a deleted collection's attachments go by the sweep` | black-box |
| C2 | `F › access › /api/attachments is not a route` (`404`) | black-box |
| — | every answer is `Cache-Control: no-store` (asserted in each route's first case) | black-box |
| R13, C9 | `kn_files::ports::it::a_module_attaches_to_its_own_record_and_not_to_others` (a test install with grants on one collection) | kn-files integration |
| C9 | `kn_files::ports::it::the_port_maps_every_error` | kn-files integration |
| C6 | `kn_core::internal::record_access::tests::caller_and_tenant_come_from_the_assertion` (a body `tenant` or `user` is `400`) | kn-core |
| C6 | `::a_forged_expired_or_foreign_audience_assertion_is_401` (a withdrawn version, a module without `recordAccess`, a non-native audience) | kn-core |
| C6 | `::the_same_assertion_may_ask_twice_within_its_lifetime` | kn-core |
| C6 | `::the_principal_follows_the_call_kind` (route `caller.sub`; port `SERVICE` `caller.sub`, never the body's `tenantModule`) | kn-core |
| C6 | `::refusals_are_403` (a `SYSTEM` caller, another path, `exists` on a route or port, `read` on a job) | kn-core |
| C6 | `kn_module::call::tests::assertion_is_kept_redacted` | kn-sdk-rust |
| C6 | `kn_core::authz_it::record_access::missing_and_unreadable_answer_the_same` (and `exists` names no principal); `::exists_is_an_error_while_the_snapshot_reloads` | kn-core integration |
| C6 | `kn_core::authz_it::record_access::update_is_the_patch_decision` (owner scope's row condition, reads open and scoped, and the collection grant, each beside the record route's own answer) | kn-core integration |
| C6 | `kn_core::internal::record_access::tests::a_job_assertion_may_only_ask_exists` | kn-core |
| C6 | `kn_files::core::tests::a_timeout_or_5xx_is_unavailable_never_allowed` | kn-files |
| C3 | `kn_files::settings::tests::a_public_endpoint_on_the_platform_site_is_refused` (the registrable domain against every platform origin; rechecked when one changes) | kn-files |
| C3, C8 | `kn_files::store::it::the_self_test_refuses_a_store_that_ignores_checksums_or_conditions` (a stand-in that accepts both) | kn-files integration |
| C3 | `kn_files::store::s3::tests::a_403_is_an_error_never_missing` | kn-files |
| §1 Complete | `kn_files::api::it::complete_checks_the_stored_checksum_and_the_etag` (`ATTACHMENT_CHECKSUM_MISMATCH`, `ATTACHMENT_CHANGED`) | kn-files integration |
| Create step 3, C3 | `kn_files::api::it::an_unconfigured_or_unsafe_store_is_424` | kn-files integration |
| S2 | `kn_files::api::it::store_and_check_failures_are_424` | kn-files integration |
| C7 | `kn_files::api::it::complete_on_a_read_only_parent_is_403` | kn-files integration |
| C3, C8 | `kn_files::store::s3::tests::presign_vectors` (AWS SigV4 test-suite vectors; the signed headers of C8) | kn-files |
| C5 | `kn_files::store::tests::the_key_holds_ids_only` | kn-files |
| C10 | `kn_files::sniff::tests::*` (each signature, OOXML and ODF, `ftyp` brands, UTF-8 text, markup is never `text/plain`, unknown is octet-stream) | kn-files |
| C10 | `kn_files::settings::tests::the_allow_list_refuses_never_allowed_types` | kn-files |
| — | `kn_files::names::tests::cleaning` (NFC, path, control, bidi); `::content_disposition_vectors` | kn-files |
| C11 | `kn_files::consumer::it::a_deleted_record_marks_its_rows_deleting_once` (a redelivered event changes nothing) | kn-files integration |
| C11 | `::other_changes_touch_no_table` | kn-files integration |
| C12 | `kn_files::sweep::it::deleting_rows_finish_after_a_crash`, `::expired_pending_go`, `::gone_parents_go`, `::each_step_is_bounded`, `::stops_before_the_assertion_expires`, `::a_changed_object_is_marked` | kn-files integration |
| §1 Lifecycle | `kn_files::sweep::it::a_deleted_pending_row_outlives_its_link` (and counts toward the budget until then) | kn-files integration |
| C4 | `kn_files::settings::it::a_setting_change_applies_from_config_changed` | kn-files integration |
| Events | `kn_files::it::each_change_writes_its_audit_event_without_secrets` (committed before the answer; no name, link, key or digest) | kn-files integration |
| — | `kn_files::api::it::a_concurrent_delete_wins_over_complete` | kn-files integration |
| C13 | `kn_files::store::s3::tests::every_call_has_a_deadline` (a stalled stand-in) | kn-files |
| rule 5 | `kn_files::it::no_link_key_or_secret_in_any_log_or_span` | kn-files integration |
| rule 4 | `kn_files::it::rows_are_tenant_scoped` (RLS: another tenant's `TenantTx` sees none) | kn-files integration |
| C1 | the `route_table` snapshot of kn-files; `kn_files::migrate::tests::registers_its_version`; `kn::tests::serve_composes_kn_files` | kn-files, kn |
| C16 | `kn_edge_core::headers::tests::connect_origins_fill_the_shell_profile` | kn-edge |
| C15 | `kn-files/ui` unit tests: `uploads_with_the_given_headers`, `hides_controls_on_403`; `kn-conformance` against kn-files | kn-files |
| C17 | the Phase 6 test stack starts and `F` passes against it | kn-dev |

Every rule from §2 and every change from §3 has a test above. R13's per-message bounds are slice
05's tests.

## 7. Contracts touched

- `kn-protocol/modules/kn-files/kn-module.json` (new; `tier: platform`, `protocolVersion` 2, no
  `baseUrl`): `routes` (C7's six), `jobs: [{key: "sweep", runtime: "native", timeoutMs: 300000}]`,
  `provides: [{port: "kn-files.attachments", version: 1, operations: […], runtime: "native"}]`,
  `ui` (C15). Its package `kn-package.json` (generated) from `package/`: `settingNamespaces:
  ["files"]`, `platform/setting-definitions.json` (C3, C4, C6, C13),
  `records/{permissions,profile-system-permissions,credential-types,event-types,job-types,scheduled-jobs,module-routes,ui-components}.json`.
  The credential type `kn-files.s3-access-key` (owner `module:kn-files`, `scopes: ["platform"]`,
  property `accessKeyId`, the secret the secret access key, `testable: false`).
- `kn-protocol/openapi/modules/kn-files.yaml` (new): the routes, the `attachments` and
  `attachment-download-links` resources, every error code above.
- `kn-protocol/schemas/ports/kn-files.attachments.v1.schema.json` (new): C9.
- `kn-protocol/openapi/internal/modules.yaml`: `POST /internal/modules/record-access` (C6).
- kn-edge: the `shell` profile's `{connectOrigins}` and the setting `edge.connect-origins` (C16).
- Error codes: `ATTACHMENT_PARENT_NOT_EDITABLE`, `ATTACHMENT_TYPE_NOT_ALLOWED`,
  `ATTACHMENT_TOO_LARGE`, `ATTACHMENT_LIMIT_REACHED`, `FILES_STORAGE_FULL`,
  `ATTACHMENT_NOT_UPLOADED`, `ATTACHMENT_SIZE_MISMATCH`, `ATTACHMENT_CHECKSUM_MISMATCH`,
  `ATTACHMENT_CHANGED`, `ATTACHMENT_NOT_STORED`, `FILES_STORE_UNAVAILABLE` (`424`),
  `FILES_ACCESS_UNAVAILABLE` (`424`), `FILES_STORE_SAME_SITE`, `FILES_STORE_UNSAFE`,
  `FILES_TYPE_NEVER_ALLOWED`.
- kn-sdk-rust `kn-module`: `CallContext::assertion()` (C6). Otherwise its native call verification,
  settings client and vault read are used as kn-observability uses them.
- `schemas/modules/module-manifest` (spec p4/01 Annex A): the capability flag `recordAccess` (C6),
  allowed only for a distribution module.
- `kn-protocol/schemas/events/event-types.v1.yaml`: the four `files.attachment.*` audit entries,
  `producers: ["kn-files"]`.
- Spec p4/02 C8: the `caller` claim's sentence gains the C6 exception.

### Security paths

New entries in `.github/security-paths.yaml`, added by the PR that adds the files:

```yaml
  - path: /kn-files/
    spec: p6/04
    reason: "kn-files whole: presigned upload and download links, the store credential, the parent access checks through core and the record-delete cleanup (kn-dev spec p6/04)."
  - path: /kn-protocol/modules/kn-files/
    spec: p6/04
    reason: "kn-files' manifest and package: its routes' permission, its port and its settings' guards (kn-dev spec p6/04 C4, C7, C9)."
```

`kn-core/crates/kn-core/src/internal/` (C6), `kn-sdk-rust/crates/kn-module/` (C6) and `kn-edge/`
(C16) are already listed.

## 8. Docs to update

- `kn-files/CLAUDE.md` and `kn-files/.claude/docs/operations.md` (new): the layout, the store
  settings, the bucket's CORS and key policy, the consumer and the sweep.
- `kn-core/CLAUDE.md`: the record-access route.
- `kn-edge/docs/operations.md` and `routes.md`: `{connectOrigins}`.
- Root `CLAUDE.md` → Repository layout (`kn-files/`) and rule 10's summary; `.claude/docs/stacks.md`
  (the Phase 6 test overlay); `.claude/docs/kn-binary.md` (`kn serve` composes kn-files);
  `monorepo/affects.toml` (kn-files and its dependencies).
- `acceptance/platform-modules/README.md`: the case file and its inventory row.
- `inventory/features.yaml`: `files.attachments` → `port`, `target.phase: 6` (done in the spec's
  PR); green when slice 11 gates support.
- `specs/p6/README.md`: slice 04's Spec column; this status line.

## 9. Review dispositions

Reviewer bot on kelta-io/kn-dev#697 (review of `3ac49650`). Every finding is accepted.

| Finding | Disposition |
|---|---|
| B1 blocker: kn-files never holds the assertion C6 forwards; core's checks unstated | `kn-module` keeps the compact JWS, `CallContext::assertion() -> &Secret<String>` (Repos, §7; already a security path). C6 lists core's checks (`typ`, ring `kid`, `iss`, `kpv`, `exp`/`iat` with skew, native `aud` with `recordAccess`), skips M12's replay guard and `htu`. Tests `assertion_is_kept_redacted`, `the_same_assertion_may_ask_twice_within_its_lifetime`. |
| B2 blocker: an upload link outlives its row, so bytes escape every row and the budget | No row goes before its upload link expires: delete, refusal, expiry and the consumer move it to `DELETING`, and the object is deleted only after `createdAt + upload TTL`; `DELETING` rows count toward the budget and the per-record count (→ Lifecycle, Create step 6, Delete, C12 step 3). Test `a_deleted_pending_row_outlives_its_link` (integration: a black-box case cannot see an object that has no row or link). |
| B3 blocker: integrity and immutability trusted to the store | C3's self-test refuses a store that ignores the checksum or the conditional `PUT` (`FILES_STORE_UNSAFE`, not ready). Completion `HEAD`s with checksum mode, compares `sha256`, keeps the `ETag`, and sniffs with `If-Match`. The sweep compares `ETag`s (C12 step 4). C8 states the pinned MinIO supports both. Tests `the_self_test_refuses_…`, `complete_checks_the_stored_checksum_and_the_etag`, `a_changed_object_is_marked`. |
| B4 blocker: without `s3:ListBucket` a missing key answers `403` | C3's and C17's key policy add `s3:ListBucket` with `s3:prefix` `t/*`; the adapter treats `403` as an error, never as missing; the self-test checks a missing key is `404`. Test `a_403_is_an_error_never_missing`. |
| S1: the principal undefined for most call kinds; the port principal from an unsigned field | C6 (2): the principal by `htu` path (routes: `caller.sub` INTERNAL or PORTAL; ports: `caller.sub` SERVICE from the signed claim; jobs: `exists` only); `SYSTEM`, other paths and other combinations `403`; only a distribution module declaring `recordAccess` (§7 manifest flag); p4/02 C8's sentence amended (§7). Tests `the_principal_follows_the_call_kind`, `refusals_are_403`. |
| S2: `5xx` bodies are dropped by the module-route proxy | `424 FILES_STORE_UNAVAILABLE` and `424 FILES_ACCESS_UNAVAILABLE`, as p5/17 C17. Tests `an_unconfigured_or_unsafe_store_is_424`, `store_and_check_failures_are_424`. A black-box case would need the store stopped mid-run; it is an integration test. |
| S3: the sweep outlives its assertion and its timeout | C12: the `exists` step runs first; a 240 s wall-clock budget that also ends 5 s before the assertion's `exp`; deletes 8 at a time. Test `stops_before_the_assertion_expires`. |
| S4: wildcards pass the never-allowed check; ODF takes an attacker's type | C10: an entry that covers a never-allowed type, `application/octet-stream` included, is refused, so `*/*`, `text/*`, `image/*`, `application/*` are; `mimetype` maps only to the six ODF types. Cases assert the code and pointer, and a new wildcard case. |
| S5: host check is not a site check | C3: registrable domain (PSL) against every platform origin setting, rechecked on change; the case is renamed for the site. |
| S6: audit events outside any contract or test | §7: the four entries in kn-protocol's audit catalog with `producers: ["kn-files"]`; reasons `type-refused` and `mismatch`; committed before the answer. Test `each_change_writes_its_audit_event_without_secrets`. |
| S7: the sweep case relies on an unstated schedule | C17: `fixtures.sh` sets tenant A's sweep to every minute; C12 step 3 finishes the rows steps 1–2 marked in the same run. |
| S8: rules with no failing test | Tests added for C2 (`/api/attachments is not a route`), C4 (`a_setting_change_applies_from_config_changed`), Create step 3, a read-only parent's completion, C6's audiences; R13's per-message bound is slice 05's (R13 reworded). |
| N1: browsers cannot set `Content-Length` | → Create and C15: the browser sends the exact body and three headers, `credentials: 'omit'`. |
| N2: stored edge profiles lack `{connectOrigins}` | C16: a `kn migrate` warning and an operator note. |
| N3: the ceiling has no range | C4: 1–5 GiB; C15 refuses files over 2 GiB in the browser (WebCrypto hashes in memory). |
| N4: the download-link resource has no id | → Download: a UUIDv7 id, `201` with no `Location`. |
| N5: the lock key is unnamed | Create step 6: class `0x6b6e6669` (`knfi`). |
| N6: R12 and R13 no longer hold as written | R12 records the new defaults (C4); R13 leaves the per-message bound to slice 05. |
| N7: `collectionExists` not principal-checked | C6: answered only for `exists`. |
| N8: route values and bootstrap variables undeclared | C7: `timeoutMs` 15000, `maxBodyBytes` 16384; C1 lists the bootstrap variables. |
| N9: portal access implied | C14: `INTERNAL` profiles only; an admin may grant a portal profile. |
| N10: weak case details | The download case asserts the ASCII `filename=` fallback; the case file's header says it changes platform settings and must run alone (`--workers=1`). |

## 10. What the code PR changed in this spec

The implementer's amendments, each where the code answered a question the spec left open or the
spec's shape did not build:

- **Test names.** The access test lives beside core's client: `kn_files::core::tests::a_timeout_or_5xx_is_unavailable_never_allowed`.
  C14 is `kn_files::package::tests::every_route_needs_kn_files_use` (every route of the package
  declares `kn-files.use`) plus core's generic declared-permission check, which kn-mcp's slice
  already tests (`modules_it::native_installs::without_kn_mcp_use_is_403`); a kn-files copy would
  test core, not kn-files. The two C6 decision tests are kn-core DB tests in
  `authz_it::record_access`: they need the real record gate. The test map names them.
- **Row predicates are owner scope's.** The record gate's row conditions come from owner scope
  (spec p2/25); `update_is_the_patch_decision` covers them with reads open (a foreign row reads but
  does not update) and scoped (it does neither), and the collection grant (a read-only profile).
- **A route call that names no member is `403 FORBIDDEN`** ("The call names no member."): core
  always names one, so only a direct call without a caller reaches it. A bad id is still `404`.
- **Stacks.** The split stack runs kn-files by image from `compose/overlays/split.p5.yaml` (like p5's modules; moved from `split.p6.yaml` once kn-mcp's consent named `KN_FILES__USE`, spec p8/05 C10);
  `kn serve` composes kn-files itself, so there is no shared `compose/overlays/p6.yaml`. MinIO and its
  one-shot are `compose/minio.yaml` (Chainguard images by digest), included only by
  `compose/overlays/p6.test.yaml` and `compose/overlays/split.p6.test.yaml`. MinIO's CORS is server-wide, not per
  bucket. `distribution.yaml` gains MinIO when `pin --phase 6` runs.
- **`edge.connect-origins` accepts `https` origins only.** The test stacks' store is `http`, so
  `fixtures.sh` leaves it out of the setting: the black-box cases upload from the test client, and
  only a browser upload from the shell needs the store's origin in `connect-src`.
- **Port errors.** A port `409` (`FILES_*` conflicts) maps to `Files.Invalid`; every other
  `FilesError` has its own `Files.*` name (`ports::port_error`). An upload's header keys are
  lowercase and each attachment resource carries `links.self`.
- **The consumer has no dead-letter table.** A delivery that fails is retried by JetStream; a
  parent it never marks is caught by the sweep's parent step (C12).
- **The store slot is rebuilt in the settings `ConfigChanged` handler** (`wiring::on_settings`)
  when a value it is built from changed, never from a request.
- **Core's identity key read is cancel-safe** (`kn_core::internal`, spec p4/07 C9's JWKS read).
  `kn` composing one more service made kn-identity's system calls time out under CI load; the
  dropped request cancelled core's JWKS read after it had stamped the read time, so for 10 s every
  system call answered `401` (unknown `kid`) with no key set. The stamp now comes when the read
  ends: `internal::tests::a_cancelled_read_leaves_the_next_lookup_due`.
- **`a_deleted_pending_row_outlives_its_link` is a sweep test** (`sweep::it`): the sweep is what
  finishes a row.
