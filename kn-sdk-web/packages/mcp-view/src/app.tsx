/**
 * The view app (kn-dev spec p8/08 R8, R11, R12): boots on the host channel, waits for
 * `show_view`'s result, compiles the UI core and draws one session of the definition inside a
 * fixed frame whose caption no definition can change or hide. A refresh closes and re-opens the
 * session; a host context change re-opens it with the new theme, locale, zone and size class.
 * Nothing polls, and nothing is kept in browser storage.
 */
import { blocksMessages } from '@kn/blocks';
import { CoreRuntimeContext, CoreView } from '@kn/blocks/view-runtime';
import { I18nProvider, uiMessages } from '@kn/ui';
import { CoreRuntime, intlLocale, loadUiCore } from '@kn/ui-core';
import { type ReactNode, useCallback, useEffect, useMemo, useRef, useState } from 'react';
import type { Bridge } from './bridge.ts';
import { coreCatalog } from './catalog.ts';
import { createViewHost, guardBridge } from './host.ts';
import { viewManifest } from './manifest.ts';
import { createViewRegistry } from './registry.tsx';

const MESSAGES = { ...uiMessages, ...blocksMessages };

/** The kept blocks only (R9). */
const REGISTRY = createViewRegistry();

/** The View's own copy (R8, R11, R6a): never a definition's. */
export const COPY = {
  caption: 'Drawn by your agent from your Kelta data',
  waiting: 'Waiting for the view…',
  notAView: 'This result is not a Kelta view',
  cannotDraw: 'This client cannot draw Kelta views yet',
  signedOut: 'Sign in to Kelta again in your client',
  refresh: 'Refresh',
  confirm: 'Continue',
  cancel: 'Cancel',
} as const;

/** `show_view`'s `structuredContent` (`view-result.v1`), as the View reads it. */
export interface ViewResult {
  readonly kind: 'kn-view';
  readonly contractVersion: 1;
  readonly title: string;
  readonly definition: Readonly<Record<string, unknown>>;
  readonly params: Readonly<Record<string, string>>;
  readonly workspace: { readonly origin: string; readonly slug: string };
  readonly permissions: unknown;
}

/** Whether a tool result's `structuredContent` is a Kelta view this View draws. */
export function viewResultOf(params: unknown): ViewResult | null {
  const structured = (params as { structuredContent?: unknown } | null)?.structuredContent;
  if (structured === null || typeof structured !== 'object') return null;
  const result = structured as Partial<ViewResult>;
  if (result.kind !== 'kn-view' || result.contractVersion !== 1) return null;
  if (result.definition === null || typeof result.definition !== 'object') return null;
  if (typeof result.workspace?.slug !== 'string') return null;
  return {
    kind: 'kn-view',
    contractVersion: 1,
    title: typeof result.title === 'string' ? result.title : 'Kelta view',
    definition: result.definition,
    params: result.params !== null && typeof result.params === 'object' ? result.params : {},
    workspace: result.workspace,
    permissions: result.permissions,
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
    };

interface Asked {
  readonly prompt: unknown;
  answer(yes: boolean): void;
}

interface Toast {
  readonly id: number;
  readonly severity: string;
  readonly text: string;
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

/** Starts the channel: `ui/initialize`, then `ui/notifications/initialized` (R8). */
export async function initialize(bridge: Bridge): Promise<unknown> {
  const answer = (await bridge.request('ui/initialize', {
    protocolVersion: '2026-01-26',
    appInfo: { name: 'kn-mcp-view', version: '1.0.0' },
    appCapabilities: { availableDisplayModes: ['inline', 'fullscreen'] },
  })) as { hostContext?: unknown } | null;
  bridge.notify('ui/notifications/initialized', {});
  return answer?.hostContext;
}

export function App(options: AppOptions): ReactNode {
  const bridge = useMemo(() => guardBridge(options.bridge), [options.bridge]);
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
    result: ViewResult | null;
    context: ViewContext | null;
    runtime: CoreRuntime | null;
  }>({
    host: undefined,
    result: null,
    context: null,
    runtime: null,
  });

  const start = useCallback(
    async (result: ViewResult, context: ViewContext) => {
      const { settings, wasm, width, applyTheme, now, loadCore = loadUiCore } = latest.current;
      applyTheme(context.theme);
      const ui = {
        toast: (severity: string, text: string) =>
          setToasts((shown) => [...shown.slice(-2), { id: Date.now() + Math.random(), severity, text }]),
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
      let core: Awaited<ReturnType<typeof loadUiCore>>;
      try {
        core = await loadCore(
          coreCatalog(),
          viewManifest(result.permissions, settings),
          {
            now: (now ?? (() => new Date().toISOString()))(),
            timeZone: context.timeZone,
            locale: context.locale,
            weekStart: weekStart(settings['calendar.week-start']),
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
      state.current.runtime?.dispose();
      const runtime = new CoreRuntime({
        core,
        host: createViewHost(bridge, ui),
        ...(now === undefined ? {} : { now }),
      });
      state.current.runtime = runtime;
      setPhase({ kind: 'ready', runtime, result, context: { ...context, width: context.width ?? width() } });
      setOpened((count) => count + 1);
    },
    [bridge],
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
        state.current.context = viewContext(params, context);
        void start(result, state.current.context);
      }),
    ];
    initialize(bridge)
      .then((host) => {
        if (live) state.current.host = { ...(host as object), ...(state.current.host as object) };
      })
      .catch(() => {
        // A host that does not answer still sends the tool result.
      });
    return () => {
      live = false;
      for (const stop of stops) stop();
      state.current.runtime?.dispose();
      state.current.runtime = null;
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

  const refresh = useCallback(() => setOpened((count) => count + 1), []);

  return (
    <I18nProvider messages={MESSAGES}>
      <div ref={frame} className="kn-view-frame" data-testid="mcp-view">
        <header className="kn-view-caption">
          <span data-testid="mcp-view-caption">{COPY.caption}</span>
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
              <CoreRuntimeContext.Provider value={phase.runtime}>
                <CoreView
                  key={opened}
                  registry={REGISTRY}
                  target={{
                    definition: phase.result.definition,
                    name: 'mcp-view',
                    area: 'app',
                    params: phase.result.params,
                  }}
                  options={{ sizeClass: sizeClassOf(phase.context.width ?? 800), area: 'app', preview: false }}
                />
              </CoreRuntimeContext.Provider>
            </>
          ) : null}
        </main>
        <div className="kn-view-toasts" aria-live="polite" data-testid="mcp-view-toasts">
          {toasts.map((toast) => (
            <p key={toast.id} className="kn-view-toast" data-severity={toast.severity}>
              {toast.text}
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
