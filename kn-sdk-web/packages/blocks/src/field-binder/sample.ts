/** Sample values beside the binder's fields (kn-dev spec p8/40 R6, R15): from a record the surface holds. */
import { type CollectionSchemaField, fieldValue, type JsonApiResource } from '@kn/sdk';
import { builtInFormat } from '../field-display/model.ts';
import { type FormatContext, formatValue, type ValueFormat } from '../format/value.ts';

export interface FieldSample {
  /** The collection `record` is of; a sample of another collection is not used. */
  readonly collection: string;
  readonly record: JsonApiResource;
  readonly included?: readonly JsonApiResource[] | undefined;
}

export interface SampleWords extends FormatContext {
  readonly yes: string;
  readonly no: string;
}

/** The record a path of relationships leads to, among what was read; null when it is not there. */
function follow(sample: FieldSample, segments: readonly CollectionSchemaField[]): JsonApiResource | null {
  let record: JsonApiResource | null = sample.record;
  for (const segment of segments) {
    const linkage: unknown = record?.relationships?.[segment.name]?.data;
    if (typeof linkage !== 'object' || linkage === null || Array.isArray(linkage)) return null;
    const { type, id } = linkage as { readonly type: string; readonly id: string };
    record = sample.included?.find((row) => row.type === type && row.id === id) ?? null;
  }
  return record;
}

/** The value a path holds in the sample; undefined when the sample does not reach it. */
export function sampleValue(sample: FieldSample | undefined, segments: readonly CollectionSchemaField[]): unknown {
  const last = segments[segments.length - 1];
  if (sample === undefined || last === undefined) return undefined;
  const record = follow(sample, segments.slice(0, -1));
  return record === null ? undefined : fieldValue(record, last.name);
}

/** A value as short text, or null for one with no short form. */
export function valueText(
  value: unknown,
  field: Pick<CollectionSchemaField, 'type' | 'returnType' | 'picklist'>,
  format: ValueFormat | undefined,
  words: SampleWords,
): string | null {
  if (value === null || value === undefined || value === '') return null;
  if (typeof value === 'boolean') return value ? words.yes : words.no;
  if (Array.isArray(value)) {
    const parts = value.flatMap((item) => valueText(item, field, undefined, words) ?? []);
    return parts.length === 0 ? null : parts.join(', ');
  }
  if (typeof value === 'object') {
    const { amount, currency } = value as Readonly<Record<string, unknown>>;
    if (amount === undefined || typeof currency !== 'string') return null;
    return formatValue(amount, { kind: 'currency', ...format, currency }, words);
  }
  const option = field.picklist?.values?.find((candidate) => candidate.value === value);
  if (option !== undefined) return option.label ?? option.value;
  const shown = format ?? builtInFormat(field.type, field.returnType);
  return shown === undefined ? String(value) : formatValue(value, shown, words);
}

/** The sample text of a row; a reference shows the label its relationship or included record carries. */
export function sampleText(
  sample: FieldSample | undefined,
  segments: readonly CollectionSchemaField[],
  format: ValueFormat | undefined,
  words: SampleWords,
): string | null {
  const field = segments[segments.length - 1];
  if (sample === undefined || field === undefined) return null;
  if (field.reference !== undefined) return follow(sample, segments)?.meta?.displayLabel ?? null;
  return valueText(sampleValue(sample, segments), field, format, words);
}
