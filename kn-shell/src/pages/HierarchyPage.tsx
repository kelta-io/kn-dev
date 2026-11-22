import { useT } from '@kn/ui';
// An opt-in list presentation for directory collections with a self lookup and typed target lookups.

import { RecordDetail, RecordPageProvider, RouteLink } from '@kn/blocks';
import { useApi } from '@kn/sdk/react';
import { type ReactNode, useContext, useEffect, useMemo, useState } from 'react';
import { Link, useLocation, useSearchParams } from 'react-router';
import { useCurrentRow, useShellNavigation } from '../router/navigation.ts';
import { type PageProps, routeNames } from '../router/params.ts';
import { useShell } from '../shell/context.tsx';
import { AssignedView, useRouteSlots } from '../slots/slots.tsx';
import { type DirectoryPreset, type DirectoryRow, directoryRecords, type ListScope } from './directoryRecords.ts';
import { ancestorPath, HierarchyBreadcrumbs } from './HierarchyBreadcrumbs.tsx';

import { Selection } from './hierarchySelection.ts';
export function HierarchyFrame({
  collection,
  title,
  children,
}: {
  collection: string;
  title: string;
  children: ReactNode;
}) {
  const navigation = useShellNavigation();
  const t = useT();
  const current = useCurrentRow()?.name ?? '';
  const [query] = useSearchParams();
  const breadcrumb = useLocation().state?.breadcrumb === true;
  const node = query.get('node');
  const overview = current === 'core.app.home' && node === 'root';
  const home = current === 'core.app.home';
  const [listScopes, setListScopes] = useState<Record<string, ListScope[]>>({});
  const { principal, workspace } = useShell();
  const storageKey = `hierarchy-selection:${workspace.slug}:${principal.userId ?? ''}:${collection}`;
  const [presetKey, setPreset] = useState('');
  const [presets, setPresets] = useState<DirectoryPreset[]>([]);
  const client = useApi();
  const [rows, setRows] = useState<DirectoryRow[]>([]);
  const [failure, setFailure] = useState(false);
  const [ready, setReady] = useState(false);
  const [term, setTerm] = useState('');
  const [id, select] = useState('');
  const [closed, collapse] = useState<Set<string>>(new Set());

  useEffect(() => {
    const controller = new AbortController();
    setReady(false);
    setFailure(false);
    setRows([]);
    try {
      select(sessionStorage.getItem(storageKey) ?? '');
    } catch {
      select('');
    }
    directoryRecords(client, collection, controller.signal)
      .then((result) => {
        if (!controller.signal.aborted) {
          setRows(result.rows);
          setPresets(result.presets);
          setListScopes(result.listScopes);
          setReady(true);
        }
      })
      .catch(() => {
        if (!controller.signal.aborted) setFailure(true);
      });
    return () => controller.abort();
  }, [client, collection, storageKey]);
  const index = useMemo(() => new Map(rows.map((row) => [row.id, row])), [rows]);
  const childRows = useMemo(() => {
    const groups = new Map<string, DirectoryRow[]>();
    for (const row of rows) {
      const parent = row.relationships?.parent_node?.data?.id;
      const key = parent && index.has(parent) ? parent : '';
      const group = groups.get(key) ?? [];
      group.push(row);
      groups.set(key, group);
    }
    return groups;
  }, [rows, index]);
  const search = term.trim().toLocaleLowerCase();
  const visible = new Set<string>();
  const matches = new Set<string>();
  const preset = presets.find((p) => p.key === presetKey);
  for (const row of rows) {
    if (preset && (preset.kind !== row.attributes.node_kind || !preset.statuses.includes(row.attributes.status)))
      continue;
    if (![row.attributes.record_label, row.attributes.search_key].some((s) => s?.toLocaleLowerCase().includes(search)))
      continue;
    matches.add(row.id);
    let ancestor: DirectoryRow | undefined = row;
    while (ancestor && !visible.has(ancestor.id)) {
      visible.add(ancestor.id);
      ancestor = index.get(ancestor.relationships?.parent_node?.data?.id ?? '');
    }
  }
  const first = !search && !preset ? childRows.get('')?.[0]?.id : matches.values().next().value;
  const wanted = node && index.has(node) ? node : id;
  const selected = overview ? undefined : index.get(visible.has(wanted) ? wanted : (first ?? ''));
  useEffect(() => {
    if (!node) return;
    if (breadcrumb) {
      setTerm('');
      setPreset('');
    }
    if (node !== 'root') {
      select(node);
      try {
        sessionStorage.setItem(storageKey, node);
      } catch {}
      collapse((old) => {
        const next = new Set(old);
        for (const row of ancestorPath(index.get(node), index)) next.delete(row.id);
        return next;
      });
    }
  }, [node, storageKey, index, breadcrumb]);
  function branch(parent: string, path: Set<string>): React.ReactNode {
    return (childRows.get(parent) ?? [])
      .filter((row) => visible.has(row.id) && !path.has(row.id))
      .map((row) => {
        const label = row.attributes.record_label;
        const nested = childRows.get(row.id)?.some((child) => visible.has(child.id));
        const expanded = Boolean(search || preset) || !closed.has(row.id);
        return (
          <li key={row.id}>
            <div className="flex items-center gap-1">
              {nested ? (
                <button
                  type="button"
                  aria-label={t(expanded ? 'shell.hierarchy.collapse' : 'shell.hierarchy.expand', { label })}
                  aria-expanded={expanded}
                  disabled={Boolean(search || preset)}
                  className="w-6"
                  onClick={() =>
                    collapse((old) => {
                      const next = new Set(old);
                      if (next.has(row.id)) next.delete(row.id);
                      else next.add(row.id);
                      return next;
                    })
                  }
                >
                  {expanded ? '▾' : '▸'}
                </button>
              ) : (
                <span className="w-6" />
              )}
              <button
                type="button"
                className={
                  'rounded px-2 py-1 text-left ' +
                  (selected?.id === row.id ? 'bg-accent font-semibold' : 'hover:bg-accent')
                }
                aria-current={selected?.id === row.id ? 'true' : undefined}
                onClick={() => {
                  select(row.id);
                  try {
                    sessionStorage.setItem(storageKey, row.id);
                  } catch {}
                  navigation.navigate(
                    home || !listScopes[current] ? 'core.app.home' : current,
                    {},
                    { query: { node: row.id } },
                  );
                }}
              >
                {label}
              </button>
            </div>
            {nested && expanded && (
              <ul className="ml-3 border-l border-border pl-1">{branch(row.id, new Set([...path, row.id]))}</ul>
            )}
          </li>
        );
      });
  }
  const path = ancestorPath(selected, index);
  return (
    <Selection.Provider value={{ selected, path, listScopes, ready, overview, roots: childRows.get('') ?? [] }}>
      <div className="grid min-w-0 flex-1 content-start gap-4 p-3 md:grid-cols-[minmax(14rem,19rem)_minmax(0,1fr)]">
        <nav
          aria-label={t('shell.hierarchy.name')}
          className="max-h-[45vh] overflow-y-auto rounded-md border border-border p-3 md:sticky md:top-16 md:max-h-[calc(100dvh-5rem)] md:self-start"
        >
          <h2 className="mb-2 font-semibold">{title}</h2>
          {presets.length > 0 && (
            <label className="block text-sm">
              {t('shell.hierarchy.show')}
              <select
                className="my-2 block w-full rounded border border-border bg-surface p-2"
                value={presetKey}
                onChange={(e) => setPreset(e.target.value)}
              >
                <option value="">{t('shell.hierarchy.all')}</option>
                {presets.map((p) => (
                  <option key={p.key} value={p.key}>
                    {p.label}
                  </option>
                ))}
              </select>
            </label>
          )}
          <label className="block">
            {t('shell.hierarchy.search')}
            <input
              type="search"
              className="my-2 block w-full rounded border border-border bg-surface p-2"
              value={term}
              onChange={(e) => setTerm(e.target.value)}
            />
          </label>
          {failure ? (
            <p role="alert">{t('shell.hierarchy.loadError')}</p>
          ) : !ready ? (
            <p>{t('shell.hierarchy.loading')}</p>
          ) : visible.size === 0 ? (
            <p>{t('shell.hierarchy.empty')}</p>
          ) : (
            <ul>{branch('', new Set())}</ul>
          )}
        </nav>
        <div className="min-w-0">
          <HierarchyBreadcrumbs title={title} index={index} path={path} scopes={listScopes} overview={overview} />
          {children}
        </div>
      </div>
    </Selection.Provider>
  );
}

export function HierarchyPage(props: PageProps) {
  const t = useT();
  const selection = useContext(Selection);
  const selected = selection?.selected;

  const ready = selection?.ready;
  const target = Object.entries(selected?.relationships ?? {}).find(
    ([key, rel]) => key.startsWith('target_') && rel.data,
  )?.[1].data;
  const routes = routeNames(props.routes);
  const slots = useRouteSlots(true, target?.type ?? null);
  const assigned = slots.page('detail.page');
  const fallback =
    target && routes ? <RecordDetail key={target.id} collection={target.type} id={target.id} routes={routes} /> : null;
  if (selection?.overview && ready)
    return (
      <section aria-label={t('shell.hierarchy.selected')} className="p-4">
        <h1 className="mb-3 text-xl font-semibold">{t('shell.hierarchy.roots')}</h1>
        <ul>
          {selection.roots.map((row) => (
            <li key={row.id}>
              <Link className="underline" to={`?${new URLSearchParams({ node: row.id })}`}>
                {row.attributes.record_label}
              </Link>
            </li>
          ))}
        </ul>
      </section>
    );
  return (
    <section aria-label={t('shell.hierarchy.selected')} className="min-w-0">
      {target && routes ? (
        <>
          <div className="mb-3 flex flex-wrap items-center justify-end gap-2 text-sm">
            <RouteLink route={routes.detail} params={{ collection: target.type, id: target.id }}>
              {t('shell.hierarchy.open')}
            </RouteLink>
          </div>
          <RecordPageProvider routes={routes} tabs={slots.tabs} rail={slots.rail}>
            {assigned ? (
              <AssignedView
                key={target.id}
                name={assigned.name}
                area={assigned.area}
                params={{ id: target.id, collection: target.type }}
                notFound={fallback}
              />
            ) : (
              fallback
            )}
          </RecordPageProvider>
        </>
      ) : (
        ready && <p>{t('shell.hierarchy.select')}</p>
      )}
    </section>
  );
}
