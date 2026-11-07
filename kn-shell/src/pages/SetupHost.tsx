// The setup host (kn-dev spec p2/41 → The setup chrome, Copy, An open shell, Setup views and the
// watch). The setup bundle's `setup` chrome renders it through `@kn/shell-api`, so it stays mounted
// across setup navigation. It reads the caller's message catalog and the chrome view
// `core.chrome.setup` through the ordinary render route, before the first setup render, and mounts
// the view around the router's outlet (the `kn.outlet` block).
//
// - The catalog replaces the shell's copy (data wins); a moved `messagesVersion` re-reads it. A
//   failed first read shows `view-error` with Retry, never a blank screen.
// - The chrome view runs behind a `ViewGate` of a setup route: it paints on a fresh admission and
//   re-admits at each `ui.manifest.recheck-seconds` tick (R11), so a moved `contentHash` swaps the
//   tree. A 503, timeout, network failure or unusable document mounts the fallback frame, with the
//   page gated on its own tick (R24); a 404 after the view was open shows not-found. A view that
//   is missing at the first read, or commits without exactly one outlet, mounts the fallback frame.
// - Safe mode reads the package's catalog and view, with no watch.
import { type AdmittedView, ViewError, ViewLoading, type ViewRegistry, ViewRuntime } from '@kn/blocks/view-runtime';
import { useApi } from '@kn/sdk/react';
import type { Messages } from '@kn/ui';
import {
  type ReactNode,
  useCallback,
  useContext,
  useEffect,
  useMemo,
  useRef,
  useState,
  useSyncExternalStore,
} from 'react';
import { flushSync } from 'react-dom';
import { uiPaths } from '../boot/safeMode.ts';
import { BareChromeFrame } from '../chrome/parts.tsx';
import { SetupFallbackFrame } from '../chrome/SetupFallbackFrame.tsx';
import { SafeModeLink } from '../chrome/safeMode.tsx';
import { createOutletRegistry, OutletRegistryContext } from '../chrome/setupOutlet.tsx';
import { useViewWatch } from '../realtime/provider.tsx';
import { recheckMs, ViewGate, type ViewGateState } from '../realtime/viewGate.ts';
import { BundleKeysContext } from '../router/build.tsx';
import { useShell } from '../shell/context.tsx';
import { NotFound } from './status.tsx';
import { useViewBlocks } from './viewBlocks.ts';
import { readUiView } from './viewReads.ts';

/** The seeded chrome view's name: the arrangement is the row, the name is the mechanism. */
export const SETUP_CHROME_VIEW = 'core.chrome.setup';

const RECHECK_SETTING = 'ui.manifest.recheck-seconds';

const isRecord = (value: unknown): value is Readonly<Record<string, unknown>> =>
  typeof value === 'object' && value !== null && !Array.isArray(value);

/** A message's text: a string, or a plural map with `other`, every form a string. */
function isMessage(value: unknown): value is Messages[string] {
  return (
    typeof value === 'string' ||
    (isRecord(value) &&
      typeof value.other === 'string' &&
      Object.values(value).every((form) => typeof form === 'string'))
  );
}

/**
 * The `ui-message-catalogs` document's messages; null when the document is not one. A malformed
 * entry is dropped alone, so one bad row never stops the catalog.
 */
export function readMessageCatalog(document: unknown): Messages | null {
  const data = isRecord(document) ? document.data : undefined;
  if (!isRecord(data) || data.type !== 'ui-message-catalogs' || !isRecord(data.attributes)) {
    return null;
  }
  const { messages } = data.attributes;
  if (!isRecord(messages)) {
    return null;
  }
  return Object.fromEntries(
    Object.entries(messages).filter((entry): entry is [string, Messages[string]] => isMessage(entry[1])),
  );
}

type CatalogState = 'loading' | 'ready' | 'failed';

/** The catalog, read before the first render and again whenever the manifest's hash moves. */
function useMessageCatalog(): { readonly state: CatalogState; readonly version: number; readonly retry: () => void } {
  const api = useApi();
  const { safeMode, messagesVersion, replaceMessages } = useShell();
  const [state, setState] = useState<CatalogState>('loading');
  const [version, setVersion] = useState(0);
  const [attempt, setAttempt] = useState(0);
  const loaded = useRef(false);
  const retry = useCallback(() => {
    setState('loading');
    setAttempt((value) => value + 1);
  }, []);
  // biome-ignore lint/correctness/useExhaustiveDependencies: a moved `messagesVersion` or Retry reads again.
  useEffect(() => {
    const reader = new AbortController();
    api.get<unknown>(uiPaths(safeMode).messages, { signal: reader.signal }).then(
      (response) => {
        if (reader.signal.aborted) {
          return;
        }
        const messages = readMessageCatalog(response.data);
        if (messages === null) {
          // A re-read that fails keeps the copy already shown; a first read shows the error.
          setState(loaded.current ? 'ready' : 'failed');
          return;
        }
        replaceMessages(messages);
        loaded.current = true;
        setVersion((value) => value + 1);
        setState('ready');
      },
      () => {
        if (!reader.signal.aborted) {
          setState(loaded.current ? 'ready' : 'failed');
        }
      },
    );
    return () => reader.abort();
  }, [api, safeMode, messagesVersion, replaceMessages, attempt]);
  return { state, version, retry };
}

type Mode = 'loading' | 'view' | 'fallback' | 'not-found';

/**
 * What the chrome shows for the gate's state. A first read that answers 404 is a missing view: the
 * fallback frame. A 404 after the view was open closes the screen, as a revocation must. While the
 * gate re-admits, the last frame stays, except that a closed view is not shown again before its
 * fresh admission: the fallback frame stands in.
 */
function modeOf(state: ViewGateState, opened: boolean, last: Mode): Mode {
  switch (state.kind) {
    case 'open':
      return 'view';
    case 'error':
      return 'fallback';
    case 'not-found':
      return opened ? 'not-found' : 'fallback';
    case 'loading':
      return last === 'view' ? 'fallback' : last;
  }
}

/** The admitted chrome view, its blocks loaded, around the outlet. */
function ChromeView({
  view,
  version,
  onBroken,
}: {
  readonly view: AdmittedView;
  /** The catalog's version: a re-read repaints the copy. */
  readonly version: number;
  readonly onBroken: (contentHash: string) => void;
}): ReactNode {
  const bundles = useContext(BundleKeysContext);
  const { principal, workspace, messageText } = useShell();
  const blocks = useViewBlocks(view, bundles);
  useEffect(() => {
    if (blocks.state === 'failed') {
      onBroken(view.contentHash);
    }
  }, [blocks.state, onBroken, view.contentHash]);
  if (blocks.state !== 'ready') {
    return (
      <BareChromeFrame>
        <ViewLoading />
      </BareChromeFrame>
    );
  }
  return (
    <MountedChrome
      key={view.contentHash}
      view={view}
      registry={blocks.registry}
      principalKey={`${workspace.slug}:${principal.userId ?? ''}`}
      message={messageText}
      version={version}
      onBroken={onBroken}
    />
  );
}

const NO_PARAMS: Readonly<Record<string, string>> = {};

function MountedChrome({
  view,
  registry,
  principalKey,
  message,
  version,
  onBroken,
}: {
  readonly view: AdmittedView;
  readonly registry: ViewRegistry;
  readonly principalKey: string;
  readonly message: (key: string, values: Readonly<Record<string, unknown>>) => string | undefined;
  readonly version: number;
  readonly onBroken: (contentHash: string) => void;
}): ReactNode {
  const [outlets] = useState(createOutletRegistry);
  // A new identity per catalog version, so a re-read catalog repaints the copy in place.
  // biome-ignore lint/correctness/useExhaustiveDependencies: `version` is the catalog's change.
  const resolve = useMemo(
    () => (key: string, values: Readonly<Record<string, unknown>>) => message(key, values),
    [message, version],
  );
  // After the first commit every rendered outlet has registered (layout effects run first).
  useEffect(() => {
    if (outlets.count() !== 1) {
      onBroken(view.contentHash);
    }
  }, [outlets, onBroken, view.contentHash]);
  return (
    <OutletRegistryContext.Provider value={outlets}>
      <ViewRuntime
        view={view}
        routeParams={NO_PARAMS}
        principalKey={principalKey}
        setupRoute
        message={resolve}
        registry={registry}
      />
    </OutletRegistryContext.Provider>
  );
}

export function SetupHost(): ReactNode {
  const api = useApi();
  const watch = useViewWatch();
  const { settings, safeMode } = useShell();
  const catalog = useMessageCatalog();
  const [gate] = useState(
    () =>
      new ViewGate({
        view: SETUP_CHROME_VIEW,
        read: (signal) => readUiView(api, SETUP_CHROME_VIEW, safeMode, signal),
        watch: safeMode ? null : watch,
        setupRoute: true,
        refuseSetup: false,
        recheckMs: recheckMs(settings[RECHECK_SETTING]),
        setTimeout: (callback, ms) => globalThis.setTimeout(callback, ms),
        clearTimeout: (handle) => globalThis.clearTimeout(handle as ReturnType<typeof setTimeout>),
        flush: flushSync,
        onDenied: () => undefined,
      }),
  );
  useEffect(() => {
    gate.start();
    return () => gate.stop();
  }, [gate]);
  const state = useSyncExternalStore(gate.subscribe, gate.snapshot);
  const opened = useRef(false);
  const last = useRef<Mode>('loading');
  const [broken, setBroken] = useState<string | null>(null);
  const onBroken = useCallback((contentHash: string) => setBroken(contentHash), []);
  if (state.kind === 'open') {
    opened.current = true;
  }
  let mode = modeOf(state, opened.current, last.current);
  if (mode === 'view' && state.kind === 'open' && state.view.contentHash === broken) {
    mode = 'fallback';
  }
  last.current = mode;

  // The fallback frame tries the view again at each tick: a reset or a fix brings the chrome back.
  const interval = recheckMs(settings[RECHECK_SETTING]);
  const gateFailed = state.kind === 'error' || (state.kind === 'not-found' && !opened.current);
  useEffect(() => {
    if (!gateFailed) {
      return undefined;
    }
    const timer = globalThis.setTimeout(() => gate.retry(), interval);
    return () => globalThis.clearTimeout(timer);
  }, [gate, gateFailed, interval]);

  if (catalog.state === 'failed') {
    return (
      <BareChromeFrame>
        <ViewError onRetry={catalog.retry} />
        <SafeModeLink />
      </BareChromeFrame>
    );
  }
  if (catalog.state === 'loading' || mode === 'loading') {
    return (
      <BareChromeFrame>
        <ViewLoading />
      </BareChromeFrame>
    );
  }
  if (mode === 'not-found') {
    return (
      <BareChromeFrame>
        <NotFound />
      </BareChromeFrame>
    );
  }
  if (mode === 'fallback' || state.kind !== 'open') {
    return <SetupFallbackFrame />;
  }
  return <ChromeView view={state.view} version={catalog.version} onBroken={onBroken} />;
}
