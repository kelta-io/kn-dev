/** Data hooks the blocks share: renderer keys and reference labels. */
import {
  type CollectionSchema,
  type CollectionSchemaField,
  fieldValue,
  isApiError,
  type JsonApiResource,
} from '@kn/sdk';
import type { FieldTypeEntry } from '@kn/sdk/react';
import { collectionSchemaQuery, recordsQuery, useApi, useFieldTypes, useRecords } from '@kn/sdk/react';
import { useQueries } from '@tanstack/react-query';
import { useCallback, useMemo } from 'react';
import { type CurrencyRow, displayValue, isRenderer, type Renderer } from './fields.ts';

const warned = new Set<string>();

/** Retry without includes when the server rejects the requested paths. */
export function includeRefused(error: unknown): boolean {
  return isApiError(error) && [400, 403, 413].includes(error.status ?? 0);
}

export interface Renderers {
  /** False while the `field-types` catalog loads. */
  readonly ready: boolean;
  /** The control's key: the entry's `renderer`. */
  rendererOf(field: CollectionSchemaField): Renderer;
  /** A calendar can also recognize a canonical date from the collection schema. */
  calendarRendererOf(field: CollectionSchemaField): Renderer;
  /** The display's key: the entry's `formatter ?? renderer` (spec p2/05 D12). */
  formatterOf(field: CollectionSchemaField): Renderer;
  /** Catalog storage semantics, independent of the logical key or renderer. */
  storageTypeOf(field: CollectionSchemaField): FieldTypeEntry['storageType'];
  /** The suffixes of the entry's companions: the record serves each as `<field>_<suffix>`. */
  companionsOf(field: CollectionSchemaField): readonly string[];
}

const NO_COMPANIONS: readonly string[] = [];

function computedRenderer(field: CollectionSchemaField): Renderer {
  return field.returnType === 'BOOLEAN' ? 'checkbox' : field.returnType === 'NUMBER' ? 'number' : 'text';
}

function known(field: CollectionSchemaField, key: string | null | undefined): Renderer {
  if (isRenderer(key)) {
    return key;
  }
  const warning = `${field.type}:${String(key)}`;
  if (!warned.has(warning)) {
    warned.add(warning);
    console.warn(`@kn/blocks: no renderer '${String(key)}' for field type '${field.type}'; using text`);
  }
  return 'text';
}

/**
 * A field's renderer key from the `field-types` catalog (spec p1/03, X6). An unknown key, or a
 * type the catalog does not list, falls back to `text` with a console warning.
 */
export function useRenderers(options: { readonly enabled?: boolean } = {}): Renderers {
  const fieldTypes = useFieldTypes(options);
  const types = fieldTypes.data;
  const rendererOf = useCallback(
    (field: CollectionSchemaField): Renderer =>
      field.computed
        ? computedRenderer(field)
        : types === undefined
          ? 'text'
          : known(field, types.get(field.type)?.renderer),
    [types],
  );
  const calendarRendererOf = useCallback(
    (field: CollectionSchemaField): Renderer => {
      if (field.computed || types?.has(field.type)) return rendererOf(field);
      if (field.type === 'DATE') return 'date';
      if (field.type === 'DATETIME') return 'datetime';
      return rendererOf(field);
    },
    [rendererOf, types],
  );
  const formatterOf = useCallback(
    (field: CollectionSchemaField): Renderer => {
      if (field.computed) return computedRenderer(field);
      if (types === undefined) {
        return 'text';
      }
      const entry = types.get(field.type);
      return known(field, entry?.formatter ?? entry?.renderer);
    },
    [types],
  );
  const companionsOf = useCallback(
    (field: CollectionSchemaField): readonly string[] =>
      types?.get(field.type)?.companions.map((companion) => companion.suffix) ?? NO_COMPANIONS,
    [types],
  );
  const storageTypeOf = useCallback((field: CollectionSchemaField) => types?.get(field.type)?.storageType, [types]);
  // A failed catalog read is not fatal: every field renders as text.
  return { ready: !fieldTypes.isPending, rendererOf, calendarRendererOf, formatterOf, companionsOf, storageTypeOf };
}

export interface ReferenceTarget {
  readonly label: string;
  readonly collection: string;
  readonly id: string;
  readonly labelOnly?: boolean;
}

/** Target collection → target id → the target's display value. */
export type ReferenceLabels = ReadonlyMap<string, ReadonlyMap<string, ReferenceTarget>>;

function linkageOf(field: CollectionSchemaField, record: JsonApiResource) {
  if (!field.reference) return undefined;
  const data = record.relationships?.[field.name]?.data;
  if (data && !Array.isArray(data)) return data;

  const id = fieldValue(record, field.name);
  const type = field.reference.target;
  return type && typeof id === 'string' ? { type, id } : undefined;
}

function projectedLabel(field: CollectionSchemaField, record: JsonApiResource): string | undefined {
  const relationship = record.relationships?.[field.name];
  return relationship && 'meta' in relationship ? relationship.meta?.label : undefined;
}

export function referenceOf(
  references: ReferenceLabels,
  field: CollectionSchemaField,
  record: JsonApiResource,
): ReferenceTarget | undefined {
  const linkage = linkageOf(field, record);
  if (linkage === undefined) return undefined;
  const label = projectedLabel(field, record);
  return (
    references.get(linkage.type)?.get(linkage.id) ??
    (label ? { label, collection: linkage.type, id: linkage.id, labelOnly: true } : undefined)
  );
}

/**
 * Resolve the display fields of visible references in batches by target collection, including
 * polymorphic references. Use labels already supplied on a relationship without reading its target.
 */
export function useReferenceLabels(
  fields: readonly CollectionSchemaField[],
  records: readonly JsonApiResource[],
  included?: readonly JsonApiResource[],
  includePaths?: readonly string[],
): ReferenceLabels {
  const client = useApi();
  // Older servers return standard compound documents without the optional display label.
  // Their included rows already contain the attributes. Only the display-field definition is needed.
  const missingSchemas = useMemo(
    () => [
      ...new Set((included ?? []).filter((resource) => !resource.meta?.displayLabel).map((resource) => resource.type)),
    ],
    [included],
  );
  const includedSchemas = useQueries({ queries: missingSchemas.map((type) => collectionSchemaQuery(client, type)) });
  const compound = new Map<string, Map<string, ReferenceTarget>>();
  for (const resource of included ?? []) {
    const label =
      resource.meta?.displayLabel ??
      displayValue(resource, includedSchemas[missingSchemas.indexOf(resource.type)]?.data);
    const group = compound.get(resource.type) ?? new Map<string, ReferenceTarget>();
    group.set(resource.id, { label, collection: resource.type, id: resource.id });
    compound.set(resource.type, group);
  }
  const references = useMemo(() => {
    const targets = new Map<string, Set<string>>();
    for (const field of fields) {
      if (!field.reference) continue;
      for (const record of records) {
        const linkage = linkageOf(field, record);
        if (
          linkage === undefined ||
          projectedLabel(field, record) ||
          (included &&
            (includePaths?.includes(field.name) ||
              included.some((row) => row.type === linkage.type && row.id === linkage.id)))
        )
          continue;
        const ids = targets.get(linkage.type) ?? new Set<string>();
        ids.add(linkage.id);
        targets.set(linkage.type, ids);
      }
    }
    return [...targets].flatMap(([target, ids]) => {
      const sorted = [...ids].sort();
      const batches = [];
      for (let offset = 0; offset < sorted.length; offset += records.length) {
        batches.push({ target, ids: sorted.slice(offset, offset + records.length) });
      }
      return batches;
    });
  }, [fields, records, included, includePaths]);
  const targets = useMemo(() => [...new Set(references.map((reference) => reference.target))], [references]);
  const schemas = useQueries({
    queries: targets.map((target) => collectionSchemaQuery(client, target)),
  });
  const pages = useQueries({
    queries: references.map((reference) =>
      recordsQuery(client, reference.target, {
        filter: { id: { in: reference.ids } },
        page: { number: 1, size: reference.ids.length },
      }),
    ),
  });
  return useMemo(() => {
    const labels = new Map(compound);
    references.forEach((reference, index) => {
      const schema: CollectionSchema | undefined = schemas[targets.indexOf(reference.target)]?.data;
      const found = new Map(labels.get(reference.target));
      for (const record of pages[index]?.data?.data ?? []) {
        found.set(record.id, { label: displayValue(record, schema), collection: reference.target, id: record.id });
      }
      labels.set(reference.target, found);
    });
    return labels;
  }, [references, schemas, pages, targets, compound]);
}

const NO_CURRENCIES: readonly CurrencyRow[] = [];

/**
 * The served `currencies` rows (`code`, `exponent`, `name`, `symbol`, `active`; spec p10/03 R10): a
 * money control's exponent and picker. Empty while they load, so a check that needs an exponent
 * waits for the server's (R6).
 */
export function useCurrencies(options: { readonly enabled?: boolean } = {}): readonly CurrencyRow[] {
  const result = useRecords('currencies', { page: { number: 1, size: 200 } }, options);
  return useMemo(() => {
    const rows = result.data?.data;
    if (rows === undefined) {
      return NO_CURRENCIES;
    }
    return rows.flatMap((row) => {
      const attributes = (row as unknown as { readonly attributes?: Record<string, unknown> }).attributes ?? {};
      const { code, exponent, name, symbol, active } = attributes;
      return typeof code === 'string' && typeof exponent === 'number'
        ? [
            {
              code,
              exponent,
              ...(typeof name === 'string' ? { name } : {}),
              ...(typeof symbol === 'string' ? { symbol } : {}),
              ...(typeof active === 'boolean' ? { active } : {}),
            },
          ]
        : [];
    });
  }, [result.data]);
}
