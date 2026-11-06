// The record blocks as route pages (`kn.record-list`, `kn.record-detail`, `kn.record-form`;
// spec p1/11 → Page components): each reads its route row's `params` and renders the block. The
// detail also remembers the record for the app home's "Recent Items".
import { RecordDetail, RecordForm, RecordList } from '@kn/blocks';
import { type ReactNode, useEffect } from 'react';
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
import { Misconfigured } from './status.tsx';

function useRouteName(): string {
  return useCurrentRow()?.name ?? '';
}

export function RecordListPage(props: PageProps): ReactNode {
  const route = useRouteName();
  const collection = text(props.collection);
  const routes = routeNames(props.routes);
  const fixed = fixedFilters(props.fixedFilters);
  useRealtimeCollection(collection);
  if (collection === null || routes === null || fixed === null) {
    return <Misconfigured route={route} />;
  }
  return (
    <RecordList
      collection={collection}
      routes={routes}
      title={text(props.title) ?? undefined}
      columns={textList(props.columns)}
      filters={filterSpecs(props.filters)}
      rowActions={rowActions(props.rowActions)}
      defaultSort={text(props.defaultSort) ?? undefined}
      fixedFilters={fixed}
    />
  );
}

export function RecordDetailPage(props: PageProps): ReactNode {
  const route = useRouteName();
  const { localStorage, workspace } = useShell();
  const collection = text(props.collection);
  const id = text(props.id);
  const routes = routeNames(props.routes);
  useRealtimeCollection(collection);
  useEffect(() => {
    if (collection !== null && id !== null) {
      recordVisit(localStorage, workspace.slug, { collection, id });
    }
  }, [localStorage, workspace.slug, collection, id]);
  if (collection === null || id === null || routes === null) {
    return <Misconfigured route={route} />;
  }
  return <RecordDetail collection={collection} id={id} routes={routes} actions={textList(props.actions)} />;
}

export function RecordFormPage(props: PageProps): ReactNode {
  const route = useRouteName();
  const collection = text(props.collection);
  const routes = routeNames(props.routes);
  if (collection === null || routes === null) {
    return <Misconfigured route={route} />;
  }
  const id = text(props.id);
  return (
    <RecordForm
      collection={collection}
      routes={routes}
      {...(id === null ? {} : { id })}
      fieldControls={fieldControls(props.fieldControls)}
    />
  );
}
