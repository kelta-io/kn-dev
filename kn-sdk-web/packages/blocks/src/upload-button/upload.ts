/**
 * The browser's half of a presigned upload (kn-protocol `presigned-upload.v1`, kn-dev spec p4/16
 * G7; a security path). A module route creates the file's row and answers `meta.upload`: one
 * link the file goes to straight, never through core. The block hashes the file, sends only the
 * listed headers, sends no cookie, follows no redirect and sends no referrer, then calls the
 * module's complete route.
 */

/** The headers of `meta.upload.headers` a browser may send: never `Content-Length` or a credential. */
export const UPLOAD_HEADERS: readonly string[] = ['content-type', 'x-amz-checksum-sha256', 'if-none-match'];

export interface UploadLink {
  readonly url: string;
  /** Only the listed headers, names lower case. */
  readonly headers: Readonly<Record<string, string>>;
  /** The largest file the link takes, when the answer says. */
  readonly maxBytes: number | null;
}

/** The facts of the file the create sends, merged into the create's attributes. */
export interface FileFacts {
  readonly name: string;
  readonly size: number;
  readonly declaredType: string;
  readonly sha256: string;
}

function record(value: unknown): Readonly<Record<string, unknown>> {
  return typeof value === 'object' && value !== null && !Array.isArray(value) ? (value as Record<string, unknown>) : {};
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

/**
 * `meta.upload` of a create answer, or null: an absolute `https` URL with no userinfo, method
 * `PUT` (or absent), and of its headers only the listed names with string values.
 */
export function uploadLink(document: unknown): UploadLink | null {
  const upload = record(record(record(document).meta).upload);
  if (typeof upload.url !== 'string') {
    return null;
  }
  let url: URL;
  try {
    url = new URL(upload.url);
  } catch {
    return null;
  }
  if (url.protocol !== 'https:' || url.username !== '' || url.password !== '') {
    return null;
  }
  if (upload.method !== undefined && upload.method !== 'PUT') {
    return null;
  }
  const headers: Record<string, string> = {};
  for (const [name, value] of Object.entries(record(upload.headers))) {
    const lower = name.toLowerCase();
    if (typeof value === 'string' && UPLOAD_HEADERS.includes(lower)) {
      headers[lower] = value;
    }
  }
  const max = upload.maxBytes;
  return {
    url: url.toString(),
    headers,
    maxBytes: typeof max === 'number' && Number.isInteger(max) && max >= 0 ? max : null,
  };
}

/** The exact file `PUT` to the link with only its headers, no cookie, no redirect, no referrer. */
export async function putFile(link: UploadLink, file: Blob, fetchFn: typeof fetch = fetch): Promise<boolean> {
  try {
    const answer = await fetchFn(link.url, {
      method: 'PUT',
      body: file,
      headers: link.headers,
      credentials: 'omit',
      redirect: 'error',
      referrerPolicy: 'no-referrer',
      cache: 'no-store',
    });
    return answer.ok;
  } catch {
    return false;
  }
}
