// The setup host (kn-dev spec p2/41 → The setup chrome, Copy, An open shell, Setup views and the
// watch). The setup bundle's `setup` chrome renders it through `@kn/shell-api`, so it stays mounted
// across setup navigation. It reads the caller's message catalog and the chrome view
// `core.chrome.setup` through the ordinary render route, before the first setup render, and mounts
// the view around the router's outlet (the `kn.outlet` block).
//
// - The catalog replaces the shell's copy (data wins); a moved `messagesVersion` re-reads it, and
//   the mounted screen draws the new text in place: a page in use is never rebuilt for copy. A
//   failed first read shows `view-error` with Retry, never a blank screen.
// - The chrome view is a setup session of the shared core (kn-dev spec p2/46): the core reads,
//   admits and re-admits it at each `ui.manifest.recheck-seconds` tick (R11), so a moved
//   `contentHash` swaps the tree. A failure the core cannot draw a view for mounts the fallback
//   frame, which opens the view again at each tick (R24); a 404 after the view was open shows
//   not-found. A view that is missing at the first read, or commits without exactly one outlet,
//   mounts the fallback frame.
// - Safe mode reads the package's catalog and view, with no watch (the core's `safeMode` context).
import { CoreView, type RootFailure, ViewError, ViewLoading } from '@kn/blocks/view-runtime';
import { useApi } from '@kn/sdk/react';
import { I18nProvider, type Messages, useLocale, useMessages } from '@kn/ui';
import type { TreeStore } from '@kn/ui-core';
import { type ReactNode, useCallback, useContext, useEffect, useMemo, useRef, useState } from 'react';
import { uiPaths } from '../boot/safeMode.ts';
import { BareChromeFrame } from '../chrome/parts.tsx';
import { SetupFallbackFrame } from '../chrome/SetupFallbackFrame.tsx';
import { SafeModeLink } from '../chrome/safeMode.tsx';
import { createOutletRegistry, OutletRegistryContext } from '../chrome/setupOutlet.tsx';
import { readMessageCatalog } from '../i18n/catalog.ts';
import { BundleKeysContext } from '../router/build.tsx';
import { useShell } from '../shell/context.tsx';
import { NotFound } from './status.tsx';
import { setupRegistry } from './viewBlocks.ts';

/** The seeded chrome view's name: the arrangement is the row, the name is the mechanism. */
export const SETUP_CHROME_VIEW = 'core.chrome.setup';

const RECHECK_SETTING = 'ui.manifest.recheck-seconds';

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

/**
 * The app's catalog under a new identity at each `version`. The catalog is one object that changes
 * in place, so a provider holding it never tells its readers: a new identity makes every `useT`
 * caller draw the new text while it stays mounted. A proxy, not a copy: a bundle's messages added
 * later are read too.
 */
function useCopy(version: number): Messages {
  const messages = useMessages();
  // biome-ignore lint/correctness/useExhaustiveDependencies: a moved `version` is a new identity.
  return useMemo(() => new Proxy(messages, {}), [messages, version]);
}

/** `ui.manifest.recheck-seconds` as milliseconds: default 60, ceiling 300 (spec p2/29). */
function recheckMs(value: unknown): number {
  const seconds = typeof value === 'number' && Number.isFinite(value) && value > 0 ? Math.min(value, 300) : 60;
  return seconds * 1000;
}

/** The root's status in an open session's store: `pending` until it opens. */
function useRootStatus(store: TreeStore | null): string {
  const [status, setStatus] = useState('pending');
  useEffect(() => {
    if (store === null) {
      setStatus('pending');
      return undefined;
    }
    const read = (): void => setStatus(store.node('$root')?.status ?? 'pending');
    read();
    return store.subscribe('$root', read);
  }, [store]);
  return status;
}

/** How many `kn.outlet` nodes the drawn tree holds: the tree's own data, not what has rendered yet. */
function outletNodes(store: TreeStore): number {
  let count = 0;
  const walk = (id: string): void => {
    const node = store.node(id);
    if (node === undefined) return;
    if (node.key === 'kn.outlet') count += 1;
    for (const ids of Object.values(node.slots)) ids.forEach(walk);
  };
  walk('$root');
  return count;
}

/** One open of the chrome view, around the outlet. */
function ChromeSession({
  opened,
  onOpened,
  onBroken,
}: {
  /** The view was open before: a 404 now closes the screen, as a revocation must. */
  readonly opened: { readonly current: boolean };
  readonly onOpened: () => void;
  readonly onBroken: () => void;
}): ReactNode {
  const bundles = useContext(BundleKeysContext);
  const { addMessages } = useShell();
  const registry = useMemo(() => setupRegistry(bundles, addMessages), [bundles, addMessages]);
  const [outlets] = useState(createOutletRegistry);
  const [store, setStore] = useState<TreeStore | null>(null);
  const status = useRootStatus(store);
  // The ready tree holds exactly one outlet, or the chrome cannot hold the page. Counted in the
  // tree, since a lazy block's chunk may still be loading when the root turns ready.
  useEffect(() => {
    if (status !== 'ready' || store === null) return;
    onOpened();
    if (outletNodes(store) !== 1) onBroken();
  }, [status, store, onOpened, onBroken]);
  const failed = useCallback(
    (failure: RootFailure): ReactNode =>
      failure.code === 'VIEW_NOT_FOUND' && opened.current ? (
        <BareChromeFrame>
          <NotFound />
        </BareChromeFrame>
      ) : (
        <FailedChrome onFailed={onBroken} />
      ),
    [opened, onBroken],
  );
  return (
    <OutletRegistryContext.Provider value={outlets}>
      <CoreView
        target={{ view: SETUP_CHROME_VIEW }}
        options={{ area: 'setup' }}
        registry={registry}
        failed={failed}
        onStore={setStore}
      />
    </OutletRegistryContext.Provider>
  );
}

/** A view that failed: tells the host, which draws the one fallback frame and opens it again later. */
function FailedChrome({ onFailed }: { readonly onFailed: () => void }): ReactNode {
  useEffect(() => onFailed(), [onFailed]);
  return null;
}

export function SetupHost(): ReactNode {
  const { settings } = useShell();
  const catalog = useMessageCatalog();
  const messages = useCopy(catalog.version);
  const locale = useLocale();
  const opened = useRef(false);
  const [attempt, setAttempt] = useState(0);
  const [broken, setBroken] = useState(false);
  const onOpened = useCallback(() => {
    opened.current = true;
  }, []);
  const onBroken = useCallback(() => setBroken(true), []);
  // The fallback frame tries the view again at each tick: a reset or a fix brings the chrome back.
  const interval = recheckMs(settings[RECHECK_SETTING]);
  useEffect(() => {
    if (!broken) return undefined;
    const timer = globalThis.setTimeout(() => {
      setBroken(false);
      setAttempt((value) => value + 1);
    }, interval);
    return () => globalThis.clearTimeout(timer);
  }, [broken, interval]);

  if (catalog.state === 'failed') {
    return (
      <BareChromeFrame>
        <ViewError onRetry={catalog.retry} />
        <SafeModeLink />
      </BareChromeFrame>
    );
  }
  if (catalog.state === 'loading') {
    return (
      <BareChromeFrame>
        <ViewLoading />
      </BareChromeFrame>
    );
  }
  return (
    <I18nProvider messages={messages} {...(locale === undefined ? {} : { locale })}>
      {broken ? <SetupFallbackFrame /> : null}
      <div hidden={broken} className="contents">
        <ChromeSession key={attempt} opened={opened} onOpened={onOpened} onBroken={onBroken} />
      </div>
    </I18nProvider>
  );
}
