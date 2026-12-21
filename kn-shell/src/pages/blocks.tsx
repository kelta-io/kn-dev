// The record blocks as route pages (`kn.record-list`, `kn.record-detail`, `kn.record-form`;
// spec p1/11 → Page components): each reads its route row's `params` and renders the block. The
// detail also remembers the record for the app home's "Recent Items" and follows its approval
// events (kn-dev spec p3/12 C4).
import { RecordDetail, RecordForm, RecordList, RecordPageProvider } from '@kn/blocks';
import { useT } from '@kn/ui';
import { lazy, type ReactNode, Suspense, useEffect } from 'react';
import { useSearchParams } from 'react-router';
import { ApprovalEvents } from '../approvals/events.tsx';
import { recordVisit } from '../home/recent.ts';
import { useRealtimeCollection } from '../realtime/provider.tsx';
import { useCurrentRow } from '../router/navigation.ts';
import {
  fieldControls,
  filterSpecs,
  fixedFilters,
  type PageProps,
  routeNames,
  rowActions,
  rowParams,
  text,
  textList,
} from '../router/params.ts';
import { useShell } from '../shell/context.tsx';
import { AssignedView, DefaultRecordPage, useRouteSlots, useTabParam } from '../slots/slots.tsx';
import { hierarchyMode, scopeFilter } from './hierarchyMode.ts';
import { useHierarchySelection } from './hierarchySelection.ts';

const HierarchyPage = lazy(() => import('./HierarchyPage.tsx').then((m) => ({ default: m.HierarchyPage })));

import { Misconfigured } from './status.tsx';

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
  const fixed = [...(fixedFilters(props.fixedFilters) ?? []), filter];
  return <StandardListPage {...props} key={`${filter.field}:${filter.value}`} fixedFilters={fixed} />;
}

function StandardListPage(props: PageProps): ReactNode {
  const route = useRouteName();
  const collection = text(props.collection);
  const routes = routeNames(props.routes);
  const fixed = fixedFilters(props.fixedFilters);
  const slots = useRouteSlots(props.slots, collection);
  useRealtimeCollection(collection);
  if (collection === null || routes === null || fixed === null) {
    return <Misconfigured route={route} />;
  }
  return (
    <RecordPageProvider routes={routes} toolbar={slots.toolbar}>
      <RecordList
        collection={collection}
        routes={routes}
        title={text(props.title) ?? undefined}
        columns={textList(props.columns)}
        filters={filterSpecs(props.filters)}
        rowActions={rowActions(props.rowActions)}
        rowParams={rowParams(props.rowParams)}
        defaultSort={text(props.defaultSort) ?? undefined}
        fixedFilters={fixed}
        views={props.views === true}
        view={text(props.view) ?? undefined}
      />
    </RecordPageProvider>
  );
}

export function RecordDetailPage(props: PageProps): ReactNode {
  const route = useRouteName();
  const { localStorage, workspace } = useShell();
  const collection = text(props.collection);
  const id = text(props.id);
  const routes = routeNames(props.routes);
  const slots = useRouteSlots(props.slots, collection);
  const { tab, onTabChange } = useTabParam();
  useRealtimeCollection(collection);
  useEffect(() => {
    if (collection !== null && id !== null) {
      recordVisit(localStorage, workspace.slug, { collection, id });
    }
  }, [localStorage, workspace.slug, collection, id]);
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
      {view === null ? standard : <AssignedView name={view.name} area={view.area} notFound={standard} />}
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
  if (collection === null || routes === null) {
    return <Misconfigured route={route} />;
  }
  const id = text(props.id);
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
  const view = slots.page('form.page');
  return (
    <RecordPageProvider routes={routes} sections={slots.sections}>
      {view === null ? standard : <AssignedView name={view.name} area={view.area} notFound={standard} />}
    </RecordPageProvider>
  );
}
