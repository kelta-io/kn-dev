// The record blocks as route pages (`kn.record-list`, `kn.record-detail`, `kn.record-form`;
// spec p1/11 → Page components): each reads its route row's `params` and renders the block. The
// detail follows its approval events (kn-dev spec p3/12 C4). Recents are the core's (spec p8/27 R7).
import { RecordDetail, RecordForm, RecordPageProvider } from '@kn/blocks';
import { CoreView } from '@kn/blocks/view-runtime';
import { useCollectionDefinition } from '@kn/sdk/react';
import { useT } from '@kn/ui';
import { lazy, type ReactNode, Suspense, useMemo } from 'react';
import { useParams, useSearchParams } from 'react-router';
import { ApprovalEvents, PaneApprovalEvents } from '../approvals/events.tsx';
import { useRealtimeCollection } from '../realtime/provider.tsx';
import { useAddressWriter } from '../router/address.ts';
import { useCurrentRow } from '../router/navigation.ts';
import { fieldControls, type PageProps, routeNames, text, textList } from '../router/params.ts';
import { parseTarget } from '../router/targets.ts';
import { AssignedView, DefaultRecordPage, useRouteSlots, useTabParam } from '../slots/slots.tsx';
import { withShellBlocks } from '../views/shellBlocks.tsx';
import { hierarchyMode, scopeFilter } from './hierarchyMode.ts';
import { useHierarchySelection } from './hierarchySelection.ts';

const HierarchyPage = lazy(() => import('./HierarchyPage.tsx').then((m) => ({ default: m.HierarchyPage })));

import { Loading, Misconfigured } from './status.tsx';

function useRouteName(): string {
  return useCurrentRow()?.name ?? '';
}

export function RecordListPage(props: PageProps): ReactNode {
  // The route's `hierarchy` prop chooses the presentation (spec p2/22 → Hierarchy).
  const mode = hierarchyMode(props);
  if (mode === 'tree')
    return (
      <Suspense fallback={null}>
        <HierarchyPage {...props} />
      </Suspense>
    );
  if (mode === 'scoped') return <HierarchyList {...props} />;
  return <StandardListPage {...props} />;
}

/**
 * A list scoped to the branch selected in the app tree (kn-dev spec p2/42 R9): the records of
 * this collection under the selected node, by `scopeFilter` over the tree's levels.
 */
function HierarchyList(props: PageProps) {
  const t = useT();
  const scope = useHierarchySelection();
  const collection = text(props.collection);
  const filter = scope === null || collection === null ? null : scopeFilter(scope.levels, collection, scope.selected);
  if (scope === null || filter === null) return <p className="p-4">{t('shell.hierarchy.selectScope')}</p>;
  return <StandardListPage {...props} scope={filter} />;
}

/**
 * The list is the core's (kn-dev spec p8/34 R1): a `component` target with the row's `params` as
 * props, the path's parameters and the address's query, as the apple renderer opens it. The page is
 * keyed by route and props, not the query: back, forward and a link to the same list reach the open
 * session.
 */
function StandardListPage({ scope, ...props }: PageProps & { readonly scope?: object | undefined }): ReactNode {
  const route = useRouteName();
  const row = useCurrentRow();
  const pathParams = useParams();
  const [search] = useSearchParams();
  const writeAddress = useAddressWriter();
  const collection = text(props.collection);
  const routes = routeNames(props.routes);
  const slots = useRouteSlots(props.slots, collection);
  useRealtimeCollection(collection);
  const registry = useMemo(() => withShellBlocks(), []);
  const target = row === undefined ? undefined : parseTarget(row.target);
  const given = target?.kind === 'component' ? target.params : {};
  // The route list is selectable (kn-dev spec p8/26 R1): the core draws the column only when the
  // caller has a selection action or Export. A list that chooses a row for a state entry is not.
  const raw = given.selectState === undefined ? { selectable: true, ...given } : given;
  const fixed = raw.fixedFilters;
  const componentProps =
    scope === undefined ? raw : { ...raw, fixedFilters: [...(Array.isArray(fixed) ? fixed : []), scope] };
  const params = Object.fromEntries(
    Object.entries(pathParams).filter((entry): entry is [string, string] => entry[1] !== undefined),
  );
  // The first value of a repeated parameter, as `URLSearchParams.get` reads it.
  const query = Object.fromEntries([...search.keys()].map((name) => [name, search.get(name) ?? '']));
  return (
    <RecordPageProvider routes={routes ?? undefined} toolbar={slots.toolbar}>
      <CoreView
        key={JSON.stringify([route, params, componentProps])}
        target={{ component: { key: 'kn.record-list', props: componentProps }, params, query }}
        options={{ area: row?.area === 'setup' ? 'setup' : 'app', page: true }}
        registry={registry}
        onQuery={writeAddress}
      />
      <PaneApprovalEvents />
    </RecordPageProvider>
  );
}

export function RecordDetailPage(props: PageProps): ReactNode {
  const route = useRouteName();
  const collection = text(props.collection);
  const id = text(props.id);
  const routes = routeNames(props.routes);
  const slots = useRouteSlots(props.slots, collection);
  const { tab, onTabChange } = useTabParam();
  useRealtimeCollection(collection);
  if (collection === null || id === null || routes === null) {
    return <Misconfigured route={route} />;
  }
  const actions = textList(props.actions);
  // Without a `detail.page` view, the collection's default record page (kn-dev spec
  // ops/ui-ledger R23); the standalone page is its fallback.
  const standard = (
    <DefaultRecordPage
      collection={collection}
      id={id}
      fallback={<RecordDetail collection={collection} id={id} routes={routes} actions={actions} />}
    />
  );
  const view = slots.page('detail.page');
  return (
    <RecordPageProvider
      routes={routes}
      actions={actions}
      slotActions={slots.actions}
      tabs={slots.tabs}
      tab={tab}
      onTabChange={onTabChange}
      rail={slots.rail}
    >
      {view === null ? standard : <AssignedView name={view.name} area={view.area} notFound={standard} addressed />}
      <ApprovalEvents collection={collection} id={id} />
    </RecordPageProvider>
  );
}

/** The query member `values`: a JSON object of field name to value; anything else is ignored. */
function urlValues(member: string | null): Readonly<Record<string, unknown>> | undefined {
  if (member === null) {
    return undefined;
  }
  try {
    const parsed: unknown = JSON.parse(member);
    return typeof parsed === 'object' && parsed !== null && !Array.isArray(parsed)
      ? (parsed as Readonly<Record<string, unknown>>)
      : undefined;
  } catch {
    return undefined;
  }
}

/** The query member `returnTo`: a record's `{collection, id}`, never a URL; else ignored. */
function returnRecord(member: string | null): { readonly collection: string; readonly id: string } | undefined {
  const parsed = urlValues(member);
  const collection = parsed?.collection;
  const id = parsed?.id;
  return typeof collection === 'string' && collection !== '' && typeof id === 'string' && id !== ''
    ? { collection, id }
    : undefined;
}

export function RecordFormPage(props: PageProps): ReactNode {
  const route = useRouteName();
  const collection = text(props.collection);
  const routes = routeNames(props.routes);
  const slots = useRouteSlots(props.slots, collection);
  const [query] = useSearchParams();
  const id = text(props.id);
  const view = slots.page('form.page');
  // The definition says when the form is the core's: a create of a collection with `onCreate`
  // related lists, whose rows it draws as drafts (kn-dev spec p8/32 R4c), and a create or an edit of
  // one with a derived field, whose live preview only the core has (p8/16 R19). A failed read falls
  // to the standard form, which shows it.
  const standalone = collection !== null && routes !== null && view === null;
  const definition = useCollectionDefinition(collection ?? '', { enabled: standalone });
  if (collection === null || routes === null) {
    return <Misconfigured route={route} />;
  }
  if (standalone && definition.isPending) {
    return <Loading />;
  }
  const lines = id === null && (definition.data?.relatedLists ?? []).some((entry) => entry.onCreate === true);
  // A caller who may not read a source is served no expression (p8/16 R18): nothing to preview.
  const derives = (definition.data?.fields ?? []).some((field) => typeof field.derive?.expression === 'string');
  // Kn-dev spec p8/23 R12: what a `create-related` link names, for a create.
  const startValues = id === null ? urlValues(query.get('values')) : undefined;
  const returnTo = id === null ? returnRecord(query.get('returnTo')) : undefined;
  const standard = (
    <RecordForm
      collection={collection}
      routes={routes}
      {...(id === null ? {} : { id })}
      {...(startValues === undefined ? {} : { startValues })}
      {...(returnTo === undefined ? {} : { returnTo })}
      fieldControls={fieldControls(props.fieldControls)}
    />
  );
  return (
    <RecordPageProvider routes={routes} sections={slots.sections}>
      {view !== null ? (
        <AssignedView name={view.name} area={view.area} notFound={standard} addressed />
      ) : lines || derives ? (
        <CoreRecordForm />
      ) : (
        standard
      )}
    </RecordPageProvider>
  );
}

/**
 * The form page the core draws (kn-dev specs p8/32 R4c, p8/16 R19): its `kn.record-form` component
 * target with the row's `params` as props, the path's parameters and the address's query
 * (`values`, `returnTo`), as the apple renderer opens it.
 */
function CoreRecordForm(): ReactNode {
  const route = useRouteName();
  const row = useCurrentRow();
  const pathParams = useParams();
  const [search] = useSearchParams();
  const writeAddress = useAddressWriter();
  const registry = useMemo(() => withShellBlocks(), []);
  const target = row === undefined ? undefined : parseTarget(row.target);
  const componentProps = target?.kind === 'component' ? target.params : {};
  const params = Object.fromEntries(
    Object.entries(pathParams).filter((entry): entry is [string, string] => entry[1] !== undefined),
  );
  const values = Object.fromEntries([...search.keys()].map((name) => [name, search.get(name) ?? '']));
  return (
    <CoreView
      key={JSON.stringify([route, params, componentProps, values])}
      target={{ component: { key: 'kn.record-form', props: componentProps }, params, query: values }}
      options={{ area: row?.area === 'setup' ? 'setup' : 'app', page: true }}
      registry={registry}
      onQuery={writeAddress}
    />
  );
}
