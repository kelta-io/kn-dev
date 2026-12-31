/**
 * The view app (kn-dev spec p8/08 R8, R11, R12; p8/10 R10, R14–R19; p8/17 R21; p11/03 R6, R7): boots
 * on the host channel, waits for `show_view`'s, `show_record`'s or `show_report`'s result, compiles the UI
 * core and draws one read-only session of the definition, or of the report's page, inside a fixed frame whose caption no definition can change or hide.
 * An admin-written page links into the workspace through the host (R18); its record blocks read
 * through `view_request` as the caller, the core's reads and `@kn/sdk`'s alike (R17). A refresh closes and re-opens the
 * session; a host context change re-opens it only when its theme, locale, zone or size class
 * changed (kn-dev spec p8/21 R1), one start at a time (R2). Every read of the View passes one
 * relay gate (R3–R5). The first open's reads come in one `view_open` call, sent while the core
 * compiles (kn-dev spec p8/37 R19a). Nothing polls, and nothing is kept in browser storage.
 */
import { blocksMessages } from '@kn/blocks';
import { CoreRuntimeContext, CoreView } from '@kn/blocks/view-runtime';
import { createApiClient } from '@kn/sdk';
import { ApiProvider } from '@kn/sdk/react';
import { I18nProvider, uiMessages } from '@kn/ui';
import { CoreRuntime, intlLocale, loadUiCore, type OpenTarget } from '@kn/ui-core';
import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { type ReactNode, useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { type BlocksNavigation, BlocksProvider } from '../../blocks/src/context.tsx';
import { NO_FILES } from '../../blocks/src/files.ts';
import type { Bridge } from './bridge.ts';
import { coreCatalog } from './catalog.ts';
import { createViewHost, guardBridge, openReads, RelayGate, relayFetch, type ViewLinks, workspaceUrl } from './host.ts';
import { permissionMaps, type ViewRoute, viewManifest, viewRoutes } from './manifest.ts';
import { createViewRegistry } from './registry.tsx';

const MESSAGES = { ...uiMessages, ...blocksMessages };

/** The kept blocks only (R9). */
const REGISTRY = createViewRegistry();

/** The View's own copy (R8, R11, R6a): never a definition's. */
export const COPY = {
  caption: 'Drawn by your agent from your Kelta data',
  /** Kn-dev spec p8/10 R19: an admin's saved view or a record page. */
  workspaceCaption: 'From your Kelta workspace',
  /** Kn-dev spec p8/17 R21: a record page the model drafted, not saved. */
  draftCaption: 'A draft drawn by your agent, not saved',
  /** Kn-dev spec p11/03 R7: a report the assistant wrote, not saved. */
  reportDraftCaption: 'A draft by your assistant, not saved',
  /** Kn-dev spec p8/10 R15. */
  readOnly: 'This view only reads here. Open it in Kelta to make changes.',
  /** Kn-dev spec p8/17 R21: a draft's inert button. */
  draftReadOnly: 'This is a draft your agent wrote. Its buttons work once it is saved in Kelta.',
  openInKelta: 'Open in Kelta',
  denied: 'You cannot open this here',
  notFound: 'Not found',
  waiting: 'Waiting for the view…',
  notAView: 'This result is not a Kelta view',
  cannotDraw: 'This client cannot draw Kelta views yet',
  signedOut: 'Sign in to Kelta again in your client',
  refresh: 'Refresh',
  confirm: 'Continue',
  cancel: 'Cancel',
} as const;

/**
 * Who wrote what the View draws (kn-dev spec p8/10 R10): `draft` is a record page the model wrote
 * and did not save (kn-dev spec p8/17 R21, contract version 3). `report` is a saved report and
 * `report-draft` one the model wrote (kn-dev spec p11/03 R7, contract version 4).
 */
export type ViewOrigin = 'agent' | 'saved' | 'record' | 'draft' | 'report' | 'report-draft';

/** The contract versions the View opens (kn-dev specs p8/17 R21, p11/03 R7). */
export const CONTRACT_VERSIONS: readonly number[] = [1, 2, 3, 4];

/** The report of a version 4 result: its page, and its id or its definition. */
export type ShownReport = {
  readonly page: Readonly<Record<string, unknown>>;
  readonly parameters: Readonly<Record<string, unknown>>;
} & ({ readonly id: string } | { readonly definition: Readonly<Record<string, unknown>> });

/**
 * `show_view`'s or `show_record`'s `structuredContent` (`view-result.v1`), as the View reads it.
 * Contract version 1 is p8/08's: a model-written view with no routes. Version 3 adds the origin
 * `draft`. Version 4 is `show_report`'s: `report` in place of `definition`.
 */
export interface ViewResult {
  readonly kind: 'kn-view';
  readonly contractVersion: 1 | 2 | 3 | 4;
  readonly title: string;
  /** What is drawn: a view's definition, or a report. */
  readonly definition: Readonly<Record<string, unknown>> | null;
  readonly report: ShownReport | null;
  readonly params: Readonly<Record<string, string>>;
  readonly workspace: { readonly origin: string; readonly slug: string };
  readonly permissions: unknown;
  readonly origin: ViewOrigin;
  readonly view: string | null;
  readonly routes: readonly ViewRoute[];
  /** Kn-dev spec p8/21 R9: the View's relay bound, 4 when the result names none. */
  readonly maxRelaysInFlight: number;
  /** Kn-dev spec p8/37 R19b: the install's `view-open-wait-ms`; 0 when it has no `view_open`. */
  readonly viewOpenWaitMs: number;
}

function isObject(value: unknown): value is Readonly<Record<string, unknown>> {
  return typeof value === 'object' && value !== null && !Array.isArray(value);
}

/** A version 4 result's `report`, or null: exactly one of `id` and `definition`, with its page. */
function shownReport(value: unknown): ShownReport | null {
  if (!isObject(value) || !isObject(value.page)) return null;
  const { page, id, definition } = value;
  const parameters = isObject(value.parameters) ? value.parameters : {};
  if (typeof id === 'string' && id !== '' && definition === undefined) return { page, parameters, id };
  return id === undefined && isObject(definition) ? { page, parameters, definition } : null;
}

/** Who wrote what a result shows; a name its contract version does not have is a model's view. */
function originOf(version: unknown, origin: unknown, report: ShownReport | null): ViewOrigin {
  if (report !== null) return 'id' in report ? 'report' : 'report-draft';
  if (version !== 1 && (origin === 'saved' || origin === 'record')) return origin;
  return version === 3 && origin === 'draft' ? 'draft' : 'agent';
}

/** Whether a tool result's `structuredContent` is a Kelta view this View draws. */
export function viewResultOf(params: unknown): ViewResult | null {
  const structured = (params as { structuredContent?: unknown } | null)?.structuredContent;
  if (structured === null || typeof structured !== 'object') return null;
  const result = structured as Partial<Omit<ViewResult, 'routes'>> & { routes?: unknown };
  if (result.kind !== 'kn-view' || !CONTRACT_VERSIONS.includes(result.contractVersion as number)) return null;
  const report = result.contractVersion === 4 ? shownReport(result.report) : null;
  const definition = result.contractVersion !== 4 && isObject(result.definition) ? result.definition : null;
  if (report === null && definition === null) return null;
  if (typeof result.workspace?.slug !== 'string') return null;
  const origin = originOf(result.contractVersion, result.origin, report);
  // A model-written view or draft never links into the workspace (kn-dev spec p8/10 Q4, p8/17 R21).
  const modelWritten = origin === 'agent' || origin === 'draft' || origin === 'report-draft';
  return {
    kind: 'kn-view',
    contractVersion: result.contractVersion as ViewResult['contractVersion'],
    title: typeof result.title === 'string' ? result.title : 'Kelta view',
    definition,
    report,
    params: isObject(result.params) ? result.params : {},
    workspace: result.workspace,
    permissions: result.permissions,
    origin,
    view: result.contractVersion !== 1 && !modelWritten && typeof result.view === 'string' ? result.view : null,
    routes: modelWritten ? [] : viewRoutes(result.routes),
    maxRelaysInFlight: relaysOf((structured as { limits?: unknown }).limits),
    viewOpenWaitMs: openWaitOf((structured as { limits?: unknown }).limits),
  };
}

/** `limits.maxRelaysInFlight` when it is an integer 1–16, else 4 (kn-dev spec p8/21 R3, R9). */
function relaysOf(limits: unknown): number {
  const value = (limits as { maxRelaysInFlight?: unknown } | null | undefined)?.maxRelaysInFlight;
  return typeof value === 'number' && Number.isInteger(value) && value >= 1 && value <= 16 ? value : 4;
}

/** `limits.viewOpenWaitMs` when it is an integer 0–10000, else 1500 (kn-dev spec p8/37 R19b). */
function openWaitOf(limits: unknown): number {
  const value = (limits as { viewOpenWaitMs?: unknown } | null | undefined)?.viewOpenWaitMs;
  return typeof value === 'number' && Number.isInteger(value) && value >= 0 && value <= 10_000 ? value : 1_500;
}

/** Kn-dev spec p8/10 R19, p8/17 R21: the caption by who wrote the view; no definition changes it. */
export function captionOf(origin: ViewOrigin): string {
  switch (origin) {
    case 'agent':
      return COPY.caption;
    case 'draft':
      return COPY.draftCaption;
    case 'report-draft':
      return COPY.reportDraftCaption;
    default:
      return COPY.workspaceCaption;
  }
}

/** Kn-dev spec p8/10 R15, p8/17 R21: the inert toast's text by who wrote the view. */
export function inertTextOf(origin: ViewOrigin): string {
  return origin === 'draft' || origin === 'report-draft' ? COPY.draftReadOnly : COPY.readOnly;
}

/** The record route an admin-written page links a reference to, if the result lists one. */
const RECORD_ROUTE = 'core.app.record';
/** A saved report's page in the workspace, which its result lists (kn-dev spec p11/03 R7). */
const REPORT_ROUTE = 'core.app.report';

/** What the core opens: the definition, or the report's page, which it already has (R6). */
export function targetOf(result: ViewResult): OpenTarget {
  if (result.report !== null) return { reportPage: { given: result.report } };
  return {
    definition: result.definition ?? {},
    name: result.view ?? 'mcp-view',
    area: 'app',
    params: result.params,
  };
}

/** `@kn/blocks`' navigation in the View (R18): every route opens the workspace through the host. */
export function viewNavigation(links: ViewLinks, open: (url: string) => void): BlocksNavigation {
  const go = (
    route: string,
    params: Readonly<Record<string, string>> = {},
    query?: Readonly<Record<string, string>>,
  ) => {
    if (!links.openLinks) return;
    const url = workspaceUrl(links, route, params, query);
    if (url !== null) open(url);
  };
  return {
    href: (route, params = {}) => workspaceUrl(links, route, params) ?? '#',
    navigate: (route, params, options) => go(route, params, options?.query),
    recordRoute: (collection, id) =>
      links.routes.some(({ name }) => name === RECORD_ROUTE)
        ? { route: RECORD_ROUTE, params: { collection, id } }
        : null,
    openExternal: ({ url }) => {
      if (links.openLinks) open(url);
    },
    opensOutside: true,
  };
}

/** What the host context gives the View (MCP Apps `HostContext`). */
export interface ViewContext {
  readonly theme: 'light' | 'dark';
  readonly locale: string;
  readonly timeZone: string;
  readonly width: number | undefined;
}

/** The host context's members the View reads, over `previous`. */
export function viewContext(host: unknown, previous?: ViewContext): ViewContext {
  const context = (host ?? {}) as {
    theme?: unknown;
    locale?: unknown;
    timeZone?: unknown;
    containerDimensions?: { width?: unknown; maxWidth?: unknown };
  };
  const width = context.containerDimensions?.width ?? context.containerDimensions?.maxWidth;
  return {
    theme: context.theme === 'dark' || context.theme === 'light' ? context.theme : (previous?.theme ?? 'light'),
    locale:
      typeof context.locale === 'string' && context.locale !== '' ? context.locale : (previous?.locale ?? 'en-US'),
    timeZone:
      typeof context.timeZone === 'string' && context.timeZone !== ''
        ? context.timeZone
        : (previous?.timeZone ?? 'UTC'),
    width: typeof width === 'number' ? width : previous?.width,
  };
}

/** The size class of a width (600 / 840, as `@kn/blocks`' `size-class.ts`). */
export function sizeClassOf(width: number): 'compact' | 'regular' | 'wide' {
  return width < 600 ? 'compact' : width < 840 ? 'regular' : 'wide';
}

/**
 * Kn-dev spec p8/21 R1: what of a context the View draws with. Two contexts with the same key
 * draw the same; a new height or a width in the same size class changes nothing.
 */
export function materialKey(context: ViewContext, fallbackWidth: number): string {
  return JSON.stringify([context.theme, context.locale, context.timeZone, sizeClassOf(context.width ?? fallbackWidth)]);
}

/** What the View needs that the page gives it. */
export interface AppOptions {
  readonly bridge: Bridge;
  /** The UI core's WASM, decoded from the document. */
  readonly wasm: Uint8Array;
  /** The client settings' defaults (R10). */
  readonly settings: Readonly<Record<string, unknown>>;
  /** The View's width now, when the host context names none. */
  readonly width: () => number;
  /** Applies the theme to the document. */
  readonly applyTheme: (theme: 'light' | 'dark') => void;
  /** The core's clock; tests fix it. */
  readonly now?: () => string;
  /** Compiles the core; `loadUiCore` unless a test stands in for a host that cannot. */
  readonly loadCore?: typeof loadUiCore;
}

type Phase =
  | { readonly kind: 'waiting' }
  | { readonly kind: 'not-a-view' }
  | { readonly kind: 'cannot-draw' }
  | { readonly kind: 'signed-out' }
  | {
      readonly kind: 'ready';
      readonly runtime: CoreRuntime;
      readonly result: ViewResult;
      readonly context: ViewContext;
      readonly links: ViewLinks;
    };

interface Asked {
  readonly prompt: unknown;
  answer(yes: boolean): void;
}

interface Toast {
  readonly id: number;
  readonly severity: string;
  readonly text: string;
  /** A workspace link beside the text (R15). */
  readonly link?: string | undefined;
}

function promptText(prompt: unknown): { title: string; name: string; confirm: string; cancel: string } {
  const value = (prompt ?? {}) as Record<string, unknown>;
  const text = (name: string, fallback: string) =>
    typeof value[name] === 'string' ? (value[name] as string) : fallback;
  return {
    title: text('title', ''),
    name: text('name', ''),
    confirm: text('confirm', COPY.confirm),
    cancel: text('cancel', COPY.cancel),
  };
}

/** What `ui/initialize` answers that the View reads. */
export interface Initialized {
  readonly hostContext: unknown;
  /** The host offers `openLinks` (kn-dev spec p8/10 R18). */
  readonly openLinks: boolean;
}

/** Starts the channel: `ui/initialize`, then `ui/notifications/initialized` (R8). */
export async function initialize(bridge: Bridge): Promise<Initialized> {
  const answer = (await bridge.request('ui/initialize', {
    protocolVersion: '2026-01-26',
    appInfo: { name: 'kn-mcp-view', version: '1.0.0' },
    appCapabilities: { availableDisplayModes: ['inline', 'fullscreen'] },
  })) as { hostContext?: unknown; hostCapabilities?: { openLinks?: unknown } } | null;
  bridge.notify('ui/notifications/initialized', {});
  const openLinks = answer?.hostCapabilities?.openLinks;
  return { hostContext: answer?.hostContext, openLinks: openLinks !== undefined && openLinks !== null };
}

export function App(options: AppOptions): ReactNode {
  const bridge = useMemo(() => guardBridge(options.bridge), [options.bridge]);
  // R3: one gate for every relay of this View, across its sessions.
  const gate = useMemo(() => new RelayGate(bridge), [bridge]);
  const [phase, setPhase] = useState<Phase>({ kind: 'waiting' });
  const [asked, setAsked] = useState<Asked | null>(null);
  const [toasts, setToasts] = useState<readonly Toast[]>([]);
  const [opened, setOpened] = useState(0);
  const latest = useRef(options);
  latest.current = options;
  const frame = useRef<HTMLDivElement>(null);

  // The host's context and the result, as they arrive; a new context makes a new core.
  const state = useRef<{
    host: unknown;
    openLinks: boolean;
    result: ViewResult | null;
    context: ViewContext | null;
    runtime: CoreRuntime | null;
    /** A start is loading the core (R2). */
    starting: boolean;
    /** The first open was made: only it uses `view_open` (kn-dev spec p8/37 R19a). */
    openedOnce: boolean;
    /** The start to run once it is done: the latest material change wins. */
    next: { result: ViewResult; context: ViewContext } | null;
  }>({
    host: undefined,
    openLinks: false,
    result: null,
    context: null,
    runtime: null,
    starting: false,
    openedOnce: false,
    next: null,
  });

  const open = useCallback(
    async (result: ViewResult, context: ViewContext) => {
      const { settings, wasm, width, applyTheme, now, loadCore = loadUiCore } = latest.current;
      applyTheme(context.theme);
      const links: ViewLinks = {
        workspace: result.workspace,
        routes: result.routes,
        openLinks: state.current.openLinks,
      };
      const show = (severity: string, text: string, link?: string) =>
        setToasts((shown) => [...shown.slice(-2), { id: Date.now() + Math.random(), severity, text, link }]);
      const ui = {
        toast: (severity: string, text: string) => show(severity, text),
        // R15: the view's own page when the result names one, else the workspace; a draft has
        // neither (kn-dev spec p8/17 R21).
        inert: () => show('info', inertTextOf(result.origin), inertLink(result, links)),
        confirm: (prompt: unknown, signal: AbortSignal) =>
          new Promise<boolean>((resolve) => {
            signal.addEventListener('abort', () => {
              setAsked(null);
              resolve(false);
            });
            setAsked({ prompt, answer: resolve });
          }),
        signedOut: () => setPhase({ kind: 'signed-out' }),
        applyTheme: () => latest.current.applyTheme(context.theme),
      };
      const clock = now ?? (() => new Date().toISOString());
      // One instant for this open: kn-mcp's core asks for the reads this one asks for.
      const opensAt = clock();
      const startsWeek = weekStart(settings['calendar.week-start']);
      const first = !state.current.openedOnce;
      state.current.openedOnce = true;
      // A report's reads are one run: nothing for `view_open` to fetch ahead (kn-dev spec p11/03 R7).
      if (first && result.viewOpenWaitMs > 0 && result.definition !== null) {
        const opening = {
          definition: result.definition,
          params: result.params,
          routes: result.routes,
          origin: result.origin,
          context: {
            now: opensAt,
            timeZone: context.timeZone,
            locale: context.locale,
            sizeClass: sizeClassOf(context.width ?? width()),
            weekStart: startsWeek,
          },
        };
        gate.prime(openReads(bridge, opening, result.viewOpenWaitMs));
      }
      let core: Awaited<ReturnType<typeof loadUiCore>>;
      try {
        core = await loadCore(
          coreCatalog(),
          { ...(viewManifest(result.permissions, settings, result.routes) as object), messages: MESSAGES },
          {
            now: opensAt,
            timeZone: context.timeZone,
            locale: context.locale,
            weekStart: startsWeek,
            renderer: 'web',
            capabilities: [],
            slug: result.workspace.slug,
            appearance: { mode: context.theme, prefersDark: context.theme === 'dark' },
          },
          wasm,
          intlLocale(context.locale),
        );
      } catch {
        setPhase({ kind: 'cannot-draw' });
        return;
      }
      // R2: the old runtime goes (its pending relays aborted, its waiting ones dropped) before the
      // new one can send a read.
      state.current.runtime?.dispose();
      state.current.runtime = null;
      if (!first) gate.unprime();
      if (state.current.result === null) return;
      gate.setLimit(result.maxRelaysInFlight);
      const runtime = new CoreRuntime({
        core,
        host: createViewHost(bridge, ui, links, gate),
        now: () => (gate.opening ? opensAt : clock()),
      });
      state.current.runtime = runtime;
      setPhase({ kind: 'ready', runtime, result, links, context: { ...context, width: context.width ?? width() } });
      setOpened((count) => count + 1);
    },
    [bridge, gate],
  );

  // R2: one start at a time; a change meanwhile replaces the start that runs after it.
  const start = useCallback(
    async (result: ViewResult, context: ViewContext) => {
      if (state.current.starting) {
        state.current.next = { result, context };
        return;
      }
      state.current.starting = true;
      try {
        let run: { result: ViewResult; context: ViewContext } | null = { result, context };
        while (run !== null) {
          state.current.next = null;
          await open(run.result, run.context);
          run = state.current.next;
        }
      } finally {
        state.current.starting = false;
      }
    },
    [open],
  );

  useEffect(() => {
    let live = true;
    const stops = [
      bridge.on('ui/notifications/tool-result', (params) => {
        if (!live || state.current.result !== null) return;
        const result = viewResultOf(params);
        if (result === null) {
          setPhase({ kind: 'not-a-view' });
          return;
        }
        state.current.result = result;
        state.current.context = viewContext(state.current.host);
        void start(result, state.current.context);
      }),
      bridge.on('ui/notifications/host-context-changed', (params) => {
        if (!live) return;
        state.current.host = { ...(state.current.host as object), ...(params as object) };
        const { result, context } = state.current;
        if (result === null || context === null) return;
        const changed = viewContext(params, context);
        state.current.context = changed;
        // R1: only a change of what the View draws with opens it again.
        const width = latest.current.width();
        if (materialKey(changed, width) === materialKey(context, width)) return;
        void start(result, changed);
      }),
    ];
    initialize(bridge)
      .then(({ hostContext, openLinks }) => {
        if (!live) return;
        state.current.host = { ...(hostContext as object), ...(state.current.host as object) };
        state.current.openLinks = openLinks;
      })
      .catch(() => {
        // A host that does not answer still sends the tool result.
      });
    return () => {
      live = false;
      for (const stop of stops) stop();
      state.current.runtime?.dispose();
      state.current.runtime = null;
      state.current.result = null;
      state.current.next = null;
    };
  }, [bridge, start]);

  // The View's height, whenever it changes (R11).
  useEffect(() => {
    const element = frame.current;
    if (element === null || typeof ResizeObserver === 'undefined') return undefined;
    let last = -1;
    const observer = new ResizeObserver(() => {
      const height = Math.ceil(element.getBoundingClientRect().height);
      if (height === last) return;
      last = height;
      bridge.notify('ui/notifications/size-changed', { height });
    });
    observer.observe(element);
    return () => observer.disconnect();
  }, [bridge]);

  const refresh = useCallback(() => {
    gate.unprime();
    setOpened((count) => count + 1);
  }, [gate]);

  return (
    <I18nProvider messages={MESSAGES}>
      <div ref={frame} className="kn-view-frame" data-testid="mcp-view">
        <header className="kn-view-caption">
          <span data-testid="mcp-view-caption">
            {phase.kind === 'ready' ? captionOf(phase.result.origin) : COPY.caption}
          </span>
          {phase.kind === 'ready' ? (
            <button type="button" className="kn-view-refresh" data-testid="mcp-view-refresh" onClick={refresh}>
              {COPY.refresh}
            </button>
          ) : null}
        </header>
        <main className="kn-view-body">
          {phase.kind === 'waiting' ? <p data-testid="mcp-view-waiting">{COPY.waiting}</p> : null}
          {phase.kind === 'not-a-view' ? (
            <p role="alert" data-testid="mcp-view-not-a-view">
              {COPY.notAView}
            </p>
          ) : null}
          {phase.kind === 'cannot-draw' ? (
            <p role="alert" data-testid="mcp-view-cannot-draw">
              {COPY.cannotDraw}
            </p>
          ) : null}
          {phase.kind === 'signed-out' ? (
            <p role="alert" data-testid="mcp-view-signed-out">
              {COPY.signedOut}
            </p>
          ) : null}
          {phase.kind === 'ready' ? (
            <>
              <h1 className="kn-view-title" data-testid="mcp-view-title">
                {phase.result.title}
              </h1>
              <ViewBlocks bridge={bridge} gate={gate} result={phase.result} links={phase.links}>
                <CoreRuntimeContext.Provider value={phase.runtime}>
                  <CoreView
                    key={opened}
                    registry={REGISTRY}
                    target={targetOf(phase.result)}
                    // R14: every View session only reads, whoever wrote the view.
                    options={{
                      sizeClass: sizeClassOf(phase.context.width ?? 800),
                      area: 'app',
                      preview: false,
                      readOnly: true,
                    }}
                  />
                </CoreRuntimeContext.Provider>
              </ViewBlocks>
            </>
          ) : null}
        </main>
        <div className="kn-view-toasts" aria-live="polite" data-testid="mcp-view-toasts">
          {toasts.map((toast) => (
            <p key={toast.id} className="kn-view-toast" data-severity={toast.severity}>
              {toast.text}
              {toast.link === undefined ? null : (
                <>
                  {' '}
                  <a
                    href={toast.link}
                    data-testid="mcp-view-toast-link"
                    onClick={(event) => {
                      event.preventDefault();
                      bridge.request('ui/open-link', { url: toast.link }).catch(() => undefined);
                    }}
                  >
                    {COPY.openInKelta}
                  </a>
                </>
              )}
            </p>
          ))}
        </div>
        {asked === null ? null : (
          <ConfirmDialog
            asked={asked}
            onDone={(yes) => {
              setAsked(null);
              asked.answer(yes);
            }}
          />
        )}
      </div>
    </I18nProvider>
  );
}

/**
 * R15: the toast's link: the view's own page (a record's, a report's), else the workspace's app home. A draft
 * links nothing (kn-dev spec p8/17 R21): its page is not in the workspace.
 */
function inertLink(result: ViewResult, links: ViewLinks): string | undefined {
  if (result.origin === 'draft' || result.origin === 'report-draft') return undefined;
  if (!links.openLinks || result.workspace.origin === '' || result.workspace.slug === '') return undefined;
  const { report } = result;
  const own =
    report !== null && 'id' in report
      ? workspaceUrl(links, REPORT_ROUTE, { id: report.id })
      : result.origin === 'record'
        ? workspaceUrl(links, RECORD_ROUTE, result.params)
        : null;
  return own ?? `${result.workspace.origin}/${encodeURIComponent(result.workspace.slug)}/app`;
}

/**
 * The providers `@kn/blocks`' record blocks read (R17, R18): their navigation opens the
 * workspace, their permissions are the result's, and their own reads go through `view_request`.
 */
function ViewBlocks({
  bridge,
  gate,
  result,
  links,
  children,
}: {
  readonly bridge: Bridge;
  readonly gate: RelayGate;
  readonly result: ViewResult;
  readonly links: ViewLinks;
  readonly children: ReactNode;
}): ReactNode {
  const client = useMemo(
    () =>
      createApiClient({
        slug: result.workspace.slug,
        origin: result.workspace.origin.startsWith('https://') ? result.workspace.origin : 'https://workspace.invalid',
        timeoutMs: () => 30_000,
        fetch: relayFetch(gate, result.workspace.slug),
      }),
    [gate, result.workspace],
  );
  const queries = useMemo(() => new QueryClient({ defaultOptions: { queries: { retry: false } } }), []);
  const navigation = useMemo(
    () => viewNavigation(links, (url) => bridge.request('ui/open-link', { url }).catch(() => undefined)),
    [bridge, links],
  );
  const permissions = useMemo(() => permissionMaps(result.permissions), [result.permissions]);
  return (
    <QueryClientProvider client={queries}>
      <ApiProvider client={client}>
        <BlocksProvider
          navigation={navigation}
          permissions={permissions as never}
          fallbacks={FALLBACKS}
          files={NO_FILES}
        >
          {children}
        </BlocksProvider>
      </ApiProvider>
    </QueryClientProvider>
  );
}

const FALLBACKS = {
  Forbidden: () => <p role="alert">{COPY.denied}</p>,
  NotFound: () => <p role="alert">{COPY.notFound}</p>,
};

function ConfirmDialog({
  asked,
  onDone,
}: {
  readonly asked: Asked;
  readonly onDone: (yes: boolean) => void;
}): ReactNode {
  const text = promptText(asked.prompt);
  return (
    <div
      role="alertdialog"
      aria-modal="true"
      aria-labelledby="mcp-view-confirm-title"
      className="kn-view-dialog"
      data-testid="mcp-view-confirm"
    >
      <p id="mcp-view-confirm-title" className="kn-view-dialog-title">
        {text.title}
      </p>
      {text.name === '' ? null : <p>{text.name}</p>}
      <div className="kn-view-dialog-actions">
        <button type="button" data-testid="mcp-view-confirm-cancel" onClick={() => onDone(false)}>
          {text.cancel}
        </button>
        <button type="button" data-testid="mcp-view-confirm-yes" onClick={() => onDone(true)}>
          {text.confirm}
        </button>
      </div>
    </div>
  );
}

function weekStart(value: unknown): number {
  return typeof value === 'number' && Number.isInteger(value) && value >= 1 && value <= 7 ? value : 1;
}
