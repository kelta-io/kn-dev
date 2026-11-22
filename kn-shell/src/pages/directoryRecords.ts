// The directory is a read model. Join only caller-readable fields and use the same API client as record details.
import { type ApiClient, fetchAllPages, isApiError } from '@kn/sdk';

type Link = { type: string; id: string };
type Data = {
  id: string;
  type: string;
  attributes: Record<string, unknown>;
  relationships?: Record<string, { data?: Link | null }>;
};
type Binding = Record<string, Data | undefined>;
type Join = { as: string; source: string; from: string; on?: string; optional?: boolean };
type Branch = {
  source: string;
  status?: string;
  history?: { source: string; owner: string; subject: string; date?: string };
  allowed?: Record<string, string[]>;
  joins: Join[];
  key: string[];
  parent: string[];
  label: string;
  target: string;
  fallback?: string;
  search: string;
  kind: string;
};
export type DirectoryPreset = { key: string; label: string; kind: string; statuses: string[] };
export type DirectoryRow = {
  id: string;
  attributes: { record_label: string; node_kind: string; search_key: string; status: string };
  relationships: Record<string, { data: Link | null }>;
};
export type ListScope = { kind: string; field: string; label: string };
type Definition = {
  listScopes?: Record<string, ListScope[]>;
  sources: Record<
    string,
    { collection: string; fields: string[]; active?: boolean; filters?: Record<string, string[]> }
  >;
  branches: Branch[];
  presets?: DirectoryPreset[];
  eventSource?: string;
};
function value(context: Binding, path: string) {
  const [alias, field] = path.split('.');
  const row = alias ? context[alias] : undefined;
  if (!row || !field) return '';
  if (field === 'id') return row.id;
  return String(row.relationships?.[field]?.data?.id ?? row.attributes[field] ?? '');
}
export async function directoryRecords(
  client: ApiClient,
  collection: string,
  signal: AbortSignal,
): Promise<{ rows: DirectoryRow[]; presets: DirectoryPreset[]; listScopes: Record<string, ListScope[]> }> {
  const config = await client.get<{ data: Data[] }>(`/api/${collection}`, {
    query: { 'filter[entry_key]': 'hierarchy-definition', 'page[size]': 1 },
    signal,
  });
  const def = config.data.data[0]?.attributes.definition as Definition | undefined;
  if (!def) throw Error('Directory definition unavailable');
  const data = new Map<string, Data[]>();
  const sources = Object.entries(def.sources);
  const today = new Date().toLocaleDateString('sv-SE');
  // Bound concurrency so a wide directory does not compete with the selected detail.
  for (let i = 0; i < sources.length; i += 3)
    await Promise.all(
      sources.slice(i, i + 3).map(async ([name, source]) => {
        if (!/^[a-z][a-z0-9_-]*$/.test(source.collection)) throw Error('Invalid directory collection');
        const records = await fetchAllPages<Data>(
          client,
          `/api/${source.collection}`,
          { [`fields[${source.collection}]`]: source.fields.join(','), 'page[size]': 200 },
          { signal },
        ).catch((error: unknown) => {
          if (isApiError(error) && error.status === 403) return [];
          throw error;
        });
        data.set(
          name,
          records.filter(
            (r) =>
              Object.entries(source.filters ?? {}).every(([f, v]) => v.includes(String(r.attributes[f]))) &&
              (!source.active ||
                ((!r.attributes.starts || String(r.attributes.starts) <= today) &&
                  (!r.attributes.ends || today < String(r.attributes.ends)))),
          ),
        );
      }),
    );
  const rows = new Map<string, DirectoryRow>();
  const indexes = new Map<string, Map<string, Data>>();
  const events = new Map((data.get(def.eventSource ?? '') ?? []).map((r) => [r.id, r]));
  const now = Date.now();
  for (const branch of def.branches) {
    const history = branch.history;
    const latest = new Map<string, { status: string; time: number; version: number }>();
    if (history)
      for (const r of data.get(history.source) ?? []) {
        const event = events.get(value({ r }, 'r.event'));
        if (!event) continue;
        const effective = String(event.attributes.effective_at);
        const date = history.date ? String(r.attributes[history.date]) : effective;
        if (history.date && date > today) continue;
        const time = Date.parse(date);
        if (!Number.isFinite(time) || (!history.date && time > now)) continue;
        const owner = value({ r }, `r.${history.owner}`),
          version = Number(event.attributes.aggregate_version);
        const prior = latest.get(owner);
        if (!prior || time > prior.time || (time === prior.time && version > prior.version))
          latest.set(owner, { time, version, status: String(r.attributes.stage).trim().toLowerCase() });
      }
    for (const base of data.get(branch.source) ?? []) {
      const ctx: Binding = { base };
      if (!Object.entries(branch.allowed ?? {}).every(([f, values]) => values.includes(value(ctx, `base.${f}`))))
        continue;
      let valid = true;
      for (const join of branch.joins) {
        const field = join.on ?? 'id',
          indexKey = `${join.source}.${field}`;
        let index = indexes.get(indexKey);
        if (!index) {
          index = new Map();
          for (const r of data.get(join.source) ?? []) index.set(value({ r }, `r.${field}`), r);
          indexes.set(indexKey, index);
        }
        const lookup = join.from
          .split('+')
          .map((p) => value(ctx, p))
          .join('/');
        ctx[join.as] = lookup ? index.get(lookup) : undefined;
        if (!ctx[join.as] && !join.optional) {
          valid = false;
          break;
        }
      }
      const target = ctx[branch.target] ?? ctx[branch.fallback ?? ''];
      if (!valid || !target) continue;
      const id = branch.key.map((p) => value(ctx, p)).join('/');
      const parent = branch.parent.map((p) => value(ctx, p)).join('/');
      rows.set(id, {
        id,
        attributes: {
          record_label: value(ctx, branch.label),
          node_kind: branch.kind,
          status: history
            ? (latest.get(value(ctx, history.subject))?.status ?? '')
            : branch.status
              ? value(ctx, branch.status)
              : '',
          search_key: value(ctx, branch.search),
        },
        relationships: {
          parent_node: { data: parent ? { type: collection, id: parent } : null },
          target_record: { data: { type: target.type, id: target.id } },
        },
      });
    }
  }
  return {
    rows: [...rows.values()].sort((a, b) => a.attributes.record_label.localeCompare(b.attributes.record_label)),
    presets: def.presets ?? [],
    listScopes: def.listScopes ?? {},
  };
}
