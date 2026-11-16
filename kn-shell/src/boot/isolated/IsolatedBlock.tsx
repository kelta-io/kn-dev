// The frame element of an isolated module block (kn-dev spec p4/14 C12, C14, C18; a security path).
// For each placed node of an isolated module component the shell renders, on the node's first
// render and never at boot:
//
// - the attribution line `view-node-<id>-module-source` ("Third-party module · {name} ({moduleId})"),
//   above the frame and outside it, sticky at the top of the node's box, with no control (C18);
// - one `<iframe>` with exactly `src` (the ref's `frames` URL, the encoded key and `.html`, no query
//   or fragment), `sandbox="allow-scripts"`, `referrerpolicy="no-referrer"`, `title` and
//   `data-testid="view-node-<id>-module-frame"`; width 100%, height from the frame's `resize`,
//   150px until the first. Never `allow`, `srcdoc`, `name`, `csp` or `loading`.
//
// The bridge (`bridge.ts`) is opened as the element is inserted. A bridge that ends (a later
// `load`, the handshake timeout, another protocol) removes the frame and shows
// `view-node-<id>-module-unavailable` with Retry, which inserts a new element (a new document) and
// never reloads the page. Unmounting closes the port. A manifest re-read that no longer lists the
// node's ref removes the frame and shows the status without Retry; a later re-read that lists it
// again renders a new frame. At most 32 frames per page: a node past the cap shows the status
// without Retry.

import { useBlocks } from '@kn/blocks';
import type { ViewComponentProps } from '@kn/blocks/view-runtime';
import { useApi } from '@kn/sdk/react';
import { DARK, LIGHT, useMessages, useT } from '@kn/ui';
import {
  type ComponentType,
  type ReactNode,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  useSyncExternalStore,
} from 'react';
import { type ModuleHost, useShell } from '../../shell/context.tsx';
import { useOptionalTheme } from '../../theme/provider.tsx';
import { ModuleUnavailable } from '../../views/ModuleUnavailable.tsx';
import { type BridgeContext, type BridgeDeps, browserBridgeDeps, type HostBridge, openBridge } from './bridge.ts';
import { createCallRunner } from './calls.ts';
import type { IsolatedRef, IsolatedRefs } from './refs.ts';

/** The frame's height until its first `resize` (C12). */
export const INITIAL_FRAME_HEIGHT = 150;

const LOCALE = /^[a-z]{2,3}([_-][A-Za-z0-9]{2,8})*$/;
const MESSAGE_KEY = /^[a-z][a-zA-Z0-9]*(\.[a-zA-Z0-9-]+)+$/;

/** The frame document's URL: the ref's `frames`, the encoded key and `.html` (C12, T16). */
export function frameUrl(ref: IsolatedRef, key: string): string {
  return `${ref.frames}${encodeURIComponent(key)}.html`;
}

/** What the frame gets besides its props (C14): the theme, the locale and the module's own copy. */
function useBridgeContext(moduleId: string): BridgeContext {
  const theme = useOptionalTheme();
  const catalog = useMessages();
  const resolved = theme?.resolved ?? 'light';
  const tokens = theme?.theme?.tokens[resolved] ?? (resolved === 'dark' ? DARK : LIGHT);
  const lang = typeof document === 'undefined' ? '' : document.documentElement.lang;
  const direction = typeof document !== 'undefined' && document.documentElement.dir === 'rtl' ? 'rtl' : 'ltr';
  return useMemo(() => {
    const prefix = `module.${moduleId}.`;
    const messages = Object.fromEntries(
      Object.entries(catalog).filter(([key]) => key.startsWith(prefix) && key.length <= 120 && MESSAGE_KEY.test(key)),
    );
    return {
      theme: { colorScheme: resolved, tokens: { ...tokens } },
      locale: LOCALE.test(lang) ? lang : 'en',
      direction,
      messages,
    };
  }, [moduleId, catalog, resolved, tokens, lang, direction]);
}

interface FrameProps {
  readonly node: ViewComponentProps;
  readonly ref_: IsolatedRef;
  readonly componentKey: string;
  readonly deps: BridgeDeps;
  readonly onEnded: () => void;
}

/** One frame element and its bridge: a new instance is a new element (Retry). */
function IsolatedFrame({ node, ref_: ref, componentKey, deps, onEnded }: FrameProps): ReactNode {
  const t = useT();
  const api = useApi();
  const shell = useShell();
  const { navigation } = useBlocks();
  const context = useBridgeContext(ref.moduleId);
  const frame = useRef<HTMLIFrameElement>(null);
  const bridge = useRef<HostBridge | null>(null);
  const [height, setHeight] = useState(INITIAL_FRAME_HEIGHT);
  // The bridge reads the newest of each at its time, never a stale render's.
  const latest = useRef({ node, context, navigation, routes: shell.routes, onEnded });
  latest.current = { node, context, navigation, routes: shell.routes, onEnded };
  const contract = ref.exposes[componentKey]?.contract;
  const events = contract?.events ?? [];
  const slug = shell.workspace.slug;

  // biome-ignore lint/correctness/useExhaustiveDependencies: the bridge lives as long as this element; it reads the rest through `latest`.
  useLayoutEffect(() => {
    const element = frame.current;
    if (element === null) {
      return;
    }
    const opened = openBridge(
      {
        frame: element,
        moduleId: ref.moduleId,
        key: componentKey,
        testId: node.testId,
        events,
        props: () => latest.current.node.props,
        context: () => latest.current.context,
        calls: createCallRunner(api, slug, ref.moduleId),
        handlers: {
          resize: setHeight,
          emit: (event, payload) => {
            const handler: ((payload: unknown) => void) | undefined = latest.current.node.on[event];
            handler?.(payload);
          },
          routeExists: (route) => latest.current.routes.get(route) !== undefined,
          navigate: (route, params) => latest.current.navigation.navigate(route, params),
          ended: () => latest.current.onEnded(),
        },
      },
      deps,
    );
    bridge.current = opened;
    return () => {
      bridge.current = null;
      opened.close();
    };
  }, []);

  const propsKey = JSON.stringify(node.props);
  // biome-ignore lint/correctness/useExhaustiveDependencies: `propsKey` is the props' value; before the port, `init` carries them.
  useEffect(() => {
    bridge.current?.props(node.props);
  }, [propsKey]);
  useEffect(() => {
    bridge.current?.context(context);
  }, [context]);

  return (
    <div className="relative w-full">
      <div
        data-testid={`${node.testId}-module-source`}
        className="sticky top-0 z-10 border-b border-border bg-surface px-2 py-1 text-xs text-muted-foreground"
      >
        {t('shell.module.isolatedSource', { name: ref.name, moduleId: ref.moduleId })}
      </div>
      <iframe
        ref={frame}
        src={frameUrl(ref, componentKey)}
        sandbox="allow-scripts"
        referrerPolicy="no-referrer"
        title={componentKey}
        data-testid={`${node.testId}-module-frame`}
        className="block w-full border-0"
        style={{ height: `${height}px` }}
      />
    </div>
  );
}

const NO_REF = undefined;

/** The component of one isolated key under one ref (C10): a frame on its first render. */
export function isolatedBlock(
  host: ModuleHost,
  refs: IsolatedRefs,
  ref: IsolatedRef,
  key: string,
): ComponentType<ViewComponentProps> {
  const pinned = JSON.stringify(ref);
  const deps = host.bridgeDeps ?? browserBridgeDeps();
  // biome-ignore lint/correctness/noComponentHookFactories: one component per ref is the remount rule (spec p4/08 C8): the registry caches it.
  function IsolatedModuleBlock(node: ViewComponentProps): ReactNode {
    const current = useSyncExternalStore(refs.subscribe, () => refs.refFor(key) ?? NO_REF);
    const live = useMemo(() => current !== undefined && JSON.stringify(current) === pinned, [current]);
    const [slot, setSlot] = useState<'pending' | 'held' | 'capped'>('pending');
    const [generation, setGeneration] = useState(0);
    const [ended, setEnded] = useState(false);
    useLayoutEffect(() => {
      if (!live) {
        return;
      }
      const release = refs.claimFrame();
      if (release === null) {
        setSlot('capped');
        return;
      }
      setSlot('held');
      setEnded(false);
      return () => {
        release();
        setSlot('pending');
      };
    }, [live]);
    if (!live || slot === 'capped') {
      // The ref left (disabled, uninstalled, isolation off) or the page holds 32 frames.
      return <ModuleUnavailable testId={node.testId} />;
    }
    if (slot === 'pending') {
      return null;
    }
    if (ended) {
      return (
        <ModuleUnavailable
          testId={node.testId}
          onRetry={() => {
            setEnded(false);
            setGeneration((value) => value + 1);
          }}
        />
      );
    }
    return (
      <IsolatedFrame
        key={generation}
        node={node}
        ref_={ref}
        componentKey={key}
        deps={deps}
        onEnded={() => setEnded(true)}
      />
    );
  }
  return IsolatedModuleBlock;
}
