# P6.04 — kn-files: attachments (security)

> **Status:** ⚪ Draft, 2026-11-19. Craig approved the Phase 6 slice list on 2026-11-19 and decided
> its Q1 the same day: the tenants due to move use support mailboxes, so support (05–07) is built,
> and it needs this slice first (`README.md` → Slices). **Security slice**: the reviewer bot
> reviews this spec on its PR, and §9 answers each finding. Its code PRs add `kn-files/` (listed
> whole: the presign, the store credential and the access checks), a kn-core internal route (the
> record-access check, C6, under the listed `kn-core/crates/kn-core/src/internal/`) and a kn-edge
> placeholder (kn-edge is listed whole). They wait for Craig's review (CLAUDE.md rule 10). §7 →
> Security paths holds the new `.github/security-paths.yaml` entries, added by the PR that adds the
> files.
> **Repos:** kn-files (new), kn-core, kn-protocol, kn-edge, kn-sdk-rust (none expected; see §7),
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
create ──► PENDING ──complete (bytes there, size, sniffed type allowed)──► STORED
              │  └──complete, sniffed type not allowed──► row and object deleted (422)
              └──not completed in TTL + 15 min──► swept (row and object deleted)
STORED ──delete, or the parent deleted, or the parent gone──► DELETING ──► row and object deleted
```

`DELETING` exists so a crash between the row change and the object delete loses nothing: the sweep
finishes every `DELETING` row (C12).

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
3. The store is configured and its credential readable, else `503 FILES_STORE_UNAVAILABLE`.
4. `declaredType` matches `files.allowed-types` (C10), else `422 ATTACHMENT_TYPE_NOT_ALLOWED` at
   `/data/attributes/declaredType`.
5. `size` ≤ the effective limit, else `422 ATTACHMENT_TOO_LARGE` at `/data/attributes/size`, with
   `meta.limit`.
6. In one `TenantTx` holding the tenant's attachment lock (`pg_advisory_xact_lock` on the tenant
   and the namespace `files`): the parent's `PENDING` and `STORED` count is below
   `files.max-attachments-per-record`, else `422 ATTACHMENT_LIMIT_REACHED`; the tenant's `PENDING`
   and `STORED` bytes plus `size` fit `files.max-tenant-bytes`, else `422 FILES_STORAGE_FULL` with
   `meta.limit`. Then the row is inserted, `PENDING`, with a UUIDv7 id, and an audit event is
   written to the outbox in the same transaction (→ Events).

The answer's `meta.upload` is `{url, method: "PUT", headers, expiresAt}` (C8). `headers` are the
exact headers the client must send: `Content-Type: application/octet-stream`, `Content-Length`,
`x-amz-checksum-sha256` (base64 of the digest) and `If-None-Match: *`.

### Complete

`POST /attachments/{id}/completions`, no body. On a `PENDING` attachment:

1. Access (update) as above.
2. `HEAD` the object. Missing: `409 ATTACHMENT_NOT_UPLOADED` (the row stays `PENDING`). A size other
   than `size` cannot occur (the link is signed for it), but is checked: `409
   ATTACHMENT_SIZE_MISMATCH`, and the object is deleted.
3. A ranged `GET` of bytes 0–8191; sniff (C10). A sniffed type outside `files.allowed-types` now:
   the object is deleted, the row is deleted, and the answer is `422 ATTACHMENT_TYPE_NOT_ALLOWED`
   with `meta.sniffedType`.
4. In one `TenantTx`: the row becomes `STORED` with `contentType` and `storedAt`, only if still
   `PENDING` (a concurrent delete wins: `404`), and the audit event is written to the outbox.

A store failure or timeout in steps 2–3 is `503 FILES_STORE_UNAVAILABLE` and changes nothing.

### Download

`POST /attachments/{id}/download-links` presigns a `GET` of the object for
`files.download-url-ttl-seconds`, with the signed response overrides
`response-content-type=<contentType>` and `response-content-disposition=attachment;
filename="<ASCII fallback>"; filename*=UTF-8''<RFC 5987 encoding of name>` (the fallback keeps
printable ASCII other than `"` and `\`, and is `attachment` when nothing is left). Every download
is an attachment: there is no inline case. The link is served from the store's public origin, never
the platform's (C3). Each issued link writes an audit event (→ Events).

### Delete

`DELETE /attachments/{id}`: in one `TenantTx` the row becomes `DELETING` and the audit event is
written; then, after commit, the object is deleted (a `404` from the store counts as deleted) and
the row is removed. A failure after commit leaves `DELETING` for the sweep; the answer is still
`204`, and the attachment is gone from every read at once (reads serve no `DELETING` row).

### Events

| Event | Where | When |
|---|---|---|
| audit `files.attachment.created`, `.stored`, `.deleted`, `.download-link-issued` (tenant scope, `audit: true` rows of kn-files' `event-types`) | `KN_AUDIT`, through kn-files' outbox (`files.outbox`, the `kn-outbox` shape kn-notify uses) | create, complete, delete (by a caller, by the parent's delete, or by the sweep), each download link |

Actor: the caller, or `system` for a delete by the parent's delete or the sweep. Target `{type:
attachment, id}`. Details `{collection, record, size, contentType}`; `.deleted` adds `reason`
(`caller`, `parent-deleted`, `parent-gone`, `expired`). No event carries a link, a name, an object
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
| R12 | Links are short-lived (15 minutes by default) and the store's credential stays server-side. | `S3C:42-43`, `AUE:96-104` |
| R13 | A module (support) stores many attachments for one message, bounded in count and size per message. | `MIS:102-106`, `:216-252` (20 files, 25 MiB each) |
| R14 | Another tenant's attachment answers `404`. | `FC:89-95`; `MC:322-324` |

## 3. Deliberate changes

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C1 | **kn-files is a native platform module in kn-dev** (`kn-files/`), with its own schema `files`, composed by `kn serve` and run as its own binary in the split topology, as kn-observability is (spec p5/17 C9, C28). It registers its version at migrate (`core_modules::seed::register`, spec p4/07 C27). `distribution.yaml` pins its image. No install and no consent for tenants: a tenant uses it through its routes, and a tenant module through its port (C9). | no | README → Each module: the `ModuleBlobs` seam, credential reads and event consumption are a platform module's. Today attachments live in the worker with raw JDBC (`AUC:58-87`). |
| C2 | **Attachments are kn-files' rows, not records of a core collection.** `files.attachment` holds metadata; the bytes are objects. They are reached only through kn-files' routes and port, never the records API. | yes: `/api/attachments` is gone | An attachment's access is its parent's (R2, R3). A collection would get its own grants and its own list, which is the gap `FC` had (R3). |
| C3 | **The store is a port with one S3 adapter.** `ObjectStore` in kn-files (`presign_put`, `presign_get`, `head`, `get_range`, `delete`); the adapter signs AWS SigV4 itself with `aws-sigv4` (or an equivalent maintained crate) over kn-files' `reqwest` client, path-style or virtual-host per setting. Every call has a deadline (C13). Platform settings (scope `platform`, `guard: true`, `files.` namespace): `files.store.endpoint` (the URL kn-files calls), `files.store.public-endpoint` (the URL links are signed for; default the endpoint), `files.store.bucket`, `files.store.region` (default `us-east-1`), `files.store.path-style` (default `true`), `files.store.credential` (`x-kn-ref` to `platform-credentials`). A public endpoint whose host is the host of `platform.public-base-url` or a subdomain of it is refused at write (`422 FILES_STORE_SAME_SITE`): links must never serve a tenant's bytes from the app's site. The bucket's CORS (`PUT`, `GET` from the platform's origins) and lifecycle are the operator's (documented in `kn-files/.claude/docs/operations.md`); kn-files holds no bucket-admin right. | no (operators) | Rule 6: none of these is needed before the settings service is reachable, so none is bootstrap config. Rule 1: an operator moves the store without a deploy. Today's two endpoints (`S3C:22-25`) are kept as the endpoint and the public endpoint. |
| C4 | **Limits are settings** (definitions in `package/platform/setting-definitions.json`, owner `module:kn-files`). Tenant-settable (`allowedScopes` platform, tier, tenant): `files.max-upload-bytes` (1–4294967296, default 26214400, 25 MiB), `files.allowed-types` (array of `type/subtype` or `type/*`, 1–100 entries; default below), `files.max-attachments-per-record` (1–1000, default 100). Protected (`protected: true`: a tenant-scope write needs the platform-admin grant): `files.max-tenant-bytes` (default 10737418240, 10 GiB). Platform only: `files.max-upload-bytes-ceiling` (default 104857600, 100 MiB; the effective limit is the smaller), `files.upload-url-ttl-seconds` (60–3600, default 300), `files.download-url-ttl-seconds` (10–3600, default 60). Default allow-list: `image/png`, `image/jpeg`, `image/gif`, `image/webp`, `image/heic`, `application/pdf`, `text/plain`, `text/csv`, `application/zip`, `application/gzip`, the OOXML document, spreadsheet and presentation types, the ODF text, spreadsheet and presentation types, `video/mp4`, `video/quicktime`, `audio/mpeg`. kn-files reads them with kn-sdk-rust's settings client and applies changes only from `ConfigChanged` (rule 3). | yes | Rule 1; the brief's tenant settings. Today one server-wide 50 MiB (`S3C:39-40`), a three-entry deny-list (`AUC:51-55`) and a governor value (`AUC:187-201`). 25 MiB matches today's mailbox limit (`MIS:104-105`). |
| C5 | **The object key holds ids only**: `t/<tenantId>/a/<attachmentId>`. The name is metadata. One prefix per tenant makes a tenant's purge one prefix delete (§4). | no | R7 without the name: today's key held the sanitized name, so two files differing only in non-ASCII characters collided in meaning and the name leaked into storage paths. |
| C6 | **Core answers record-access checks for native platform modules** (kn-core, `crates/kn-core/src/internal/record_access.rs`; kn-protocol `openapi/internal/modules.yaml`). `POST /internal/modules/record-access` on core's internal listener (`KN_INTERNAL_TOKEN` opens the listener only). Body: `{assertion, collection, records: [id, …] (1–100), action: read \| update \| exists}`. **The caller and the tenant come from `assertion`, never the body**: it must be a module-call assertion core signed (the `module-call` ring, spec p4/02 C8), unexpired, whose audience is `kn-native://<module>` of a non-withdrawn distribution version declaring a native capability. The principal is the assertion's caller: a route call's user (`caller.sub`), a port call's calling install's service principal (`caller.tenantModule`), and none for a job call, which may ask only `exists`. Core evaluates, in one `TenantTx` of the assertion's tenant as that principal, exactly the decision a `GET` (read) or an empty `PATCH` (update) of each record would get: collection grants, owner scope (spec p2/25), row predicates (spec p2/14); it writes nothing. Answer: `{collectionExists, records: [{id, allowed}]}`; `allowed` is `false` for a record that does not exist and for one the principal cannot read, so the answer never tells them apart. `exists` answers whether each record exists, with no principal. Errors: a bad, expired or foreign assertion is `401`; a body error is `400`. kn-files calls it with `files.core.check-timeout-ms` (platform, 100–10000, default 2000) and treats a timeout or `5xx` as `503 FILES_ACCESS_UNAVAILABLE`, never as allowed. | no | README design call 4: who sees what is core's rule. A native module has no principal token, so it cannot ask the records API as the caller (spec p5/13 C24). Binding the answer to core's own assertion means kn-files can ask only about the caller and tenant of a call core is making to it right now, never an arbitrary user or tenant. |
| C7 | **Read access to the parent is required for every read** (list, get, download link), and update access for create, complete and delete. `FC`'s tenant-wide path (`/api/files/**`, any user of the tenant reads any key) is not built. | yes | R2, R3. |
| C8 | **The upload link is signed for exactly one write.** SigV4 query presign of `PUT /<bucket>/<key>` with the signed headers `content-type: application/octet-stream`, `content-length: <size>`, `x-amz-checksum-sha256: <base64 digest>` and `if-none-match: *`, expiring after `files.upload-url-ttl-seconds`. The store refuses another size, other bytes, or a second write to the key; the stored object's type is always `application/octet-stream`, so the store never hands back a claimed type. | yes | R1, R4 enforced by the store, not trusted to the client. Today's link signed only the content type (`AUC:215-216`), so any size and any bytes could be written, and rewritten until expiry. |
| C9 | **The port `kn-files.attachments` v1** (kn-protocol `schemas/ports/kn-files.attachments.v1.schema.json`), `runtime: native`, `timeoutMs` 10000. Operations `create`, `complete`, `get`, `list`, `download-link`, `delete`, each with the route's input and output as plain JSON objects (the attributes, plus `upload` or `{url, expiresAt}`), and errors `Files.NotFound`, `Files.Forbidden`, `Files.Invalid` (`cause`: the code and pointer), `Files.TooLarge`, `Files.TypeNotAllowed`, `Files.LimitReached`, `Files.StorageFull`, `Files.NotUploaded`, `Files.Unavailable`. The access checks are C6's with the calling install's service principal: a module attaches only to records its own grants may edit (kn-support: its message records). The bytes never cross the port (its cap is 256 KiB, spec p4/07 C13): the module `PUT`s to the upload link itself. | yes (modules) | One mechanism for every caller. Today support wrote bytes straight to S3 inside the worker (`MIS:216-252`). |
| C10 | **One sniffer, one allow-list, checked twice.** At create, `declaredType` must match the allow-list (an early refusal). At completion, kn-files sniffs the first 8 KiB: today's signatures (`ACT`), plus `ftyp` brands (`qt  ` → `video/quicktime`, `heic`/`heix` → `image/heic`, else `video/mp4`), the first zip entry name (`[Content_Types].xml` → the OOXML type named by `declaredType` when it is one, `mimetype` → the ODF type its content names, else `application/zip`), and valid UTF-8 with no NUL and no leading markup (`<`) → `text/plain`, refined to `text/csv` when declared. Anything else is `application/octet-stream`. The sniffed type must match the allow-list, else the upload is refused and removed. The allow-list's schema refuses, at write, any entry matching `text/html`, `application/xhtml+xml`, `image/svg+xml`, `*/xml`, `text/javascript`, `application/javascript`, `text/css`, `application/x-msdownload`, `application/vnd.microsoft.portable-executable`, `application/x-executable`, `application/x-mach-binary` or `*/*` (`422 FILES_TYPE_NEVER_ALLOWED` at the entry). | yes | R8. An allow-list instead of today's three-entry deny-list (`AUC:51-55`); a type that can run in a browser is never allowed, so no "serve as" downgrade is needed (`ACT:serveAs`). |
| C11 | **Cleanup on record delete is kn-files' own stream consumer.** A durable JetStream consumer `kn-files-record-deletes` on `KELTA_RECORDS` (subjects `kelta.record.changed.>`, explicit ack, ack wait 30 s, max deliver 10 with backoff `[1, 5, 30, 120, 600]` s). For a `DELETED` change, in one `TenantTx` of the event's tenant, every row of that parent becomes `DELETING`, with the audit events; the message is acked after commit; the objects are deleted after the ack, and anything left is the sweep's (C12). Other change types are acked with no database work. Idempotent: a repeated event finds no row to change. | no | The brief's "cleanup on record delete through event delivery". Core's fan-out serves `http` installs only; a native module consumes its stream itself (spec p4/05 C5). A record delete's event is published through core's outbox (rule 8), so none is lost. |
| C12 | **The per-tenant sweep** `kn-files.sweep`: a native module job type (spec p4/07 C14, C21), `timeoutSeconds` 300, with a `scheduled-jobs` row `kn-files-sweep` every 15 minutes seeded by kn-files' package. Each run, in its tenant's `TenantTx`s: (1) finish every `DELETING` row (object delete, then row); (2) delete `PENDING` rows older than `files.upload-url-ttl-seconds` + 15 minutes, with their object if any; (3) check up to 500 parents of `STORED` rows, oldest checked first (a `checkedAt` column), with C6's `exists`: a parent that no longer exists, or whose collection no longer exists, has its rows marked `DELETING` (reason `parent-gone`) and finished next run. Every step is bounded per run (500 rows each). | no | The backstop for a delete event that does not name every removed record (a collection deleted, a cascade path), and the two never-finished uploads prod shows today. Design call 7: every sweep is a job type with a seeded schedule. |
| C13 | **Every remote call has a deadline** (rule 8): store calls `files.store.connect-timeout-ms` (platform, default 2000) and `files.store.request-timeout-ms` (default 5000) per call; C6's check `files.core.check-timeout-ms`; the vault read 5 s (spec p5/17 C18); NATS fetches the consumer's ack wait. No retry inside a request; the sweep and the consumer redeliver. A presign is local computation: no remote call. | no | Rule 8. |
| C14 | **The permission `KN_FILES__USE`** ("Attach, list, download and delete files on records you may read or edit"), category `Records`, `setupGrade: false`, granted to every seeded profile by kn-files' `profile-system-permissions`. An admin takes it from a profile to turn attachments off for it. It never widens access: the parent checks always apply. | yes | Spec p4/06 C1: a required route declares a permission. |
| C15 | **The shell component `kn-files.attachments`** (kn-files' module UI, spec p4/08, `registerComponent` with its descriptor; props `collection` and `record`, bound from the record page). It lists the parent's attachments, uploads (the browser computes SHA-256 with WebCrypto, creates, `PUT`s to the link with the given headers, completes), downloads (asks for a link, then navigates to it), and deletes with a confirm. It shows the upload and delete controls only when the create route would not answer `403`; the server decides either way. kn-files' package places it nowhere: an admin places it in the builder, and slice 06's seeded message view is its first use. | yes | README → Definition of done: a module page is a catalog component in a view. Today `UI/components/AttachmentsSection` was hard-wired into the record page. |
| C16 | **kn-edge's `shell` profile gains `{connectOrigins}`**, filled from the platform setting `edge.connect-origins` (origins only, as `edge.image-origins`, spec p2/05 D11; default `[]`), so the shell's `connect-src` can name the store's public origin for the browser's `PUT`. `connect-src 'self' {issuerOrigin} {connectOrigins}`. Downloads are navigations and need no CSP change. | no (operators) | A browser `PUT` to the store is a `connect-src` fetch. A generic origin list, not a kn-files setting read by the edge: the edge reads no module's settings. |
| C17 | **MinIO in a Phase 6 test overlay.** `compose.p6.test.yaml` (`x-kn-phase: 6`) adds MinIO pinned by digest in `distribution.yaml`, a one-shot that creates the bucket, its CORS and a least-privilege key (`s3:PutObject`, `GetObject`, `DeleteObject` on `t/*`), and kn-files' settings and credential through `fixtures.sh` (tmpfs secrets). `compose.p6.yaml` adds kn-files to the split topology. Slice 11 adds the gate overlays. | no | README design call 11: real software, pinned, no internet. |

## 4. Not ported

| What | Why | Evidence |
|---|---|---|
| `GET /api/files/**` (serve any key of the tenant, inline for images and PDF) | Tenant-wide access and inline rendering in the app's origin; replaced by download links per attachment (C7, R9). `files.file-serving` stays `later`. | `FC:36-41`; 0 requests |
| `downloadUrl` injected into every `attachments` resource | A link per list item to everyone who lists; links are asked for one at a time (→ Download). | `AUE` |
| `storageKey` in responses | Internal; never served (→ The attachment). | `AUC:221-226` |
| Uploader-only delete | Delete follows update access to the parent (C7), §5 Q1. | `AUC:335-347` |
| `scan_status` and a virus scanner | Nothing ever scanned (21 of 21 `UNKNOWN`). Support's provider verdict (SES `virusVerdict`) stays support's: slice 05 stores no attachment of a mail that failed it. A scanner is one slice when a tenant needs one; its seam is a status between `PENDING` and `STORED`. | prod; `MIS:116-153` |
| Raw MIME copies of inbound mail | Slice 05 decides whether to keep them. If it does, it stores each as an attachment of its inbound-event record and adds `message/rfc822` to the sniffer and its package's documentation, in its PR. | `MIS:97-100`; 44 rows |
| Notes files, media fields, image transforms | `later` (`README.md` → Not in Phase 6); their seam is this slice's store and presign port. | 0 requests |
| Moving `ModuleBlobs` (module UI bundles) to the store | They stay in Postgres (spec p4/01 C15): small, read through core's index and cache (spec p4/08 C6), and needed before any module is reachable. The `ObjectStore` port is the seam if they outgrow it. | spec p4/08 X6 |
| A tenant's purge of its objects at decommission | Tenant decommission does not purge data yet. The `t/<tenantId>/` prefix makes it one prefix delete in the slice that adds purging. | — |

## 5. Decisions

- **Q1. Who may delete an attachment?** Today only the user who uploaded it (`AUC:335-347`), so
  an admin cannot remove a file a leaver attached, and a module's files cannot be removed by any
  user. *Recommendation:* anyone who may edit the parent record (the same check as attaching), with
  `files.attachment.deleted` in the audit log naming who. **Open for Craig.** The spec and its
  cases are written to the recommendation.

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
| C14 | `F › access › a profile without KN_FILES__USE is 403` | black-box |
| — | `F › access › anonymous is 401` | black-box |
| R4, C4 | `F › limits › a file over the tenant's size limit is 422 ATTACHMENT_TOO_LARGE` | black-box |
| C4 | `F › limits › the platform ceiling caps a larger tenant value` | black-box |
| C4 | `F › limits › the per-record count is 422 ATTACHMENT_LIMIT_REACHED` | black-box |
| R5, C4 | `F › limits › the tenant byte budget is 422 FILES_STORAGE_FULL and a tenant admin cannot raise it` | black-box |
| C10 | `F › types › a declared type outside the allow-list is 422 at create` | black-box |
| R8, C10 | `F › types › bytes that sniff outside the allow-list are refused at completion and removed` | black-box |
| R8, C10 | `F › types › contentType is the sniffed type and declaredType the claim` | black-box |
| C10 | `F › types › the allow-list never takes html, svg or */*` | black-box |
| R9 | `F › download › the link downloads the bytes as an attachment with the encoded name` | black-box |
| R9, C3 | `F › download › the link is on the store's origin, not the platform's` | black-box |
| R12 | `F › download › a link expires` (`files.download-url-ttl-seconds` 10) | black-box |
| — | `F › download › a PENDING attachment has no link` | black-box |
| R11 | `F › delete › delete removes the row and the bytes` | black-box |
| R10, C11 | `F › delete › deleting the record removes its attachments` | black-box |
| C12 | `F › delete › a deleted collection's attachments go by the sweep` | black-box |
| — | every answer is `Cache-Control: no-store` (asserted in each route's first case) | black-box |
| R13, C9 | `kn_files::ports::it::a_module_attaches_to_its_own_record_and_not_to_others` (a test install with grants on one collection) | kn-files integration |
| C9 | `kn_files::ports::it::the_port_maps_every_error` | kn-files integration |
| C6 | `kn_core::internal::record_access::tests::caller_and_tenant_come_from_the_assertion` (a body `tenant` or `user` is `400`) | kn-core |
| C6 | `::a_forged_expired_or_foreign_audience_assertion_is_401` | kn-core |
| C6 | `::missing_and_unreadable_answer_the_same` | kn-core |
| C6 | `::update_is_the_patch_decision` (owner scope, row predicates, collection grant) | kn-core integration |
| C6 | `::a_job_assertion_may_only_ask_exists` | kn-core |
| C6 | `kn_files::access::tests::a_timeout_or_5xx_is_unavailable_never_allowed` | kn-files |
| C3 | `kn_files::settings::tests::a_public_endpoint_on_the_platform_site_is_refused` | kn-files |
| C3, C8 | `kn_files::store::s3::tests::presign_vectors` (AWS SigV4 test-suite vectors; the signed headers of C8) | kn-files |
| C5 | `kn_files::store::tests::the_key_holds_ids_only` | kn-files |
| C10 | `kn_files::sniff::tests::*` (each signature, OOXML and ODF, `ftyp` brands, UTF-8 text, markup is never `text/plain`, unknown is octet-stream) | kn-files |
| C10 | `kn_files::settings::tests::the_allow_list_refuses_never_allowed_types` | kn-files |
| — | `kn_files::names::tests::cleaning` (NFC, path, control, bidi); `::content_disposition_vectors` | kn-files |
| C11 | `kn_files::consumer::it::a_deleted_record_marks_its_rows_deleting_once` (a redelivered event changes nothing) | kn-files integration |
| C11 | `::other_changes_touch_no_table` | kn-files integration |
| C12 | `kn_files::sweep::it::deleting_rows_finish_after_a_crash`, `::expired_pending_go`, `::gone_parents_go`, `::each_step_is_bounded` | kn-files integration |
| — | `kn_files::api::it::a_concurrent_delete_wins_over_complete` | kn-files integration |
| C13 | `kn_files::store::s3::tests::every_call_has_a_deadline` (a stalled stand-in) | kn-files |
| rule 5 | `kn_files::it::no_link_key_or_secret_in_any_log_or_span` | kn-files integration |
| rule 4 | `kn_files::it::rows_are_tenant_scoped` (RLS: another tenant's `TenantTx` sees none) | kn-files integration |
| C1 | the `route_table` snapshot of kn-files; `kn_files::migrate::tests::registers_its_version`; `kn::tests::serve_composes_kn_files` | kn-files, kn |
| C16 | `kn_edge_core::headers::tests::connect_origins_fill_the_shell_profile` | kn-edge |
| C15 | `kn-files/ui` unit tests: `uploads_with_the_given_headers`, `hides_controls_on_403`; `kn-conformance` against kn-files | kn-files |
| C17 | the Phase 6 test stack starts and `F` passes against it | kn-dev |

Every rule from §2 and every change from §3 has a test above.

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
  `ATTACHMENT_NOT_UPLOADED`, `ATTACHMENT_SIZE_MISMATCH`, `ATTACHMENT_NOT_STORED`,
  `FILES_STORE_UNAVAILABLE`, `FILES_ACCESS_UNAVAILABLE`, `FILES_STORE_SAME_SITE`,
  `FILES_TYPE_NEVER_ALLOWED`.
- kn-sdk-rust: no change expected; `kn-module`'s native call verification, settings client and
  vault read are used as kn-observability uses them. A needed SDK change lands in the same PR.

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

`kn-core/crates/kn-core/src/internal/` (C6) and `kn-edge/` (C16) are already listed.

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

Filled in after the reviewer bot's review on this spec's PR.
