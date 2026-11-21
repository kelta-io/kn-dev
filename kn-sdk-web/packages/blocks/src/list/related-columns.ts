import type { CollectionSchema, CollectionSchemaField, PrincipalPermissions } from '@kn/sdk';
import { collectionSchemaQuery, useApi } from '@kn/sdk/react';
import { useQueries } from '@tanstack/react-query';
import { useMemo } from 'react';
import { objectPermission, readableFields } from '../fields.ts';

interface RelatedPath {
  readonly path: string;
  readonly relationship: string;
  readonly collection: string;
  readonly fieldName: string;
}

export interface RelatedColumn extends RelatedPath {
  readonly field: CollectionSchemaField;
}

/** Fixed list columns may name a scalar field on a to-one relationship as relationship.field. */
export function useRelatedListColumns(
  schema: CollectionSchema,
  permissions: PrincipalPermissions,
  columns: readonly string[] | undefined,
) {
  const client = useApi();
  const paths = useMemo(() => {
    if (!columns?.some((column) => column.includes('.'))) return [];

    const sources = readableFields(schema, permissions);
    return columns.flatMap((path) => {
      const [relationship, fieldName, extra] = path.split('.');
      if (!relationship || !fieldName || extra !== undefined) return [];

      const collection = sources.find((field) => field.name === relationship)?.reference?.target;
      if (!collection || !objectPermission(permissions, collection).canRead) return [];
      return [{ path, relationship, collection, fieldName }];
    });
  }, [schema, permissions, columns]);

  const collections = [...new Set(paths.map(({ collection }) => collection))];
  const schemas = useQueries({ queries: collections.map((name) => collectionSchemaQuery(client, name)) });
  const relatedColumns = new Map<string, RelatedColumn>();
  const include = new Set<string>();

  paths.forEach((path) => {
    const target = schemas[collections.indexOf(path.collection)]?.data;
    if (target === undefined) return;

    const field = readableFields(target, permissions).find((field) => field.name === path.fieldName);
    if (field === undefined || field.reference) return;

    relatedColumns.set(path.path, { ...path, field });
    include.add(path.relationship);
  });
  return { relatedColumns, include: [...include] };
}
