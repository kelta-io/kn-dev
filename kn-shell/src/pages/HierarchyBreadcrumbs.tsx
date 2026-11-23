import { displayValue } from '@kn/blocks';
import { useCollectionDefinition, useRecord } from '@kn/sdk/react';
import { useT } from '@kn/ui';
import { Link, useParams, useSearchParams } from 'react-router';
import { useCurrentRow } from '../router/navigation.ts';
import { mayOpen } from '../router/table.ts';
import { parseTarget } from '../router/targets.ts';
import { useShell } from '../shell/context.tsx';
import type { DirectoryRow, ListScope } from './directoryRecords.ts';

export const directoryHome = 'core.app.home';

export function ancestorPath(entry: DirectoryRow | undefined, index: Map<string, DirectoryRow>) {
  const path: DirectoryRow[] = [];
  const seen = new Set<string>();
  while (entry && !seen.has(entry.id)) {
    seen.add(entry.id);
    path.unshift(entry);
    entry = index.get(entry.relationships.parent_node?.data?.id ?? '');
  }
  return path;
}

export function HierarchyBreadcrumbs({
  title,
  path,
  index,
  scopes,
  overview,
}: {
  title: string;
  path: DirectoryRow[];
  index: Map<string, DirectoryRow>;
  scopes: Record<string, ListScope[]>;
  overview: boolean;
}) {
  const { routes, permissions } = useShell();
  const row = useCurrentRow();
  const t = useT();
  const params = useParams();
  const [query] = useSearchParams();
  const target = parseTarget(row?.target);
  const component = target.kind === 'component' ? target : undefined;
  const collection = typeof component?.params.collection === 'string' ? component.params.collection : params.collection;
  const id = params.id;
  const isRecord = Boolean(
    id && collection && (component?.ref === 'kn.record-detail' || component?.ref === 'kn.record-form'),
  );
  const schema = useCollectionDefinition(collection ?? '', { enabled: isRecord });
  const list =
    collection &&
    routes.rows.find((r) => {
      const t = parseTarget(r.target);
      return (
        r.enabled &&
        r.area === 'app' &&
        mayOpen(r, permissions.systemPermissions) &&
        t.kind === 'component' &&
        t.ref === 'kn.record-list' &&
        t.params.collection === collection &&
        !r.path.includes(':')
      );
    });
  const rules = list ? (scopes[list.name] ?? []) : [];
  const fields = [
    ...new Set([schema.data?.displayField, ...rules.map((r) => r.field)].filter((f): f is string => Boolean(f))),
  ];
  const record = useRecord(collection ?? '', id ?? '', {
    enabled: isRecord && fields.length > 0 && !!schema.data,
    ...(isRecord && collection ? { fields: { [collection]: fields } } : {}),
    staleTime: 30000,
  }).data?.record;
  const home = routes.path(directoryHome);
  if (!home || !row) return null;
  const homeNode = (node: string) => `${home}?${new URLSearchParams({ node })}`;
  const crumbs: { label: string; to?: string }[] = [{ label: title, to: homeNode('root') }];
  let branch: DirectoryRow[] = [];
  if (row.name === directoryHome) branch = path;
  const listRules = scopes[row.name];
  if (listRules) {
    const rule = listRules.find((r) => r.field === query.get('scope')) ?? listRules[0];
    branch = ancestorPath(
      path
        .slice()
        .reverse()
        .find((r) => r.attributes.node_kind === rule?.kind),
      index,
    );
  }
  let scopeField: string | undefined;
  let directoryRecord = false;
  if (isRecord) {
    const nodes = Array.from(index.values());
    const same = (r: DirectoryRow, type: string | undefined, key: string | undefined) =>
      r.relationships.target_record?.data?.type === type && r.relationships.target_record?.data?.id === key;
    const own = nodes.find((r) => same(r, collection, id));
    directoryRecord = Boolean(own);
    let owner: DirectoryRow | undefined;
    for (const rule of rules) {
      const ref = record?.relationships?.[rule.field]?.data;
      if (!ref || Array.isArray(ref)) continue;
      const candidate = nodes.find((r) => r.attributes.node_kind === rule.kind && same(r, ref.type, ref.id));
      if (!candidate) continue;
      const inPath = path.some((node) => node.id === candidate.id);
      if (!owner || inPath) {
        owner = candidate;
        scopeField = rule.field;
      }
      if (inPath) break;
    }
    branch = ancestorPath(own ?? owner, index);
    if (own && component?.ref === 'kn.record-detail') branch = branch.slice(0, -1);
  }
  if (!overview) {
    crumbs.push(...branch.map((r) => ({ label: r.attributes.record_label, to: homeNode(r.id) })));
    if (isRecord && list && !directoryRecord) {
      const dest = routes.path(list.name);
      if (dest && (!rules.length || branch.length)) {
        const owner = branch.at(-1);
        crumbs.push({
          label: list.title ?? t('shell.hierarchy.records'),
          to: owner
            ? `${dest}?${new URLSearchParams({ node: owner.id, ...(scopeField ? { scope: scopeField } : {}) })}`
            : dest,
        });
      }
    }
    if (row.name !== directoryHome) {
      const label = record ? displayValue(record, schema.data) : (row.title ?? t('shell.hierarchy.record'));
      crumbs.push({
        label: component?.ref === 'kn.record-form' && record ? t('shell.hierarchy.edit', { label }) : label,
      });
    }
  }
  return (
    <nav aria-label={t('shell.hierarchy.breadcrumb')} className="hierarchy-breadcrumb">
      <ol>
        {crumbs.map((c, i) => (
          <li key={c.to ?? c.label}>
            {i > 0 && <span aria-hidden="true">{'›'}</span>}
            {i === crumbs.length - 1 || !c.to ? (
              <span aria-current="page">{c.label}</span>
            ) : (
              <Link to={c.to} state={{ breadcrumb: true }}>
                {c.label}
              </Link>
            )}
          </li>
        ))}
      </ol>
    </nav>
  );
}
