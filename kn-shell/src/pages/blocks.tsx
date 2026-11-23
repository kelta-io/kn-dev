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
import { ModuleRecordActions } from '../router/recordActions.tsx';
import { useShell } from '../shell/context.tsx';
import { AssignedView, useRouteSlots, useTabParam } from '../slots/slots.tsx';
import { hierarchyMode } from './hierarchyMode.ts';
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

function HierarchyList(props: PageProps) {
  const t = useT();
  const scope = useHierarchySelection();
  const route = useRouteName();
  const [params, setParams] = useSearchParams();
  if (!scope?.ready) return <p className="p-4">{t('shell.hierarchy.wait')}</p>;
  const options = scope.listScopes[route] ?? [];
  const rule = options.find((option) => option.field === params.get('scope')) ?? options[0];
  const owner = scope.path
    .slice()
    .reverse()
    .find((row) => row.attributes.node_kind === rule?.kind);
  const id = owner?.relationships.target_record?.data?.id;
  if (!rule || !id || !owner) return <p className="p-4">{t('shell.hierarchy.selectScope')}</p>;
  const fixed = [...(fixedFilters(props.fixedFilters) ?? []), { field: rule.field, op: 'eq', value: id }];
  return (
    <div>
      <div className="flex flex-wrap items-center gap-3 px-4 pt-4">
        <strong>{owner.attributes.record_label}</strong>
        {options.length > 1 && (
          <select
            aria-label={t('shell.hierarchy.relationship')}
            value={rule.field}
            onChange={(e) => {
              const next = new URLSearchParams(params);
              next.set('scope', e.target.value);
              setParams(next);
            }}
            className="rounded border border-border bg-surface p-2"
          >
            {options.map((option) => (
              <option key={option.field} value={option.field}>
                {option.label}
              </option>
            ))}
          </select>
        )}
      </div>
      <StandardListPage {...props} key={id + rule.field} fixedFilters={fixed} />
    </div>
  );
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
  const standard = <RecordDetail collection={collection} id={id} routes={routes} actions={actions} />;
  const view = slots.page('detail.page');
  // Its module record actions (kn-dev spec p4/08 C10), wherever the detail is mounted from.
  return (
    <ModuleRecordActions source={actions}>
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
    </ModuleRecordActions>
  );
}

export function RecordFormPage(props: PageProps): ReactNode {
  const route = useRouteName();
  const collection = text(props.collection);
  const routes = routeNames(props.routes);
  const slots = useRouteSlots(props.slots, collection);
  if (collection === null || routes === null) {
    return <Misconfigured route={route} />;
  }
  const id = text(props.id);
  const standard = (
    <RecordForm
      collection={collection}
      routes={routes}
      {...(id === null ? {} : { id })}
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
