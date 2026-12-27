// The app's tree (kn-dev spec p2/42 C5, R4, R5, R9, R10): a `kn.record-list` route's deprecated
// `hierarchy: tree` becomes the `kn.tree` block of its `ui-hierarchies` row beside the selected
// node's record, the pair the seeded view (`kn.grid` of `kn.tree` and `kn.record-detail`) holds.
// On `core.app.home` the app chrome keeps the frame beside every app page; a scoped list reads
// its selection. Nothing here reads a whole collection: the block reads a level at a time.
import { RecordDetail, RecordPageProvider, RouteLink, Tree, type TreeSelectPayload } from '@kn/blocks';
import { fieldValue, type JsonApiListDocument } from '@kn/sdk';
import { useApi } from '@kn/sdk/react';
import { Skeleton, useT } from '@kn/ui';
import { useQuery } from '@tanstack/react-query';
import { type ReactNode, useCallback, useContext, useMemo, useState } from 'react';
import { useCurrentRow, useShellNavigation } from '../router/navigation.ts';
import { type PageProps, routeNames } from '../router/params.ts';
import { parseTarget } from '../router/targets.ts';
import { AssignedView, useRouteSlots } from '../slots/slots.tsx';
import { type HierarchyRef, type HierarchyRow, hierarchyMode, hierarchyRef, treeFor } from './hierarchyMode.ts';
import { Selection } from './hierarchySelection.ts';

/** The tenant's trees, read as config rows: their names and levels only. */
function useHierarchies() {
  const client = useApi();
  return useQuery({
    queryKey: ['kn', client.slug, 'records', 'ui-hierarchies', 'list', 'shell-trees'],
    staleTime: 60_000,
    queryFn: async ({ signal }) => {
      const answer = await client.get<JsonApiListDocument>('/api/ui-hierarchies', {
        query: [
          ['fields[ui-hierarchies]', 'name,displayName,levels'],
          ['sort', 'name'],
          ['page[size]', '100'],
        ],
        signal,
      });
      return answer.data.data.flatMap((row): HierarchyRow[] => {
        const name = fieldValue(row, 'name');
        const levels = fieldValue(row, 'levels');
        const displayName = fieldValue(row, 'displayName');
        return typeof name === 'string' && Array.isArray(levels)
          ? [{ name, displayName: typeof displayName === 'string' ? displayName : name, levels }]
          : [];
      });
    },
  });
}

export function HierarchyFrame({ tree, children }: { readonly tree: HierarchyRef; readonly children: ReactNode }) {
  const t = useT();
  const navigation = useShellNavigation();
  const current = useCurrentRow();
  const rows = useHierarchies();
  const [selected, setSelected] = useState<TreeSelectPayload | null>(null);
  const row = rows.data === undefined ? undefined : treeFor(rows.data, tree);
  const target = current === undefined ? undefined : parseTarget(current.target);
  const scopedHere = target?.kind === 'component' && hierarchyMode(target.params) === 'scoped';
  const onSelect = useCallback(
    (payload: TreeSelectPayload | null) => {
      setSelected(payload);
      // A choice on another page shows the record at home; a scoped list stays and narrows (R9).
      if (payload !== null && !scopedHere && current?.name !== 'core.app.home') {
        navigation.navigate('core.app.home');
      }
    },
    [navigation, scopedHere, current?.name],
  );
  const value = useMemo(() => (row ? { tree: row.name, levels: row.levels, selected } : null), [row, selected]);
  const title = tree.title ?? row?.displayName ?? t('shell.hierarchy.name');
  return (
    <Selection.Provider value={value}>
      <div className="grid min-w-0 flex-1 content-start gap-4 p-3 md:grid-cols-[minmax(14rem,19rem)_minmax(0,1fr)]">
        <nav
          aria-label={title}
          className="min-w-0 rounded-md border border-border p-3 kn-frame-sticky md:sticky md:self-start"
          data-testid="hierarchy-frame"
        >
          <h2 className="mb-2 font-semibold">{title}</h2>
          {rows.isError ? (
            <p role="alert">{t('shell.hierarchy.loadError')}</p>
          ) : row === undefined ? (
            <Skeleton className="h-8 w-full" />
          ) : row === null ? (
            <p role="alert" data-testid="hierarchy-missing">
              {t('shell.hierarchy.missing')}
            </p>
          ) : (
            <Tree
              hierarchy={row.name}
              breadcrumbs
              persistKey={`${row.name}:app`}
              onSelect={onSelect}
              testId="hierarchy-tree"
            />
          )}
        </nav>
        <div className="min-w-0">{children}</div>
      </div>
    </Selection.Provider>
  );
}

/** A tree route's page: the selected node's record, or a prompt (R4). Outside the home frame, its own frame. */
export function HierarchyPage(props: PageProps) {
  const inFrame = useContext(Selection) !== null;
  const ref = hierarchyRef(props);
  if (inFrame || ref === null) return <SelectedRecord {...props} />;
  return (
    <HierarchyFrame tree={ref}>
      <SelectedRecord {...props} />
    </HierarchyFrame>
  );
}

function SelectedRecord(props: PageProps) {
  const t = useT();
  const selection = useContext(Selection);
  const target = selection?.selected ?? null;
  const routes = routeNames(props.routes);
  const slots = useRouteSlots(true, target?.collection ?? null);
  const assigned = slots.page('detail.page');
  if (target === null || routes === null) {
    return (
      <p className="p-4" data-testid="hierarchy-select">
        {t('shell.hierarchy.select')}
      </p>
    );
  }
  const fallback = <RecordDetail key={target.id} collection={target.collection} id={target.id} routes={routes} />;
  return (
    <section aria-label={t('shell.hierarchy.selected')} className="min-w-0">
      <div className="mb-3 flex flex-wrap items-center justify-end gap-2 text-sm">
        <RouteLink route={routes.detail} params={{ collection: target.collection, id: target.id }}>
          {t('shell.hierarchy.open')}
        </RouteLink>
      </div>
      <RecordPageProvider routes={routes} tabs={slots.tabs} rail={slots.rail}>
        {assigned ? (
          <AssignedView
            key={target.id}
            name={assigned.name}
            area={assigned.area}
            params={{ id: target.id, collection: target.collection }}
            notFound={fallback}
          />
        ) : (
          fallback
        )}
      </RecordPageProvider>
    </section>
  );
}
