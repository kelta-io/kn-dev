// The `shell.view` page (spec p2/29): a declarative view behind its gate (`realtime/viewGate.ts`).
// A generic `/app/views/:view` row gives it `name`; a `view` target gives it `name` and `target`.
// Everything the host keeps for a view lives in `ViewHost`, whose key is the tenant, the principal,
// the route, its parameters and the view: any change of those is a new host with nothing in it.
// The workspace is one sign-in session: a new sign-in loads the page.
import {
  type AdmittedView,
  clockAt,
  deviceTimeZone,
  ViewError,
  ViewLoading,
  ViewNotFound,
  type ViewRegistry,
  ViewRuntime,
  viewTimeZone,
  weekStartOf,
} from '@kn/blocks/view-runtime';
import { useApi } from '@kn/sdk/react';
import type { ViewBlocksProps } from '@kn/shell-api/setup';
import { createContext, type ReactNode, useContext, useEffect, useState, useSyncExternalStore } from 'react';
import { flushSync } from 'react-dom';
import { useMatches, useParams } from 'react-router';
import { SafeModeLink } from '../chrome/safeMode.tsx';
import { PreviewOutletContext } from '../chrome/setupOutlet.tsx';
import { useViewWatch } from '../realtime/provider.tsx';
import { recheckMs, ViewGate } from '../realtime/viewGate.ts';
import { type PageProps, text } from '../router/params.ts';
import { WithRecordActions } from '../router/recordActions.tsx';
import type { ViewBlockLoader, ViewTargetProps } from '../router/targets.ts';
import { useShell } from '../shell/context.tsx';
import { ViewRouteSlots } from '../slots/slots.tsx';
import { VIEW_ADAPTERS } from '../views/adapters.ts';
import { ModuleViewBlocks } from '../views/moduleBlocks.tsx';
import { withShellBlocks } from '../views/shellBlocks.tsx';
import { BundleUnavailable } from './status.tsx';
import { useViewBlocks } from './viewBlocks.ts';
import { readUiView } from './viewReads.ts';

const RECHECK_SETTING = 'ui.manifest.recheck-seconds';
/** The tenant's week start (kn-dev spec p2/43 R8), a `client` setting. */
const WEEK_START_SETTING = 'calendar.week-start';

/**
 * The registry of a setup view: the compiled table plus the blocks its tree names, each through the
 * bundle loader by hash (spec p2/41), and the record actions its props name, added to the blocks
 * provider. A failed load shows `bundle-unavailable` with a retry.
 */
function SetupViewBlocks({
  view,
  blocks,
  children,
}: {
  readonly view: AdmittedView;
  readonly blocks: ViewBlockLoader;
  readonly children: (registry: ViewRegistry) => ReactNode;
}): ReactNode {
  const load = useViewBlocks(view, blocks);
  switch (load.state) {
    case 'loading':
      return <ViewLoading />;
    case 'failed':
      return <BundleUnavailable onRetry={load.retry} />;
    case 'ready':
      return <WithRecordActions actions={load.actions}>{children(load.registry)}</WithRecordActions>;
  }
}

// Only a mounted Setup route can lend its admitted bundle loader to the draft designer.
const SetupLoader = createContext<ViewBlockLoader | null>(null);

export function DraftViewBlocks({ view, base, children }: ViewBlocksProps): ReactNode {
  const blocks = useContext(SetupLoader);
  if (view.area !== 'setup' || blocks === null) {
    return (
      <ModuleViewBlocks view={view} base={withShellBlocks(base)}>
        {children}
      </ModuleViewBlocks>
    );
  }
  return (
    <PreviewOutletContext.Provider value={true}>
      <SetupViewBlocks view={view} blocks={blocks}>
        {(registry) => (
          <ModuleViewBlocks view={view} base={withShellBlocks(registry)}>
            {children}
          </ModuleViewBlocks>
        )}
      </SetupViewBlocks>
    </PreviewOutletContext.Provider>
  );
}

interface ViewHostProps {
  readonly name: string;
  readonly routeParams: Readonly<Record<string, string | boolean>>;
  readonly principalKey: string;
  readonly setupRoute: boolean;
  readonly refuseSetup: boolean;
  /** Shown in place of the view when the caller has none; default the not-found page. */
  readonly notFound?: ReactNode;
  readonly blocks: ViewBlockLoader | undefined;
}

function ViewHost({
  name,
  routeParams,
  principalKey,
  setupRoute,
  refuseSetup,
  notFound,
  blocks,
}: ViewHostProps): ReactNode {
  const api = useApi();
  const watch = useViewWatch();
  const { settings, safeMode, messageText, principal } = useShell();
  // The view's clock (kn-dev spec p2/43 Q1, R8): the profile zone, else the device's.
  const [clock] = useState(() => clockAt(viewTimeZone(principal.timeZone, deviceTimeZone())));
  const weekStart = weekStartOf(settings[WEEK_START_SETTING]);
  // A setup view's drafts, by node id. Outside the tree, so a close does not lose them.
  const [drafts] = useState(() => new Map<string, Readonly<Record<string, unknown>>>());
  const [gate] = useState(
    () =>
      new ViewGate({
        view: name,
        read: (signal) => readUiView(api, name, safeMode, signal),
        // Safe mode's views are package content: no watch, a re-admission at each tick (p2/41).
        watch: safeMode ? null : watch,
        setupRoute,
        refuseSetup,
        recheckMs: recheckMs(settings[RECHECK_SETTING]),
        setTimeout: (callback, ms) => globalThis.setTimeout(callback, ms),
        clearTimeout: (handle) => globalThis.clearTimeout(handle as ReturnType<typeof setTimeout>),
        random: Math.random,
        flush: flushSync,
        onDenied: () => drafts.clear(),
      }),
  );
  useEffect(() => {
    gate.start();
    return () => gate.stop();
  }, [gate]);
  const state = useSyncExternalStore(gate.subscribe, gate.snapshot);
  switch (state.kind) {
    case 'loading':
      return <ViewLoading />;
    case 'not-found':
      return notFound === undefined ? (
        <>
          <ViewNotFound />
          <SafeModeLink />
        </>
      ) : (
        notFound
      );
    case 'error':
      return (
        <>
          <ViewError onRetry={gate.retry} />
          <SafeModeLink />
        </>
      );
    case 'open': {
      const runtime = (registry: ViewRegistry) => (
        <ViewRuntime
          view={state.view}
          routeParams={routeParams}
          principalKey={principalKey}
          formulaEnvironment={clock}
          weekStart={weekStart}
          setupRoute={setupRoute && state.view.area === 'setup'}
          message={messageText}
          adapters={VIEW_ADAPTERS}
          registry={registry}
          {...(state.view.area === 'setup'
            ? {
                drafts: {
                  read: (node: string) => drafts.get(node),
                  write: (node: string, values: Readonly<Record<string, unknown>>) => drafts.set(node, values),
                },
              }
            : {})}
        />
      );
      // Every view resolves module keys (kn-dev spec p4/08 C10), after the compiled table, the shell's
      // own blocks (kn-dev spec p6/09 C18) and, on a setup row, the setup bundle's blocks.
      const view = state.view;
      const page =
        view.area === 'setup' && blocks !== undefined ? (
          <SetupLoader.Provider value={blocks}>
            <SetupViewBlocks view={view} blocks={blocks}>
              {(registry) => (
                <ModuleViewBlocks view={view} base={withShellBlocks(registry)}>
                  {runtime}
                </ModuleViewBlocks>
              )}
            </SetupViewBlocks>
          </SetupLoader.Provider>
        ) : (
          <ModuleViewBlocks view={view} base={withShellBlocks()}>
            {runtime}
          </ModuleViewBlocks>
        );
      // A route that asks for slots gives them to the view's record block (spec p2/34 R19).
      return routeParams.slots === true ? (
        <ViewRouteSlots nodes={state.view.definition.nodes}>{page}</ViewRouteSlots>
      ) : (
        page
      );
    }
  }
}

function definedParams(params: Readonly<Record<string, string | undefined>>): Readonly<Record<string, string>> {
  return Object.fromEntries(
    Object.entries(params).filter((entry): entry is [string, string] => entry[1] !== undefined),
  );
}

function MountedView({
  name,
  params,
  setupRoute,
  refuseSetup,
  notFound,
  blocks,
}: Pick<ViewHostProps, 'name' | 'setupRoute' | 'refuseSetup' | 'notFound'> & {
  readonly params?: ViewTargetProps['params'] | undefined;
  readonly blocks?: ViewBlockLoader | undefined;
}): ReactNode {
  const { principal, workspace } = useShell();
  const pathParams = useParams();
  const routeId = useMatches().at(-1)?.id ?? '';
  const routeParams: Readonly<Record<string, string | boolean>> = { ...params, ...definedParams(pathParams) };
  const principalKey = `${workspace.slug}:${principal.userId ?? ''}`;
  return (
    <ViewHost
      key={JSON.stringify([principalKey, routeId, name, routeParams])}
      name={name}
      routeParams={routeParams}
      principalKey={principalKey}
      setupRoute={setupRoute}
      refuseSetup={refuseSetup}
      notFound={notFound}
      blocks={blocks}
    />
  );
}

export function ViewPage(props: PageProps): ReactNode {
  const name = text(props.name);
  if (name === null) {
    return <ViewNotFound />;
  }
  const target = props.target as ViewTargetProps | undefined;
  return (
    <MountedView
      name={name}
      params={target?.params}
      setupRoute={target?.setup === true}
      refuseSetup={target === undefined}
      blocks={target?.blocks}
    />
  );
}

/** A slot assignment's view (spec p2/34): a view of area `setup` opens only for a row of area `setup`. */
export function SlotView({
  name,
  area,
  notFound,
  params,
}: {
  readonly name: string;
  readonly params?: Readonly<Record<string, string>>;
  readonly area: string;
  readonly notFound?: ReactNode;
}): ReactNode {
  return (
    <MountedView
      name={name}
      params={params}
      setupRoute={area === 'setup'}
      refuseSetup={area !== 'setup'}
      notFound={notFound}
    />
  );
}
