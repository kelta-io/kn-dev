// A document template's field choices (kn-dev spec p6/12 C32, p8/40 R33): the field binder over a
// collection's fields and its to-one paths, as deep as the server's own reads (`query.include.
// max-depth`), and a select of the to-many relationships a table reads. Both come from the metadata
// the admin reads, so a field hidden from them is not offered. The server checks every path at save
// (C6) whatever the picker offered.
import { FieldBinder, useBlocks } from '@kn/blocks';
import type { CollectionSchema, CollectionSchemaField, PrincipalPermissions } from '@kn/sdk';
import { collectionSchemaQuery, useApi } from '@kn/sdk/react';
import { usePermissions } from '@kn/shell-api';
import { Label, NativeSelect, useT } from '@kn/ui';
import { useQueries, useQuery } from '@tanstack/react-query';
import { type ReactNode, useId } from 'react';
import { Labeled } from './labels.tsx';

export interface PathOption {
  readonly path: string;
  readonly label: string;
  /** Goes through a field the platform keeps (created by, updated at): a picker lists it last. */
  readonly system?: boolean;
}

/** The setting that says how deep the server follows references, and its default. */
const PATH_DEPTH_SETTING = 'query.include.max-depth';
const PATH_DEPTH = 3;

function readable(schema: CollectionSchema, permissions: PrincipalPermissions): CollectionSchemaField[] {
  const hidden = permissions.fieldPermissions[schema.name] ?? {};
  return schema.fields.filter((field) => hidden[field.name] !== 'HIDDEN' && field.writeOnly !== true);
}

const labelOf = (field: CollectionSchemaField): string => field.displayName ?? field.name;

/** The value paths of `collection`: its readable fields, then one hop through each reference. */
export function valuePaths(
  root: CollectionSchema,
  targets: ReadonlyMap<string, CollectionSchema>,
  permissions: PrincipalPermissions,
): PathOption[] {
  const options: PathOption[] = [];
  for (const field of readable(root, permissions)) {
    const system = field.systemMaintained === true;
    options.push({ path: field.name, label: labelOf(field), ...(system ? { system } : {}) });
    const target = field.reference === undefined ? undefined : targets.get(field.reference.target);
    if (target === undefined) continue;
    for (const child of readable(target, permissions)) {
      if (child.reference !== undefined) continue;
      options.push({
        path: `${field.name}.${child.name}`,
        label: `${labelOf(field)} › ${labelOf(child)}`,
        ...(system || child.systemMaintained === true ? { system: true } : {}),
      });
    }
  }
  return options;
}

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

function useSchemas(names: readonly string[]): {
  readonly map: ReadonlyMap<string, CollectionSchema>;
  readonly pending: boolean;
} {
  const client = useApi();
  const unique = [...new Set(names)].sort();
  const answers = useQueries({ queries: unique.map((name) => collectionSchemaQuery(client, name)) });
  const map = new Map<string, CollectionSchema>();
  unique.forEach((name, index) => {
    const data = answers[index]?.data;
    if (data !== undefined) map.set(name, data);
  });
  return { map, pending: answers.some((answer) => answer.isPending) };
}

/** A collection's schema, its value paths (the form template editor's lists) and its to-many paths. */
export function useCollectionPaths(collection: string) {
  const client = useApi();
  const permissions = usePermissions();
  const root = useQuery({ ...collectionSchemaQuery(client, collection), enabled: collection !== '' });
  const schema = root.data;
  const { map: targets, pending } = useSchemas(
    schema === undefined
      ? []
      : readable(schema, permissions).flatMap((field) =>
          field.reference === undefined ? [] : [field.reference.target],
        ),
  );
  const { map: children } = useSchemas((schema?.relatedLists ?? []).map((list) => list.collection));
  return {
    schema,
    /** The collections the root's references reach, by name. */
    targets,
    /** Whether the root or a collection it references is still being read. */
    loading: collection !== '' && (root.isPending || pending),
    values: schema === undefined ? [] : valuePaths(schema, targets, permissions),
    many: schema === undefined ? [] : manyPaths(schema, children),
    childOf: (path: string) => childOf(schema, children, path),
  };
}

/**
 * A select of `options`, the system fields in a group at the end; a stored path the list lacks stays
 * shown, so a load never loses it.
 */
export function PathSelect({
  label,
  value,
  options,
  onChange,
  testId,
  empty,
}: {
  readonly label: string;
  readonly value: string;
  readonly options: readonly PathOption[];
  readonly onChange: (path: string) => void;
  readonly testId?: string;
  /** What no choice means; "Choose…" when absent. */
  readonly empty?: string;
}): ReactNode {
  const t = useT();
  const known = options.some((option) => option.path === value);
  const system = options.filter((option) => option.system === true);
  const choice = (option: PathOption) => (
    <option key={option.path} value={option.path}>
      {option.label}
    </option>
  );
  return (
    <Labeled label={label}>
      <NativeSelect value={value} onChange={(event) => onChange(event.target.value)} testId={testId}>
        <option value="">{empty ?? t('setup.documents.choose')}</option>
        {known || value === '' ? null : <option value={value}>{value}</option>}
        {options.filter((option) => option.system !== true).map(choice)}
        {system.length === 0 ? null : (
          <optgroup label={t('setup.documents.systemFields')}>{system.map(choice)}</optgroup>
        )}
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
