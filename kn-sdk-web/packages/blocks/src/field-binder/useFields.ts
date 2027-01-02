/** What the binder reads: definitions as they are needed, and one sample read per opened relationship. */
import { type CollectionSchemaField, type JsonApiResource, records } from '@kn/sdk';
import { collectionSchemaQuery, recordKeys, useApi, useRecord } from '@kn/sdk/react';
import { useLocale, useT } from '@kn/ui';
import { useQueries } from '@tanstack/react-query';
import { useMemo, useState } from 'react';
import { useBlocks } from '../context.tsx';
import { isRecordId, objectPermission } from '../fields.ts';
import { type Definitions, type FieldSet, fieldSet, resolvePath, targetOf } from './model.ts';
import type { FieldSample, SampleWords } from './sample.ts';

/** The definitions of `names`: absent while read, null when the caller cannot read one (R14). */
export function useDefinitions(
  names: readonly string[],
  /** A collection not saved yet, or a caller's own list, in place of a served definition. */
  own?: FieldSet | undefined,
): Definitions {
  const client = useApi();
  const { permissions } = useBlocks();
  const wanted = [...new Set(names)].filter((name) => name !== own?.collection);
  const readable = wanted.filter((name) => objectPermission(permissions, name).canRead);
  const answers = useQueries({ queries: readable.map((name) => collectionSchemaQuery(client, name)) });
  // The map changes only when an answer does: the tree's rows are derived from it.
  const stamp = answers.map((answer) => `${answer.dataUpdatedAt}:${answer.isError}`).join('|');
  // biome-ignore lint/correctness/useExhaustiveDependencies: `stamp` and the names stand for the answers
  return useMemo(() => {
    const found = new Map<string, FieldSet | null>();
    if (own !== undefined) found.set(own.collection, own);
    for (const name of wanted) if (!readable.includes(name)) found.set(name, null);
    readable.forEach((name, index) => {
      const answer = answers[index];
      if (answer?.data !== undefined) found.set(name, fieldSet(answer.data, permissions));
      else if (answer?.isError) found.set(name, null);
    });
    // A reference to a collection the caller cannot read is known not to open before anyone tries (R14).
    for (const field of [...found.values()].flatMap((set) => set?.fields ?? [])) {
      const target = targetOf(field);
      if (target !== undefined && !found.has(target) && !objectPermission(permissions, target).canRead)
        found.set(target, null);
    }
    return found;
  }, [stamp, wanted.join('|'), readable.join('|'), own, permissions]);
}

/** The definitions a set of stored paths passes through, so each has its label (R6). */
export function usePathDefinitions(
  root: string | null,
  paths: readonly string[],
  own?: FieldSet | undefined,
): Definitions {
  const [read, setRead] = useState<readonly string[]>([]);
  const definitions = useDefinitions(root === null ? [] : [root, ...read], own);
  const missing = paths.flatMap((path) => {
    const resolved = root === null ? null : resolvePath(path, root, definitions);
    return resolved?.state === 'pending' && resolved.needs !== root && !read.includes(resolved.needs)
      ? [resolved.needs]
      : [];
  });
  // Each definition that arrives may name the next one; React renders again at once.
  if (missing.length > 0) setRead([...new Set([...read, ...missing])]);
  return definitions;
}

/**
 * The field a stored path ends at, as an editor of its format needs it: undefined while its
 * definitions are read, null when there is none the caller can see.
 */
export function usePathField(root: string, path: string): CollectionSchemaField | null | undefined {
  const named = root !== '' && path !== '';
  const definitions = usePathDefinitions(named ? root : null, named ? [path] : []);
  if (!named) return null;
  const resolved = resolvePath(path, root, definitions);
  if (resolved.state === 'pending') return undefined;
  return resolved.state === 'known' ? (resolved.segments.at(-1) ?? null) : null;
}

/**
 * `sample` with the records of the opened relationships: one read of the same record with `include`
 * per relationship not already there (R15). Without a record, or for a record not saved, none.
 */
export function useSampleReads(sample: FieldSample | undefined, opened: readonly string[]): FieldSample | undefined {
  const client = useApi();
  const paths = sample === undefined || sample.record.id === '' ? [] : opened.filter((path) => !holds(sample, path));
  const answers = useQueries({
    queries: paths.map((path) => ({
      queryKey: [
        ...recordKeys.one(client.slug, sample?.collection ?? '', sample?.record.id ?? '', [['include', path]]),
        'field-binder',
      ],
      queryFn: async ({ signal }: { readonly signal: AbortSignal }) => {
        const answer = await records(client, sample?.collection ?? '').get(sample?.record.id ?? '', {
          include: [path],
          signal,
        });
        return (answer.document.included ?? []) as readonly JsonApiResource[];
      },
      retry: false,
      staleTime: 60_000,
    })),
  });
  if (sample === undefined) return undefined;
  const read = answers.flatMap((answer) => answer.data ?? []);
  return read.length === 0 ? sample : { ...sample, included: [...(sample.included ?? []), ...read] };
}

/** Whether every record on `path` is known, or the path stops at an empty reference. */
function holds(sample: FieldSample, path: string): boolean {
  let record: JsonApiResource | undefined = sample.record;
  for (const name of path.split('.')) {
    const relationship: { readonly data?: unknown } | undefined = record?.relationships?.[name];
    const linkage = relationship?.data;
    if (linkage === null) return true;
    if (typeof linkage !== 'object' || linkage === undefined || Array.isArray(linkage)) return false;
    const { type, id } = linkage as { readonly type: string; readonly id: string };
    record = sample.included?.find((row) => row.type === type && row.id === id);
    if (record === undefined) return false;
  }
  return true;
}

/** The words and locale a sample value is written with. */
export function useSampleWords(): SampleWords {
  const t = useT();
  const locale = useLocale() ?? new Intl.NumberFormat().resolvedOptions().locale;
  return useMemo(
    () => ({
      locale,
      timeZone: new Intl.DateTimeFormat().resolvedOptions().timeZone,
      yes: t('blocks.filterBuilder.true'),
      no: t('blocks.filterBuilder.false'),
    }),
    [locale, t],
  );
}

/** A type's icon by the catalog's renderer key; a type without one shows the default. */
const ICONS: Readonly<Record<string, string>> = {
  text: 'type',
  textarea: 'text',
  rich_text: 'text',
  integer: 'hash',
  number: 'hash',
  percent: 'percent',
  money: 'banknote',
  checkbox: 'toggle-left',
  date: 'calendar',
  datetime: 'clock',
  picklist: 'list',
  multi_picklist: 'list-checks',
  reference: 'link',
  json: 'braces',
  email: 'mail',
  phone: 'phone',
  url: 'globe',
  geolocation: 'map-pin',
};

export const typeIcon = (field: CollectionSchemaField, renderer: string): string =>
  field.computed === true && field.returnType !== undefined ? 'square-function' : (ICONS[renderer] ?? 'type');

/** A collection's name from what a config item stores: the name itself, or its id. */
export function useCollectionName(stored: string | undefined): {
  readonly name: string | undefined;
  readonly loading: boolean;
} {
  const byId = stored !== undefined && isRecordId(stored);
  const read = useRecord('collections', stored ?? '', { enabled: byId, staleTime: 60_000 });
  if (!byId) return { name: stored, loading: false };
  const name: unknown = read.data?.record?.attributes?.name;
  return { name: typeof name === 'string' ? name : undefined, loading: read.isPending };
}
