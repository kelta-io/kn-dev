// The workspace's shared core (kn-dev spec p2/46 R16, R36, R57): one `UiCore` per signed-in
// workspace, compiled as soon as the shell is ready, with its web host. Every view, route page and
// slot view of the workspace opens its session here. The host is the shell's: the workspace's
// client for `http`, the router for `navigate`, the toaster, one confirm dialog at a time, and the
// tab's realtime socket through `realtime/coreBridge.ts`.
import { clientHttp, UploadPickContext, useBlocks } from '@kn/blocks';
import { CoreRuntimeContext } from '@kn/blocks/view-runtime';
import blocksCompiled from '@kn/blocks/view-runtime/compiled.json' with { type: 'json' };
import { type ApiClient, ApiError, type ApiPath } from '@kn/sdk';
import { primeCollectionSchemas, useApi } from '@kn/sdk/react';
import { Button, Dialog, type ToastTone, toast } from '@kn/ui';
import {
  type AnswerResult,
  CoreRuntime,
  type FilesSaveEffect,
  geolocationLocate,
  type Host,
  intlLocale,
  loadUiCore,
  scannerAvailable,
  webScan,
} from '@kn/ui-core';
import { useQueryClient } from '@tanstack/react-query';
import { type ReactNode, useCallback, useEffect, useRef, useState } from 'react';
import { lazyWithReload } from '../boot/chunk.ts';
import type { PrincipalPermissions } from '../boot/loads.ts';
import { bridgeCoreRealtime } from '../realtime/coreBridge.ts';
import { useRealtimeRegistry, useViewWatch } from '../realtime/provider.tsx';
import { useShell } from '../shell/context.tsx';
import shellCompiled from './compiled.json' with { type: 'json' };
import { CORE_WASM } from './coreWasm.ts';

const TONES: Readonly<Record<string, ToastTone>> = {
  info: 'neutral',
  success: 'success',
  warning: 'neutral',
  error: 'danger',
};

/** `calendar.week-start` (kn-dev spec p2/43 R8), 1–7; anything else is Monday. */
function weekStart(value: unknown): number {
  return typeof value === 'number' && Number.isInteger(value) && value >= 1 && value <= 7 ? value : 1;
}

/** `context.seed` (kn-dev spec p8/32 R17): 32 hex digits, so this core's idempotency keys are its own. */
function randomSeed(): string {
  return Array.from(crypto.getRandomValues(new Uint8Array(16)), (byte) => byte.toString(16).padStart(2, '0')).join('');
}

function deviceZone(): string {
  return Intl.DateTimeFormat().resolvedOptions().timeZone;
}

/**
 * The locale the core formats in (kn-dev spec p8/14 R29, C3): the principal's `locale` (the
 * user's, else the tenant default), and the browser's only when it is null.
 */
export function runtimeLocale(principal: { readonly locale?: string | null }): string {
  if (typeof principal.locale === 'string' && principal.locale !== '') {
    try {
      // A tag Intl cannot read falls back to the browser's, never a broken formatter.
      return Intl.getCanonicalLocales(principal.locale)[0] ?? principal.locale;
    } catch {
      // fall through
    }
  }
  return typeof navigator === 'undefined' ? 'en' : navigator.language;
}

interface Prompt {
  readonly testId: string;
  readonly title: string;
  readonly name: string;
  readonly confirm: string;
  readonly cancel: string;
}

interface Asked {
  readonly prompt: Prompt;
  answer(yes: boolean): void;
}

/** The browser's file chooser, from a detached input (the click that asked is the gesture). */
function chooseFiles(accept: string | undefined, multiple: boolean, signal: AbortSignal): Promise<readonly File[]> {
  return new Promise((resolve) => {
    const input = document.createElement('input');
    input.type = 'file';
    if (accept !== undefined && accept !== '') input.accept = accept;
    input.multiple = multiple;
    signal.addEventListener('abort', () => resolve([]), { once: true });
    input.addEventListener('change', () => resolve(Array.from(input.files ?? [])), { once: true });
    input.addEventListener('cancel', () => resolve([]), { once: true });
    input.click();
  });
}

function fileNameOf(disposition: string | null, fallback: string): string {
  const star = disposition?.match(/filename\*=(?:UTF-8'')?([^;]+)/i)?.[1];
  const plain = disposition?.match(/filename="?([^";]+)"?/i)?.[1];
  const raw = star === undefined ? plain : decodeURIComponent(star);
  // Separators and control characters never name a saved file.
  const name = raw?.replace(/[\\/\p{Cc}]/gu, '').trim();
  return name === undefined || name === '' ? fallback : name;
}

function saveBytes(bytes: ArrayBuffer, type: string, name: string): void {
  const url = URL.createObjectURL(new Blob([bytes], { type }));
  const link = document.createElement('a');
  link.href = url;
  link.download = name;
  link.rel = 'noopener';
  document.body.append(link);
  try {
    link.click();
  } finally {
    link.remove();
    URL.revokeObjectURL(url);
  }
}

/**
 * A list's export or a bulk job's results (kn-dev spec p8/26 R26): `GET` the `/api/…` path with the
 * effect's query and `Accept`, through the client's own token and timeout, and save the body named
 * by `Content-Disposition`, else `effect.name`. An error answer is the JSON:API errors, as a
 * request's; the file's bytes never reach the core.
 */
async function saveApiFile(client: ApiClient, effect: FilesSaveEffect, signal: AbortSignal): Promise<AnswerResult> {
  try {
    const file = await client.download(effect.path as ApiPath, {
      accept: effect.accept ?? 'application/octet-stream',
      query: effect.query ?? [],
      signal,
    });
    if (file.blob.size > effect.maxBytes) return { failure: 'network' } as AnswerResult;
    // `fileName` is already the header's name; separators and control characters never name a file.
    const name = file.fileName?.replace(/[\\/\p{Cc}]/gu, '').trim();
    saveBytes(await file.blob.arrayBuffer(), file.blob.type, name === undefined || name === '' ? effect.name : name);
    return { status: file.status, headers: {} } as AnswerResult;
  } catch (error) {
    if (signal.aborted) return { failure: 'cancelled' } as AnswerResult;
    if (error instanceof ApiError && error.status !== null) {
      return { status: error.status, headers: {}, body: { errors: error.errors } } as AnswerResult;
    }
    return { failure: error instanceof ApiError && error.kind === 'timeout' ? 'timeout' : 'network' } as AnswerResult;
  }
}

function ConfirmPrompt({
  prompt,
  copy,
  onAnswer,
}: {
  readonly prompt: Prompt;
  readonly copy: (key: string) => string;
  readonly onAnswer: (yes: boolean) => void;
}): ReactNode {
  return (
    <Dialog
      open
      onOpenChange={(open) => {
        if (!open) onAnswer(false);
      }}
      title={copy(prompt.title)}
      testId={`${prompt.testId}-dialog`}
      footer={
        <>
          <Button variant="secondary" testId={`${prompt.testId}-cancel`} onClick={() => onAnswer(false)}>
            {copy(prompt.cancel)}
          </Button>
          <Button testId={`${prompt.testId}-confirm`} onClick={() => onAnswer(true)}>
            {copy(prompt.confirm)}
          </Button>
        </>
      }
    >
      <p data-testid={`${prompt.testId}-name`} className="m-0 font-medium">
        {prompt.name}
      </p>
    </Dialog>
  );
}

/**
 * The manifest the core installs: the document as read, with the caller's effective `client`
 * settings as its `settings` member (the core reads `ui.manifest.recheck-seconds` there) and the
 * caller's `principal-permissions` as `principal.permissions` (what a block may offer: an edit, a
 * stage move, a record route), and the signed-in user's id as `principal.id` (what a `$user`
 * filter value becomes, spec p3/12 C11; none for a guest), and the binding node as `principal.orgNode`
 * (what `{"$user": "orgNode"}` becomes, kn-dev spec p9/13 R5: `/api/me`'s `orgNode`, the root's
 * included; omitted when absent). The server's manifest carries none of
 * them; the shell reads them from `/api/me/settings` and `/api/me?include=permissions`. Its `adapters` member is the host's:
 * the web shell offers module direct actions and `flow.launch` (spec p3/12 C13, p6/06 C15).
 */
export function coreManifest(
  document: unknown,
  settings: Readonly<Record<string, unknown>>,
  permissions: PrincipalPermissions,
  userId: string | null,
  orgNode: string | null = null,
): unknown {
  const principal = {
    ...(userId === null ? {} : { id: userId }),
    ...(orgNode === null ? {} : { orgNode }),
    permissions,
  };
  const host = { settings, principal, adapters: WEB_ADAPTERS };
  if (typeof document !== 'object' || document === null) return host;
  const data = (document as { data?: unknown }).data;
  if (typeof data === 'object' && data !== null && (data as { type?: unknown }).type === 'ui-manifests') {
    const attributes = (data as { attributes?: Record<string, unknown> }).attributes ?? {};
    return { ...document, data: { ...data, attributes: { ...attributes, ...host } } };
  }
  return { ...document, ...host };
}

/**
 * The setup bundle's compiled contracts, a lazy chunk of their own (the end-user budget, B5). The
 * import names no `type: 'json'` attribute: Vite's dev server answers a JSON import as a
 * JavaScript module, which the browser refuses under that attribute, and the build makes it a
 * JavaScript chunk too (`setupContracts.test.ts`). A failed load reloads the page once, then is
 * `NewVersionError` (spec p1/11 C16), as every lazy chunk's.
 */
export const loadSetupContracts = lazyWithReload(() => import('./setup-compiled.json'));

/** The adapters the web host registers with the core (kn-ui-core `controller.rs`, `invoke`). */
const WEB_ADAPTERS = { module: true, flow: ['flow.launch'] } as const;

/** Whether the browser has geolocation and the page's policy does not forbid it, where it says. */
function geolocationOffered(): boolean {
  if (typeof navigator === 'undefined' || navigator.geolocation === undefined) return false;
  const policy = (document as { featurePolicy?: { allowsFeature(feature: string): boolean } }).featurePolicy;
  return policy === undefined || policy.allowsFeature('geolocation');
}

export function CoreRuntimeProvider({ children }: { readonly children: ReactNode }): ReactNode {
  const client = useApi();
  const queries = useQueryClient();
  const shell = useShell();
  const { navigation } = useBlocks();
  const registry = useRealtimeRegistry();
  const watches = useViewWatch();
  const [runtime, setRuntime] = useState<CoreRuntime | null>(null);
  const [asked, setAsked] = useState<Asked | null>(null);
  const [failed, setFailed] = useState<Error | null>(null);
  // The host reads the latest shell values; the core is made once per workspace mount.
  // Files an upload block's own input chose (its click is the gesture): the next pick takes them.
  const offered = useRef<readonly File[]>([]);
  const offer = useCallback((files: readonly File[]) => {
    offered.current = files;
  }, []);
  const latest = useRef({ navigation, shell });
  latest.current = { navigation, shell };

  useEffect(() => {
    let live = true;
    let made: CoreRuntime | null = null;
    const deliver = (frame: unknown) =>
      // Never inside the core's own call: a frame is the next input.
      queueMicrotask(() => made?.send({ kind: 'realtime', frame } as never));
    const realtime = bridgeCoreRealtime(registry, watches, deliver);
    // `location.locate` (kn-dev spec p2/45 R2): offered where the browser has geolocation and the
    // page's Permissions-Policy allows it (the seeded `shell` profile says `geolocation=()`); the
    // browser's own permission prompt is the user's consent.
    const geolocation = geolocationOffered() ? navigator.geolocation : undefined;
    const host: Host = {
      ...(geolocation === undefined ? {} : { locate: geolocationLocate(geolocation) }),
      // The definitions the core read prime the page's React blocks, so neither reads one twice.
      http: clientHttp(client, (path, query, body) => primeCollectionSchemas(queries, client.slug, path, query, body)),
      navigate: (route, params, replace) => latest.current.navigation.navigate(route, params, { replace }),
      openExternal: (url, newTab, replace) => latest.current.navigation.openExternal({ url, newTab, replace }),
      toast: (severity, text) => toast(text, TONES[severity] ?? 'neutral'),
      confirm: (prompt, signal) =>
        new Promise<boolean>((resolve) => {
          if (!live) {
            resolve(false);
            return;
          }
          signal.addEventListener('abort', () => {
            setAsked(null);
            resolve(false);
          });
          setAsked({ prompt: prompt as Prompt, answer: resolve });
        }),
      realtimeSend: (frame) => realtime.send(frame),
      // The camera dialog, where the browser can read codes (kn-dev spec p2/45 R1).
      scan: webScan,
      // The client's own `401` handling already ends the session.
      signedOut: () => {},
      pickFiles: (accept, multiple, signal) => {
        const files = offered.current;
        offered.current = [];
        return files.length > 0
          ? Promise.resolve(multiple ? files : files.slice(0, 1))
          : chooseFiles(accept, multiple, signal);
      },
      saveFile: async (effect: FilesSaveEffect, signal): Promise<AnswerResult> => {
        if (effect.path.startsWith('/api/')) return saveApiFile(client, effect, signal);
        const response = await client.moduleRoute({
          method: 'GET',
          path: `/${client.slug}${effect.path}`,
          signal,
          maxBodyBytes: effect.maxBytes,
        });
        if (response.status >= 200 && response.status < 300) {
          const type = response.headers.get('Content-Type') ?? 'application/octet-stream';
          saveBytes(response.body, type, fileNameOf(response.headers.get('Content-Disposition'), effect.name));
          return { status: response.status, headers: {} } as AnswerResult;
        }
        let body: unknown;
        try {
          body = JSON.parse(new TextDecoder().decode(response.body));
        } catch {
          body = undefined;
        }
        return { status: response.status, headers: {}, ...(body === undefined ? {} : { body }) } as AnswerResult;
      },
      focus: (node, field) => {
        const root = document.querySelector<HTMLElement>(`[data-testid="view-node-${CSS.escape(node)}"]`);
        // A record form's control is `record-field-<field>` (@kn/blocks `CoreFieldControl`'s
        // `controlId`); a plain input may carry the field as its `name`.
        const byField =
          field === undefined
            ? null
            : (root?.querySelector<HTMLElement>(`#${CSS.escape(`record-field-${field}`)}`) ??
              root?.querySelector<HTMLElement>(`[name="${CSS.escape(field)}"]`) ??
              // A draft line's control (kn-dev spec p8/32): `record-field-<field>:<row key>`.
              root?.querySelector<HTMLElement>(`[id^="${CSS.escape(`record-field-${field}:`)}"]`));
        const target =
          byField ??
          root?.querySelector<HTMLElement>('input, select, textarea, button, [tabindex]:not([tabindex="-1"])');
        target?.focus();
      },
      // The shell's `ThemeProvider` draws the workspace's look; the core's copy is for native hosts.
      applyTheme: () => {},
      inert: (session, action) => made?.inert(session, action),
      // The view that owns the session writes its address (kn-dev spec p8/34 R2).
      routeQuery: (session, query, history) => made?.writeQuery(session, query, history),
    };
    const { settings, principal, permissions, workspace, manifestDocument, safeMode } = latest.current.shell;
    const locale = runtimeLocale(principal);
    // The setup bundle's contracts are their own chunk, read beside the WASM: a setup view is
    // admitted against them, and its code still loads only on a setup row (`pages/viewBlocks.ts`).
    void loadSetupContracts()
      .then((setup) =>
        loadUiCore(
          [...(blocksCompiled as unknown[]), ...(shellCompiled as unknown[]), ...(setup.default as unknown[])],
          coreManifest(manifestDocument, settings, permissions, principal.userId, principal.bindingNodeId),
          {
            now: new Date().toISOString(),
            timeZone: principal.timeZone ?? deviceZone(),
            locale,
            weekStart: weekStart(settings['calendar.week-start']),
            renderer: 'web',
            // The web host draws `ink.render` on a detached canvas (`@kn/ui-core` `host/ink.ts`), scans
            // only where `BarcodeDetector` exists (p2/45 §5 Q1), and locates where the browser can.
            capabilities: [
              'ink',
              ...(scannerAvailable() ? ['scanner'] : []),
              ...(geolocation === undefined ? [] : ['location']),
            ],
            slug: workspace.slug,
            safeMode,
            seed: randomSeed(),
          },
          CORE_WASM.bytes,
          intlLocale(locale),
        ),
      )
      .then((core) => {
        if (!live) {
          core.free?.();
          return;
        }
        made = new CoreRuntime({ core, host });
        setRuntime(made);
      })
      .catch((error: unknown) => {
        // A core that cannot load is the route's error page (a lost chunk: "A new version is
        // available"), never a skeleton that waits for good.
        if (live) setFailed(error instanceof Error ? error : new Error(String(error)));
      });
    return () => {
      live = false;
      realtime.stop();
      made?.dispose();
      made = null;
    };
  }, [client, queries, registry, watches]);

  // The app's copy, at the start and after every catalog change (data replaces, bundles add).
  const { messages, messagesChanged } = shell;
  useEffect(() => {
    if (runtime === null || messages === undefined) return undefined;
    const send = (): void => runtime.send({ kind: 'messages', messages: { ...messages } } as never);
    // Changes in one task (a bundle's add, then the data's replace) reach the core once.
    let queued = false;
    const later = (): void => {
      if (queued) return;
      queued = true;
      queueMicrotask(() => {
        queued = false;
        send();
      });
    };
    send();
    return messagesChanged?.(later);
  }, [runtime, messages, messagesChanged]);

  // A changed manifest, or a changed client setting, reaches every open session (R36).
  const manifest = shell.manifestDocument;
  const clientSettings = shell.settings;
  const permissions = shell.permissions;
  const userId = shell.principal.userId;
  const orgNode = shell.principal.bindingNodeId;
  useEffect(() => {
    if (runtime !== null && manifest !== undefined)
      runtime.send({
        kind: 'manifest',
        document: coreManifest(manifest, clientSettings, permissions, userId, orgNode),
      } as never);
  }, [runtime, manifest, clientSettings, permissions, userId, orgNode]);

  // The caller's own zone and locale (spec p8/27 R25): a saved profile reaches the open core as a
  // new host context, so dates and numbers follow without a reload.
  const zone = shell.principal.timeZone;
  const ownLocale = shell.principal.locale;
  const sentContext = useRef<string | null>(null);
  useEffect(() => {
    if (runtime === null) return;
    const key = `${zone ?? ''}|${ownLocale ?? ''}`;
    if (sentContext.current === null) {
      sentContext.current = key;
      return;
    }
    if (sentContext.current === key) return;
    sentContext.current = key;
    const { settings, workspace, safeMode } = latest.current.shell;
    const geolocation = geolocationOffered() ? navigator.geolocation : undefined;
    runtime.send({
      kind: 'context',
      context: {
        now: new Date().toISOString(),
        timeZone: zone ?? deviceZone(),
        locale: runtimeLocale({ locale: ownLocale }),
        weekStart: weekStart(settings['calendar.week-start']),
        renderer: 'web',
        capabilities: [
          'ink',
          ...(scannerAvailable() ? ['scanner'] : []),
          ...(geolocation === undefined ? [] : ['location']),
        ],
        slug: workspace.slug,
        safeMode,
      },
    } as never);
  }, [runtime, zone, ownLocale]);

  // To the route's `RouteError`, after every hook of this render.
  if (failed !== null) throw failed;
  const copy = (key: string): string => shell.messageText(key, {}) ?? key;
  return (
    <CoreRuntimeContext.Provider value={runtime}>
      <UploadPickContext.Provider value={offer}>
        {children}
        {asked === null ? null : (
          <ConfirmPrompt
            prompt={asked.prompt}
            copy={copy}
            onAnswer={(yes) => {
              setAsked(null);
              asked.answer(yes);
            }}
          />
        )}
      </UploadPickContext.Provider>
    </CoreRuntimeContext.Provider>
  );
}
