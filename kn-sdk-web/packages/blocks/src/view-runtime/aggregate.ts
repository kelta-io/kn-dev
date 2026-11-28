/**
 * The `aggregate` view source (kn-dev spec p2/43 R9–R12): its request, and the labels the runtime
 * adds to each group of the `record-aggregates` answer, so a chart or a table shows text, not ids.
 *
 * Every read is the caller's: the definition, the aggregate and the reference display values each
 * go through the record API, so read scope and field security decide what is seen. A reference key
 * the caller cannot read shows its id.
 */
import {
  type ApiClient,
  fetchCollectionDefinition,
  filterParam,
  isApiError,
  type QueryPair,
  recordPath,
} from '@kn/sdk';

type CollectionSchema = Awaited<ReturnType<typeof fetchCollectionDefinition>>;
type SchemaField = CollectionSchema['fields'][number];

export const AGGREGATE_MEASURES = ['sumOf', 'avgOf', 'minOf', 'maxOf'] as const;
export type AggregateMeasure = (typeof AGGREGATE_MEASURES)[number];

/** One aggregate read: the source with its bound values resolved. */
export interface AggregateSpec {
  readonly kind: 'aggregate';
  readonly collection: string;
  readonly groupBy: readonly string[];
  readonly timeBucket: string | undefined;
  readonly measures: Readonly<Partial<Record<AggregateMeasure, readonly string[]>>>;
  readonly filter: Readonly<Record<string, Readonly<Record<string, unknown>>>>;
  /** The runtime's zone; sent only with `timeBucket` (R10). */
  readonly timeZone: string;
}

/** The query of `GET /api/<collection>/_aggregate`, sorted by name. */
export function aggregatePairs(spec: AggregateSpec): QueryPair[] {
  const pairs: QueryPair[] = [];
  if (spec.groupBy.length > 0) {
    pairs.push(['groupBy', spec.groupBy.join(',')]);
  }
  for (const measure of AGGREGATE_MEASURES) {
    const fields = spec.measures[measure];
    if (fields !== undefined && fields.length > 0) {
      pairs.push([measure, fields.join(',')]);
    }
  }
  if (spec.timeBucket !== undefined) {
    pairs.push(['timeBucket', spec.timeBucket], ['timeZone', spec.timeZone]);
  }
  for (const [field, operations] of Object.entries(spec.filter)) {
    for (const [operator, value] of Object.entries(operations)) {
      pairs.push(filterParam(field, operator as never, value as never));
    }
  }
  return pairs.sort(([a], [b]) => (a < b ? -1 : a > b ? 1 : 0));
}

/** What a label needs from the host. */
export interface LabelContext {
  readonly client: ApiClient;
  /** A copy key's text; undefined shows the key. */
  readonly message: (key: string) => string | undefined;
  readonly timeZone: string;
  readonly locale?: string | undefined;
  readonly signal?: AbortSignal | undefined;
}

interface Group {
  readonly key: Readonly<Record<string, unknown>>;
  readonly [member: string]: unknown;
}

/** Reference display reads in one answer: at most this many ids per list request. */
const MAX_IDS_PER_READ = 100;

/**
 * The answer with `label` on each group (R12): one member per `groupBy` field. Without `groupBy`
 * the answer is returned as it came.
 */
export async function labelGroups(spec: AggregateSpec, document: unknown, context: LabelContext): Promise<unknown> {
  const attributes = attributesOf(document);
  if (attributes === null || spec.groupBy.length === 0) {
    return document;
  }
  const groups = Array.isArray(attributes.groups) ? (attributes.groups as Group[]) : [];
  const schema = await fetchCollectionDefinition(context.client, spec.collection, signalOf(context.signal)).catch(
    () => null,
  );
  const fields = new Map((schema?.fields ?? []).map((field) => [field.name, field]));
  const unit = typeof attributes.timeBucket === 'string' ? attributes.timeBucket : null;
  const zone = typeof attributes.timeZone === 'string' ? attributes.timeZone : context.timeZone;
  const references = new Map<string, Map<string, string>>();
  await Promise.all(
    spec.groupBy.map(async (name) => {
      const field = fields.get(name);
      if (field?.reference === undefined) {
        return;
      }
      const ids = [
        ...new Set(groups.map((group) => group.key[name]).filter((id): id is string => typeof id === 'string')),
      ];
      references.set(name, await displayValues(context, field.reference.target, ids));
    }),
  );
  const label = (name: string, value: unknown, first: boolean): string => {
    if (value === null || value === undefined) {
      return context.message('kn.chart.empty-key') ?? 'kn.chart.empty-key';
    }
    const field = fields.get(name);
    if (typeof value === 'boolean') {
      const key = value ? 'kn.value.true' : 'kn.value.false';
      return context.message(key) ?? key;
    }
    const text = String(value);
    if (field?.picklist !== undefined) {
      return field.picklist?.values?.find((option) => option.value === text)?.label ?? text;
    }
    const display = references.get(name);
    if (display !== undefined) {
      return display.get(text) ?? text;
    }
    if (first && unit !== null) {
      return bucketLabel(text, unit, zone, context.locale);
    }
    if (field !== undefined && isTimeField(field)) {
      return bucketLabel(text, field.type === 'DATE' ? 'day' : 'minute', zone, context.locale);
    }
    return text;
  };
  const labelled = groups.map((group) => ({
    ...group,
    label: Object.fromEntries(spec.groupBy.map((name, index) => [name, label(name, group.key[name], index === 0)])),
  }));
  const data = (document as { data: Record<string, unknown> }).data;
  return { ...(document as object), data: { ...data, attributes: { ...attributes, groups: labelled } } };
}

function isTimeField(field: SchemaField): boolean {
  return field.type === 'DATE' || field.type === 'DATETIME';
}

/** The display values of `ids` in `target`, read as the caller; an id it cannot read is left out. */
async function displayValues(
  context: LabelContext,
  target: string,
  ids: readonly string[],
): Promise<Map<string, string>> {
  const found = new Map<string, string>();
  if (ids.length === 0) {
    return found;
  }
  const schema = await fetchCollectionDefinition(context.client, target, signalOf(context.signal)).catch(() => null);
  const display = schema?.displayField ?? null;
  if (display === null) {
    return found;
  }
  for (let start = 0; start < ids.length; start += MAX_IDS_PER_READ) {
    const chunk = ids.slice(start, start + MAX_IDS_PER_READ);
    try {
      const answer = await context.client.get<{
        readonly data: readonly { id: string; attributes: Record<string, unknown> }[];
      }>(recordPath(target), {
        query: [filterParam('id', 'in', chunk), [`fields[${target}]`, display], ['page[size]', String(chunk.length)]],
        ...signalOf(context.signal),
      });
      for (const row of answer.data.data) {
        const value = row.attributes?.[display];
        if (typeof value === 'string' || typeof value === 'number') {
          found.set(row.id, String(value));
        }
      }
    } catch (error) {
      // A target the caller may not read shows ids (R12); anything else too, never the whole read.
      if (!isApiError(error)) {
        throw error;
      }
    }
  }
  return found;
}

const UNIT_FORMATS: Readonly<Record<string, Intl.DateTimeFormatOptions>> = {
  minute: { dateStyle: 'medium', timeStyle: 'short' },
  hour: { dateStyle: 'medium', timeStyle: 'short' },
  day: { dateStyle: 'medium' },
  week: { dateStyle: 'medium' },
  month: { month: 'long', year: 'numeric' },
  quarter: { month: 'short', year: 'numeric' },
  year: { year: 'numeric' },
};

/**
 * A bucket's start in the runtime's zone and locale, formatted for its unit (R12, R16). A `DATE`
 * key (`YYYY-MM-DD`) has no zone: it is formatted as the calendar date it names.
 */
export function bucketLabel(key: string, unit: string, zone: string, locale?: string): string {
  const dated = /^\d{4}-\d{2}-\d{2}$/.test(key);
  const instant = new Date(dated ? `${key}T00:00:00Z` : key);
  if (Number.isNaN(instant.getTime())) {
    return key;
  }
  const options = { ...(UNIT_FORMATS[unit] ?? UNIT_FORMATS.minute), timeZone: dated ? 'UTC' : zone };
  try {
    return new Intl.DateTimeFormat(locale, options).format(instant);
  } catch {
    return key;
  }
}

function attributesOf(document: unknown): Record<string, unknown> | null {
  if (typeof document !== 'object' || document === null) {
    return null;
  }
  const data = (document as { data?: unknown }).data;
  const attributes = typeof data === 'object' && data !== null ? (data as { attributes?: unknown }).attributes : null;
  return typeof attributes === 'object' && attributes !== null ? (attributes as Record<string, unknown>) : null;
}

function signalOf(signal: AbortSignal | undefined): { signal?: AbortSignal } {
  return signal === undefined ? {} : { signal };
}
