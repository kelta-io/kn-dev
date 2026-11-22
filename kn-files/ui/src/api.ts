// kn-files' module routes (kn-dev spec p6/04 C7, §1 Routes), called through `useApi().moduleRoute`
// (spec p4/14 C15), and the upload itself, a `PUT` straight to the store's presigned link (C8,
// C15). Every value read here is shown as text by the component.
import type { ApiClient, ModuleRouteMethod } from '@kn/sdk';

export const MODULE_ID = 'kn-files';
const MEDIA_TYPE = 'application/vnd.api+json';

/** The largest file the browser hashes: WebCrypto holds the whole file in memory (C15, N3). */
export const MAX_BROWSER_BYTES = 2 * 1024 ** 3;

/** The headers of `meta.upload.headers` a browser may send (C15, N1): never `Content-Length`. */
const UPLOAD_HEADERS = ['content-type', 'x-amz-checksum-sha256', 'if-none-match'] as const;

/** At most this many list pages are followed (100 rows each; the per-record limit is ≤ 1000). */
const MAX_PAGES = 10;

export type Json = Readonly<Record<string, unknown>>;

export const isObject = (value: unknown): value is Json =>
  typeof value === 'object' && value !== null && !Array.isArray(value);
const record = (value: unknown): Json => (isObject(value) ? value : {});
const list = (value: unknown): readonly unknown[] => (Array.isArray(value) ? value : []);
const text = (value: unknown): string => (typeof value === 'string' ? value : '');
const textOrNull = (value: unknown): string | null => (typeof value === 'string' ? value : null);

export type AttachmentStatus = 'PENDING' | 'STORED' | 'DELETING';

export interface AttachmentRow {
  readonly id: string;
  readonly name: string;
  readonly size: number;
  readonly contentType: string | null;
  readonly status: AttachmentStatus | null;
  readonly createdAt: string;
  readonly storedAt: string | null;
}

export interface UploadLink {
  readonly url: string;
  /** Only the headers a browser sends, as `meta.upload.headers` names them. */
  readonly headers: Readonly<Record<string, string>>;
}

/** What a call answered: a value, or the answer's status and first error. */
export type Answer<T> =
  | { readonly kind: 'ok'; readonly value: T }
  | {
      readonly kind: 'failed';
      /** The answer's HTTP status (0 when the call threw). */
      readonly status: number;
      readonly code: string | undefined;
      readonly detail: string | undefined;
    };

/** The code that hides the upload and delete controls (§1 Routes → Access). */
export const NOT_EDITABLE = 'ATTACHMENT_PARENT_NOT_EDITABLE';

/** True when `answer` is the `403` of a parent the caller may read but not update. */
export const notEditable = (answer: Answer<unknown>): boolean =>
  answer.kind === 'failed' && answer.status === 403 && answer.code === NOT_EDITABLE;

/** `value` when it is an absolute `http` or `https` URL, else undefined: the only links followed. */
export function webUrl(value: unknown): string | undefined {
  if (typeof value !== 'string') {
    return undefined;
  }
  try {
    const url = new URL(value);
    return url.protocol === 'https:' || url.protocol === 'http:' ? url.href : undefined;
  } catch {
    return undefined;
  }
}

function status(value: unknown): AttachmentStatus | null {
  return value === 'PENDING' || value === 'STORED' || value === 'DELETING' ? value : null;
}

function attachmentRow(resource: unknown): AttachmentRow | undefined {
  const value = record(resource);
  const id = text(value.id);
  if (id === '' || value.type !== 'attachments') {
    return undefined;
  }
  const attributes = record(value.attributes);
  const size = attributes.size;
  return {
    id,
    name: text(attributes.name),
    size: typeof size === 'number' && Number.isFinite(size) ? size : 0,
    contentType: textOrNull(attributes.contentType),
    status: status(attributes.status),
    createdAt: text(attributes.createdAt),
    storedAt: textOrNull(attributes.storedAt),
  };
}

function failed(status: number, document: Json): Answer<never> {
  const first = record(list(document.errors)[0]);
  const code = typeof first.code === 'string' ? first.code : undefined;
  const detail = typeof first.detail === 'string' ? first.detail : undefined;
  return { kind: 'failed', status, code, detail };
}

/** One call to a kn-files route below `/{slug}/modules/kn-files`. */
export async function call(
  api: ApiClient,
  method: ModuleRouteMethod,
  path: string,
  options: {
    readonly query?: ReadonlyArray<readonly [string, string]>;
    readonly body?: Json;
    readonly signal?: AbortSignal | undefined;
  } = {},
): Promise<Answer<Json>> {
  let answer: Awaited<ReturnType<ApiClient['moduleRoute']>>;
  try {
    answer = await api.moduleRoute({
      method,
      path: `/${api.slug}/modules/${MODULE_ID}${path}`,
      query: options.query ?? [],
      headers: options.body === undefined ? { accept: MEDIA_TYPE } : { accept: MEDIA_TYPE, 'content-type': MEDIA_TYPE },
      ...(options.body === undefined ? {} : { body: JSON.stringify(options.body) }),
      ...(options.signal === undefined ? {} : { signal: options.signal }),
    });
  } catch {
    return { kind: 'failed', status: 0, code: undefined, detail: undefined };
  }
  let document: Json = {};
  try {
    document = answer.body.byteLength === 0 ? {} : record(JSON.parse(new TextDecoder().decode(answer.body)));
  } catch {
    document = {};
  }
  return answer.status >= 200 && answer.status < 300
    ? { kind: 'ok', value: document }
    : failed(answer.status, document);
}

/** The query of a `links.next` link, which the module builds from its own route's path. */
function nextQuery(document: Json): ReadonlyArray<readonly [string, string]> | undefined {
  const next = record(document.links).next;
  if (typeof next !== 'string') {
    return undefined;
  }
  const at = next.indexOf('?');
  return at < 0 ? undefined : [...new URLSearchParams(next.slice(at + 1)).entries()];
}

/** The parent's stored attachments, newest first, every page (bounded by `MAX_PAGES`). */
export async function listAttachments(
  api: ApiClient,
  collection: string,
  recordId: string,
  signal?: AbortSignal,
): Promise<Answer<readonly AttachmentRow[]>> {
  const rows: AttachmentRow[] = [];
  let query: ReadonlyArray<readonly [string, string]> | undefined = [
    ['filter[collection]', collection],
    ['filter[record]', recordId],
    ['page[size]', '100'],
  ];
  for (let page = 0; page < MAX_PAGES && query !== undefined; page++) {
    const answer = await call(api, 'GET', '/attachments', { query, signal });
    if (answer.kind !== 'ok') {
      return answer;
    }
    for (const resource of list(answer.value.data)) {
      const row = attachmentRow(resource);
      if (row !== undefined) {
        rows.push(row);
      }
    }
    query = nextQuery(answer.value);
  }
  return { kind: 'ok', value: rows };
}

/** The type the file is declared as: its `type` lower case without parameters, else octet-stream. */
export function declaredType(file: Blob): string {
  const type = (file.type.split(';')[0] ?? '').trim().toLowerCase();
  return type === '' ? 'application/octet-stream' : type;
}

/** The file's SHA-256 as 64 lower-case hexadecimal digits (WebCrypto). */
export async function sha256Hex(file: Blob): Promise<string> {
  const digest = await crypto.subtle.digest('SHA-256', new Uint8Array(await file.arrayBuffer()));
  return [...new Uint8Array(digest)].map((byte) => byte.toString(16).padStart(2, '0')).join('');
}

/** `meta.upload` of a create answer: its link and the headers a browser may send. */
function uploadLink(document: Json): UploadLink | undefined {
  const upload = record(record(document.meta).upload);
  const url = webUrl(upload.url);
  if (url === undefined) {
    return undefined;
  }
  const headers: Record<string, string> = {};
  for (const [name, value] of Object.entries(record(upload.headers))) {
    if (typeof value === 'string' && (UPLOAD_HEADERS as readonly string[]).includes(name.toLowerCase())) {
      headers[name] = value;
    }
  }
  return { url, headers };
}

/** Creates the `PENDING` attachment (§1 Create) and answers its id and upload link. */
export async function createAttachment(
  api: ApiClient,
  attributes: {
    readonly collection: string;
    readonly record: string;
    readonly name: string;
    readonly size: number;
    readonly declaredType: string;
    readonly sha256: string;
  },
): Promise<Answer<{ readonly id: string; readonly upload: UploadLink }>> {
  const answer = await call(api, 'POST', '/attachments', { body: { data: { type: 'attachments', attributes } } });
  if (answer.kind !== 'ok') {
    return answer;
  }
  const id = text(record(answer.value.data).id);
  const upload = uploadLink(answer.value);
  return id === '' || upload === undefined
    ? { kind: 'failed', status: 0, code: undefined, detail: undefined }
    : { kind: 'ok', value: { id, upload } };
}

/**
 * The upload: the exact file `PUT` to the presigned link with the three headers it names and no
 * cookie (C15). A browser sets `Content-Length` itself from the body.
 */
export async function putFile(upload: UploadLink, file: Blob): Promise<boolean> {
  try {
    const answer = await fetch(upload.url, {
      method: 'PUT',
      body: file,
      headers: upload.headers,
      credentials: 'omit',
    });
    return answer.ok;
  } catch {
    return false;
  }
}

/** Completes the upload (§1 Complete): the `STORED` attachment. */
export async function completeAttachment(api: ApiClient, id: string): Promise<Answer<Json>> {
  return call(api, 'POST', `/attachments/${encodeURIComponent(id)}/completions`);
}

/** A download link (§1 Download): its `url`, when it is a web URL. */
export async function downloadLink(api: ApiClient, id: string): Promise<Answer<string>> {
  const answer = await call(api, 'POST', `/attachments/${encodeURIComponent(id)}/download-links`);
  if (answer.kind !== 'ok') {
    return answer;
  }
  const url = webUrl(record(record(answer.value.data).attributes).url);
  return url === undefined
    ? { kind: 'failed', status: 0, code: undefined, detail: undefined }
    : { kind: 'ok', value: url };
}

/** Deletes the attachment (§1 Delete). */
export async function deleteAttachment(api: ApiClient, id: string): Promise<Answer<Json>> {
  return call(api, 'DELETE', `/attachments/${encodeURIComponent(id)}`);
}

/** A byte count as text: B, KB, MB or GB (1024-based), one decimal above bytes. */
export function formatSize(bytes: number): string {
  const units = ['KB', 'MB', 'GB'] as const;
  if (bytes < 1024) {
    return `${bytes} B`;
  }
  let value = bytes / 1024;
  let unit = 0;
  while (value >= 1024 && unit < units.length - 1) {
    value /= 1024;
    unit++;
  }
  return `${value.toFixed(1)} ${units[unit]}`;
}
