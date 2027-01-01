/**
 * The web host's side of the effects (kn-dev spec p2/46 R16, R43, R44, R60; a security path):
 * which effect reaches which host capability. The core has already applied the URL policy (R44);
 * the host repeats the checks it owns where the effect happens: an `http` path stays
 * workspace-relative under `/api/` or `/modules/`, an `openExternal` URL is `http`, `https`,
 * `mailto` or `tel`. Credentials are the host's (R43): no effect carries one.
 */
import type { AnswerResult, CoreEffect, HttpEffect } from '../types.ts';
import type { ScanRequest, ScanResult } from './scanner.ts';

export { type ScanRequest, type ScanResult, scannerAvailable, webScan } from './scanner.ts';

import { type InkRequest, inkAllowed, renderInk } from './ink.ts';

/** What a web host provides. Every member is the host's own implementation. */
/**
 * How a `routeQuery` effect changes the address: a drawer's (kn-dev spec p8/28 R13), or a report
 * page's `parameters` (kn-dev spec p11/02 R34).
 */
export type RouteHistory = 'replace' | 'push' | 'pop' | 'parameters';

export interface Host {
  /** Sends a request to `/{slug}` + `effect.path` on the host's origin; resolves its answer. */
  http(effect: HttpEffect, signal: AbortSignal): Promise<AnswerResult>;
  navigate(route: string, params: Readonly<Record<string, string>>, replace: boolean): void;
  openExternal(url: string, newTab: boolean, replace: boolean): void;
  toast(severity: string, text: string): void;
  /** Asks the user; resolves true for yes. Rejects when `signal` aborts. */
  confirm(prompt: unknown, signal: AbortSignal): Promise<boolean>;
  realtimeSend(frame: unknown): void;
  signedOut(): void;
  /**
   * Opens the device's file chooser (the user's gesture asked for it); resolves the files chosen,
   * none on a cancel. A host without one answers every `files.pick` with no files.
   */
  pickFiles?(accept: string | undefined, multiple: boolean, signal: AbortSignal): Promise<readonly File[]>;
  /**
   * `GET`s a file through the host's client, no more than `maxBytes`, and saves it on the device;
   * resolves the answer as a request's. `effect.path` is a module route's (workspace-relative under
   * `/modules/`) or, with `query` and `accept`, a list's export or a bulk job's results under `/api/`
   * (kn-dev spec p8/26 R26: {@link saveAllowed}). A host without one answers `network`.
   */
  saveFile?(effect: FilesSaveEffect, signal: AbortSignal): Promise<AnswerResult>;
  /** Sends a presigned upload. Absent: `sendUpload`, the policy's own `fetch`. */
  upload?(
    url: string,
    headers: Readonly<Record<string, string>>,
    body: Blob,
    signal: AbortSignal,
  ): Promise<AnswerResult>;
  /**
   * The `Ink` port (p2/45 R3): a PNG of a signature's strokes or typed text. Absent: `renderInk`,
   * a detached canvas. The web host always offers `ink`.
   */
  renderInk?(request: InkRequest, signal: AbortSignal): Promise<Blob>;
  /** Moves focus to `node`'s control, or to its field `field`. */
  focus?(node: string, field: string | undefined): void;
  /** Draws the workspace's look whole (R50). */
  applyTheme?(resolved: unknown): void;
  /** A preview session's action that did not run (p2/35 R15). */
  inert?(session: string, action: string): void;
  /**
   * A list's state changed: the session's address query is now `query` (kn-dev spec p8/34 R2). A
   * host with no address bar omits it. With `history` (kn-dev spec p8/28 R13) the effect is a
   * drawer's: `query` holds only `panel` and `panelValue`, which the host changes (every other
   * parameter stays) by `push` (a new entry), `pop` (back when the entry is the drawer's own, else
   * a replace) or `replace`. `parameters` is a report page's: `query` holds its `p.<key>`
   * parameters, which replace every `p.` parameter of the address in one new entry.
   */
  routeQuery?(session: string, query: Readonly<Record<string, string>>, history?: RouteHistory): void;
  /**
   * A record action the host runs itself (`kn.record-detail`'s `action {key}`, R25): its own dialog
   * for the record as read. The web's detail opens its actions in the block, so the web omits it.
   */
  recordAction?(session: string, node: string, key: string, record: Readonly<Record<string, unknown>>): void;
  /**
   * Begins a report no one has saved, in the host's report builder (`report.build`, kn-dev spec p11/07
   * R12): `leftOut` is what the list had and the report does not, to be said first. A host without a
   * builder omits it, and does not name the capability `report-builder`.
   */
  buildReport?(definition: Readonly<Record<string, unknown>>, leftOut: readonly string[]): void;
  /**
   * The `Scanner` port (kn-dev spec p2/45 R1): reads one code, `null` on a cancel. Offer
   * `scanner` in the context's capabilities only with it (the web's: `webScan`, where
   * `scannerAvailable()`).
   */
  scan?(request: ScanRequest, signal: AbortSignal): Promise<ScanResult | null>;
  /**
   * The device's location, once (`location.locate`, kn-dev spec p2/45 R2): offered only with the
   * `location` capability; the user's gesture asked for it. A host without one answers
   * `unavailable`. See `geolocationLocate` for the browser's.
   */
  locate?(request: LocateRequest, signal: AbortSignal): Promise<Located>;
}

/** A `location.locate` request (kn-dev spec p2/45 R2). */
export interface LocateRequest {
  readonly accuracy: 'coarse' | 'fine';
  readonly timeoutMs: number;
}

/** A `location.locate` answer: a position, or why there is none. */
export type Located =
  | { readonly latitude: number; readonly longitude: number; readonly accuracyMeters: number }
  | { readonly refused: 'denied' | 'unavailable' | 'timeout' };

/** The longest a locate waits, whatever the request asks. */
const LOCATE_MAX_MS = 10_000;

/**
 * The browser's `locate`, over `navigator.geolocation`: one position, no watch, never one older
 * than a minute, and at most `timeoutMs` (capped at 10 s). The browser's own permission prompt is
 * the user's consent; a refusal is `denied`.
 */
export function geolocationLocate(geolocation: Geolocation): NonNullable<Host['locate']> {
  return (request, signal) =>
    new Promise<Located>((resolve) => {
      const wait = Math.min(Math.max(request.timeoutMs, 1), LOCATE_MAX_MS);
      let done = false;
      const finish = (located: Located) => {
        if (done) return;
        done = true;
        clearTimeout(timer);
        signal.removeEventListener('abort', aborted);
        resolve(located);
      };
      const aborted = () => finish({ refused: 'unavailable' });
      const timer = setTimeout(() => finish({ refused: 'timeout' }), wait);
      signal.addEventListener('abort', aborted);
      if (signal.aborted) {
        aborted();
        return;
      }
      geolocation.getCurrentPosition(
        ({ coords }) =>
          finish(
            Number.isFinite(coords.latitude) && Number.isFinite(coords.longitude)
              ? { latitude: coords.latitude, longitude: coords.longitude, accuracyMeters: coords.accuracy }
              : { refused: 'unavailable' },
          ),
        (error) => finish({ refused: error.code === 1 ? 'denied' : error.code === 3 ? 'timeout' : 'unavailable' }),
        { enableHighAccuracy: request.accuracy === 'fine', timeout: wait, maximumAge: 60_000 },
      );
    });
}

/** A `files.save` effect (p4/16 G9). */
export interface FilesSaveEffect {
  readonly kind: 'files.save';
  readonly id: string;
  readonly path: string;
  readonly name: string;
  readonly maxBytes: number;
  readonly timeoutMs: number;
  /** An `/api/…` file: the request's query pairs, in order. */
  readonly query?: ReadonlyArray<readonly [string, string]>;
  /** An `/api/…` file: the one media type asked for, `Accept` and required of the answer. */
  readonly accept?: string;
}

/**
 * The workspace files `files.save` may read besides a module route's, each with its types: a list's
 * export and a bulk job's results (spec p8/26 R26), and the caller's own report file (p11/05 R27).
 */
const API_FILES: ReadonlyArray<readonly [RegExp, readonly string[]]> = [
  [/^\/api\/(?:[A-Za-z][A-Za-z0-9_-]*\/_export|bulk-jobs\/[A-Za-z0-9_-]+\/results)$/, ['text/csv', 'application/json']],
  [
    /^\/api\/report-files\/[A-Za-z0-9_-]+\/content$/,
    ['application/pdf', 'application/vnd.openxmlformats-officedocument.spreadsheetml.sheet', 'text/csv'],
  ],
];

/**
 * Whether `files.save` of `effect` may reach the host: a module route's file (`/modules/…`), or an
 * `/api/…` file of `API_FILES` asked for as one of its types, with its query pairs. Anything else
 * under `/api/` is refused.
 */
export function saveAllowed(effect: FilesSaveEffect): boolean {
  if (!pathAllowed(effect.path)) return false;
  if (effect.path.startsWith('/modules/')) return true;
  return (
    API_FILES.some(([path, types]) => path.test(effect.path) && types.includes(effect.accept ?? '')) &&
    (effect.query ?? []).every(
      (pair) => Array.isArray(pair) && pair.length === 2 && pair.every((v) => typeof v === 'string'),
    )
  );
}

/**
 * The files a pick answered, by their opaque handles `f<n>` (R9): the bytes stay in the host,
 * and an `upload` names its file by handle. One table per driver.
 */
export class FileTable {
  private next = 1;
  private readonly files = new Map<string, File>();

  put(file: File): string {
    const handle = `f${this.next++}`;
    this.files.set(handle, file);
    return handle;
  }

  get(handle: string): File | undefined {
    return this.files.get(handle);
  }

  clear(): void {
    this.files.clear();
  }
}

/** The headers an upload may carry (p2/45 R4), lower case. */
const UPLOAD_HEADERS = new Set(['content-type', 'x-amz-checksum-sha256', 'if-none-match']);

/**
 * Whether the host sends a presigned upload: an `https` URL with a host and no user info, and
 * only the link's headers. The core has already checked its origin against
 * `edge.connect-origins` (R44).
 */
export function uploadAllowed(url: string, headers: Readonly<Record<string, string>>): boolean {
  let parsed: URL;
  try {
    parsed = new URL(url);
  } catch {
    return false;
  }
  if (parsed.protocol !== 'https:' || parsed.hostname === '' || parsed.username !== '' || parsed.password !== '') {
    return false;
  }
  return Object.keys(headers).every((name) => UPLOAD_HEADERS.has(name.toLowerCase()));
}

/** The answer headers the core reads (core-input.v1). */
function answerHeaders(response: Response): Record<string, string> {
  const headers: Record<string, string> = {};
  for (const name of ['ETag', 'Location', 'Content-Type'] as const) {
    const value = response.headers.get(name);
    if (value !== null) headers[name] = value;
  }
  return headers;
}

/**
 * Sends a presigned upload: a `PUT` with no credential, no redirect and no referrer, so nothing of
 * the workspace's reaches the store. Its `401` is the store's, never a sign-out.
 */
export async function sendUpload(
  url: string,
  headers: Readonly<Record<string, string>>,
  body: Blob,
  signal: AbortSignal,
): Promise<AnswerResult> {
  const response = await fetch(url, {
    method: 'PUT',
    headers,
    body,
    credentials: 'omit',
    redirect: 'error',
    referrerPolicy: 'no-referrer',
    mode: 'cors',
    cache: 'no-store',
    signal,
  });
  const result: { status: number; headers: Record<string, string>; body?: unknown } = {
    status: response.status,
    headers: answerHeaders(response),
  };
  const text = await response.text();
  if (text !== '' && (response.headers.get('Content-Type') ?? '').includes('json')) {
    try {
      result.body = JSON.parse(text);
    } catch {
      // A store's error document that is not JSON: the status says enough.
    }
  }
  return result as AnswerResult;
}

async function sha256(file: File): Promise<string> {
  const digest = await crypto.subtle.digest('SHA-256', await file.arrayBuffer());
  return Array.from(new Uint8Array(digest), (byte) => byte.toString(16).padStart(2, '0')).join('');
}

async function pick(
  host: Host,
  files: FileTable,
  effect: { accept?: string; multiple?: boolean; digest?: string },
  signal: AbortSignal,
): Promise<AnswerResult> {
  const chosen =
    host.pickFiles === undefined ? [] : await host.pickFiles(effect.accept, effect.multiple === true, signal);
  const answered = [];
  for (const file of effect.multiple === true ? chosen : chosen.slice(0, 1)) {
    const entry: { file: string; name: string; type: string; size: number; sha256?: string } = {
      file: files.put(file),
      name: file.name,
      type: file.type,
      size: file.size,
    };
    if (effect.digest === 'sha256') entry.sha256 = await sha256(file);
    answered.push(entry);
  }
  return { files: answered } as AnswerResult;
}

/** An `ink.render`: the PNG joins the file table, and the core gets its handle and digest. */
async function ink(host: Host, files: FileTable, request: InkRequest, signal: AbortSignal): Promise<AnswerResult> {
  if (!inkAllowed(request)) return { files: [] } as AnswerResult;
  const blob = await (host.renderInk ?? renderInk)(request, signal);
  if (signal.aborted || blob.type !== 'image/png' || blob.size === 0) return { files: [] } as AnswerResult;
  const file = new File([blob], 'signature.png', { type: 'image/png' });
  return {
    files: [{ file: files.put(file), name: file.name, type: file.type, size: file.size, sha256: await sha256(file) }],
  } as AnswerResult;
}

const SAFE_PATH = /^\/(?:api|modules)\/[^?#\\\s]*$/;

/** Whether the host sends `path`: the core's rule again, before `fetch`. */
export function pathAllowed(path: string): boolean {
  if (!SAFE_PATH.test(path) || path.startsWith('//')) return false;
  const lower = path.toLowerCase();
  if (lower.includes('%2f') || lower.includes('%5c')) return false;
  return path.split('/').every((segment) => {
    const decoded = segment.toLowerCase().replaceAll('%2e', '.');
    return decoded !== '.' && decoded !== '..';
  });
}

/** Whether `openExternal` may open `url`. */
export function externalAllowed(url: string): boolean {
  let parsed: URL;
  try {
    parsed = new URL(url);
  } catch {
    return false;
  }
  switch (parsed.protocol) {
    case 'http:':
    case 'https:':
      return parsed.hostname !== '' && parsed.username === '' && parsed.password === '';
    case 'mailto:':
    case 'tel:':
      return parsed.pathname !== '';
    default:
      return false;
  }
}

/** One effect that answers later: what the driver awaits. */
export interface Pending {
  readonly id: string;
  readonly answer: Promise<AnswerResult>;
}

/**
 * Carries out one effect that is not the driver's own (`timer` and `cancel` are). Answers a
 * `Pending` for an effect that answers, `null` otherwise; an effect it does not know is dropped
 * (`files.capture` and `files.share` are not offered by this host, so the core never asks for
 * them; `scanner.scan` is where `BarcodeDetector` exists, `location.locate` where the browser has
 * geolocation, and `ink.render` always, p2/45 R1–R3).
 */
export function execute(
  host: Host,
  effect: CoreEffect,
  signal: AbortSignal,
  files: FileTable = new FileTable(),
): Pending | null {
  const failed = (): AnswerResult => ({ failure: signal.aborted ? 'cancelled' : 'network' });
  switch (effect.kind) {
    case 'http': {
      const http = effect as HttpEffect;
      const answer = pathAllowed(http.path)
        ? host.http(http, signal).catch(failed)
        : Promise.resolve<AnswerResult>({ failure: 'network' });
      return { id: http.id, answer };
    }
    case 'upload': {
      const upload = effect as { id: string; url: string; headers: Record<string, string>; file: string };
      const file = files.get(upload.file);
      const send = host.upload ?? sendUpload;
      const answer =
        file !== undefined && uploadAllowed(upload.url, upload.headers)
          ? send(upload.url, upload.headers, file, signal).catch(failed)
          : Promise.resolve<AnswerResult>({ failure: 'network' });
      return { id: upload.id, answer };
    }
    case 'files.pick': {
      const request = effect as { id: string; accept?: string; multiple?: boolean; digest?: string };
      const answer = pick(host, files, request, signal).catch((): AnswerResult => ({ files: [] }) as AnswerResult);
      return { id: request.id, answer };
    }
    case 'ink.render': {
      const request = effect as unknown as InkRequest & { readonly id: string };
      const answer = ink(host, files, request, signal).catch((): AnswerResult => ({ files: [] }) as AnswerResult);
      return { id: request.id, answer };
    }
    case 'files.save': {
      const save = effect as unknown as FilesSaveEffect;
      const answer =
        host.saveFile !== undefined && saveAllowed(save)
          ? host.saveFile(save, signal).catch(failed)
          : Promise.resolve<AnswerResult>({ failure: 'network' });
      return { id: save.id, answer };
    }
    case 'location.locate': {
      const locate = effect as unknown as { id: string; accuracy?: string; timeoutMs?: number };
      const request: LocateRequest = {
        accuracy: locate.accuracy === 'fine' ? 'fine' : 'coarse',
        timeoutMs: typeof locate.timeoutMs === 'number' ? locate.timeoutMs : LOCATE_MAX_MS,
      };
      const unavailable: Located = { refused: 'unavailable' };
      const answer = (host.locate === undefined ? Promise.resolve(unavailable) : host.locate(request, signal))
        .catch(() => unavailable)
        .then((value) => ({ value }) as AnswerResult);
      return { id: locate.id, answer };
    }
    case 'focus': {
      const focus = effect as { node: string; field?: string };
      host.focus?.(focus.node, focus.field);
      return null;
    }
    case 'theme.apply':
      host.applyTheme?.((effect as { resolved: unknown }).resolved);
      return null;
    case 'inert': {
      const inert = effect as { session: string; action: string };
      host.inert?.(inert.session, inert.action);
      return null;
    }
    case 'routeQuery': {
      const written = effect as unknown as { session: string; query: Record<string, string>; history?: RouteHistory };
      if (written.history === undefined) host.routeQuery?.(written.session, written.query);
      else host.routeQuery?.(written.session, written.query, written.history);
      return null;
    }
    case 'recordAction': {
      const run = effect as { session: string; node: string; key: string; record: Readonly<Record<string, unknown>> };
      host.recordAction?.(run.session, run.node, run.key, run.record);
      return null;
    }
    case 'report.build': {
      const built = effect as unknown as { definition: Readonly<Record<string, unknown>>; leftOut: readonly string[] };
      host.buildReport?.(built.definition, built.leftOut);
      return null;
    }
    case 'scanner.scan': {
      const scan = effect as unknown as ScanRequest & { readonly id: string };
      const cancelled = (): AnswerResult => ({ value: null }) as AnswerResult;
      const answer =
        host.scan === undefined
          ? Promise.resolve(cancelled())
          : host
              .scan(
                {
                  formats: scan.formats ?? [],
                  prompt: scan.prompt ?? '',
                  cancelLabel: scan.cancelLabel ?? '',
                  viewfinderText: scan.viewfinderText ?? '',
                },
                signal,
              )
              .then((value): AnswerResult => ({ value }) as AnswerResult)
              .catch(cancelled);
      return { id: scan.id, answer };
    }
    case 'confirm': {
      const confirm = effect as { readonly id: string; readonly prompt: unknown };
      const answer = host
        .confirm(confirm.prompt, signal)
        .then((confirmed): AnswerResult => ({ confirmed }))
        .catch((): AnswerResult => ({ confirmed: false }));
      return { id: confirm.id, answer };
    }
    case 'navigate': {
      const go = effect as { route: string; params: Record<string, string>; replace: boolean };
      host.navigate(go.route, go.params, go.replace);
      return null;
    }
    case 'openExternal': {
      const open = effect as { url: string; newTab: boolean; replace: boolean };
      if (externalAllowed(open.url)) host.openExternal(open.url, open.newTab, open.replace);
      return null;
    }
    case 'toast': {
      const toast = effect as { severity: string; text: string };
      host.toast(toast.severity, toast.text);
      return null;
    }
    case 'realtime.send':
      host.realtimeSend((effect as { frame: unknown }).frame);
      return null;
    case 'signedOut':
      host.signedOut();
      return null;
    default:
      return null;
  }
}
