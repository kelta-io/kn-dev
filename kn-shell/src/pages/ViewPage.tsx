// The `shell.view` page (spec p2/29): a declarative view behind its gate (`realtime/viewGate.ts`).
// A generic `/app/views/:view` row gives it `name`; a `view` target gives it `name` and `target`.
// Everything the host keeps for a view lives in `ViewHost`, whose key is the tenant, the principal,
// the route, its parameters and the view: any change of those is a new host with nothing in it.
// The workspace is one sign-in session: a new sign-in loads the page.
import { readView, ViewError, ViewLoading, ViewNotFound, ViewRuntime } from '@kn/blocks/view-runtime';
import { useApi } from '@kn/sdk/react';
import { type ReactNode, useEffect, useState, useSyncExternalStore } from 'react';
import { flushSync } from 'react-dom';
import { useMatches, useParams } from 'react-router';
import { useViewWatch } from '../realtime/provider.tsx';
import { recheckMs, ViewGate } from '../realtime/viewGate.ts';
import { type PageProps, text } from '../router/params.ts';
import type { ViewTargetProps } from '../router/targets.ts';
import { useShell } from '../shell/context.tsx';

const RECHECK_SETTING = 'ui.manifest.recheck-seconds';

interface ViewHostProps {
  readonly name: string;
  readonly routeParams: Readonly<Record<string, string | boolean>>;
  readonly principalKey: string;
  readonly setupRoute: boolean;
  readonly refuseSetup: boolean;
  /** Shown in place of the view when the caller has none; default the not-found page. */
  readonly notFound?: ReactNode;
}

function ViewHost({ name, routeParams, principalKey, setupRoute, refuseSetup, notFound }: ViewHostProps): ReactNode {
  const api = useApi();
  const watch = useViewWatch();
  const { settings } = useShell();
  // A setup view's drafts, by node id. Outside the tree, so a close does not lose them.
  const [drafts] = useState(() => new Map<string, Readonly<Record<string, unknown>>>());
  const [gate] = useState(
    () =>
      new ViewGate({
        view: name,
        read: (signal) => readView(api, name, { signal }),
        watch,
        setupRoute,
        refuseSetup,
        recheckMs: recheckMs(settings[RECHECK_SETTING]),
        setTimeout: (callback, ms) => globalThis.setTimeout(callback, ms),
        clearTimeout: (handle) => globalThis.clearTimeout(handle as ReturnType<typeof setTimeout>),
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
      return notFound === undefined ? <ViewNotFound /> : notFound;
    case 'error':
      return <ViewError onRetry={gate.retry} />;
    case 'open':
      return (
        <ViewRuntime
          view={state.view}
          routeParams={routeParams}
          principalKey={principalKey}
          setupRoute={state.view.area === 'setup'}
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
}: Pick<ViewHostProps, 'name' | 'setupRoute' | 'refuseSetup' | 'notFound'> & {
  readonly params?: ViewTargetProps['params'] | undefined;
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
    />
  );
}

/** A slot assignment's view (spec p2/34): a view of area `setup` opens only for a row of area `setup`. */
export function SlotView({
  name,
  area,
  notFound,
}: {
  readonly name: string;
  readonly area: string;
  readonly notFound?: ReactNode;
}): ReactNode {
  return <MountedView name={name} setupRoute={area === 'setup'} refuseSetup={area !== 'setup'} notFound={notFound} />;
}
