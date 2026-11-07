// The record blocks as route pages (`kn.record-list`, `kn.record-detail`, `kn.record-form`;
// spec p1/11 → Page components): each reads its route row's `params` and renders the block. The
// detail also remembers the record for the app home's "Recent Items".
import { RecordDetail, RecordForm, RecordList, RecordPageProvider } from '@kn/blocks';
import { type ReactNode, useCallback, useEffect } from 'react';
import { useSearchParams } from 'react-router';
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
  text,
  textList,
} from '../router/params.ts';
import { useShell } from '../shell/context.tsx';
import { AssignedView, useRouteSlots } from '../slots/slots.tsx';
import { Misconfigured } from './status.tsx';

function useRouteName(): string {
  return useCurrentRow()?.name ?? '';
}

export function RecordListPage(props: PageProps): ReactNode {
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
        defaultSort={text(props.defaultSort) ?? undefined}
        fixedFilters={fixed}
        views={props.views === true}
        view={text(props.view) ?? undefined}
      />
    </RecordPageProvider>
  );
}

/** The open tab, as `?tab=<name>` (spec p2/34 R21). */
function useTabParam(): { readonly tab: string | undefined; readonly onTabChange: (name: string) => void } {
  const [params, setParams] = useSearchParams();
  const onTabChange = useCallback(
    (name: string) => {
      setParams(
        (current) => {
          current.set('tab', name);
          return current;
        },
        { replace: true },
      );
    },
    [setParams],
  );
  return { tab: params.get('tab') ?? undefined, onTabChange };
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
    </RecordPageProvider>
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
