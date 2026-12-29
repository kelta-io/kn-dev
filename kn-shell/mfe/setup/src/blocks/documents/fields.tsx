// A document template's field choices (kn-dev spec p6/12 C32, p8/40 R33): the field binder over a
// collection's fields and its to-one paths, as deep as the server's own reads (`query.include.
// max-depth`), and a select of the to-many relationships a table reads. Both come from the metadata
// the admin reads, so a field hidden from them is not offered. The server checks every path at save
// (C6) whatever the picker offered.
import { FieldBinder, useBlocks } from '@kn/blocks';
import type { CollectionSchema } from '@kn/sdk';
import { collectionSchemaQuery, useApi } from '@kn/sdk/react';
import { Label, NativeSelect, useT } from '@kn/ui';
import { useQueries, useQuery } from '@tanstack/react-query';
import { type ReactNode, useId } from 'react';
import { Labeled } from './labels.tsx';

export interface PathOption {
  readonly path: string;
  readonly label: string;
}

/** The setting that says how deep the server follows references, and its default. */
const PATH_DEPTH_SETTING = 'query.include.max-depth';
const PATH_DEPTH = 3;

/** The to-many relationships of `root` a table may read: each related list's inverse name. */
export function manyPaths(root: CollectionSchema, children: ReadonlyMap<string, CollectionSchema>): PathOption[] {
  const options: PathOption[] = [];
  for (const list of root.relatedLists ?? []) {
    const child = children.get(list.collection);
    const name = child?.fields.find((field) => field.name === list.field)?.reference?.relationshipName;
    if (typeof name === 'string' && name !== '') {
      options.push({ path: name, label: list.displayName ?? child?.displayName ?? list.collection });
    }
  }
  return options;
}

/** The child collection a to-many path of `root` names, if any. */
export function childOf(
  root: CollectionSchema | undefined,
  children: ReadonlyMap<string, CollectionSchema>,
  path: string,
): string | undefined {
  for (const list of root?.relatedLists ?? []) {
    const child = children.get(list.collection);
    if (child?.fields.find((field) => field.name === list.field)?.reference?.relationshipName === path) {
      return list.collection;
    }
  }
  return undefined;
}

function useSchemas(names: readonly string[]): ReadonlyMap<string, CollectionSchema> {
  const client = useApi();
  const unique = [...new Set(names)].sort();
  const answers = useQueries({ queries: unique.map((name) => collectionSchemaQuery(client, name)) });
  const map = new Map<string, CollectionSchema>();
  unique.forEach((name, index) => {
    const data = answers[index]?.data;
    if (data !== undefined) map.set(name, data);
  });
  return map;
}

/** A collection's schema and its to-many paths. */
export function useCollectionPaths(collection: string) {
  const client = useApi();
  const root = useQuery({ ...collectionSchemaQuery(client, collection), enabled: collection !== '' });
  const schema = root.data;
  const children = useSchemas((schema?.relatedLists ?? []).map((list) => list.collection));
  return {
    schema,
    many: schema === undefined ? [] : manyPaths(schema, children),
    childOf: (path: string) => childOf(schema, children, path),
  };
}

/** A select of `options`; a stored path the list lacks stays shown, so a load never loses it. */
export function PathSelect({
  label,
  value,
  options,
  onChange,
  testId,
}: {
  readonly label: string;
  readonly value: string;
  readonly options: readonly PathOption[];
  readonly onChange: (path: string) => void;
  readonly testId?: string;
}): ReactNode {
  const t = useT();
  const known = options.some((option) => option.path === value);
  return (
    <Labeled label={label}>
      <NativeSelect value={value} onChange={(event) => onChange(event.target.value)} testId={testId}>
        <option value="">{t('setup.documents.choose')}</option>
        {known || value === '' ? null : <option value={value}>{value}</option>}
        {options.map((option) => (
          <option key={option.path} value={option.path}>
            {option.label}
          </option>
        ))}
      </NativeSelect>
    </Labeled>
  );
}

/** A field of `collection`, or one through its references. */
export function FieldPath({
  label,
  value,
  collection,
  onChange,
  testId = 'document-editor-field-path',
}: {
  readonly label: string;
  readonly value: string;
  readonly collection: string;
  readonly onChange: (path: string) => void;
  readonly testId?: string;
}): ReactNode {
  const id = useId();
  const { settings } = useBlocks();
  const depth = settings[PATH_DEPTH_SETTING];
  return (
    <div className="flex min-w-0 flex-col gap-1 text-sm">
      <Label htmlFor={id}>{label}</Label>
      <FieldBinder
        id={id}
        label={label}
        collection={collection === '' ? undefined : collection}
        hops={typeof depth === 'number' ? depth : PATH_DEPTH}
        value={value}
        onChange={(path) => onChange(typeof path === 'string' ? path : '')}
        testId={testId}
      />
    </div>
  );
}
