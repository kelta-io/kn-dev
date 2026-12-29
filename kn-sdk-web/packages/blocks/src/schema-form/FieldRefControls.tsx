/** The controls of a generated form's values that name fields (kn-dev spec p8/40 R4, R30, R31). */
import type { CollectionSchemaField } from '@kn/sdk';
import { Button, type FieldAria, Icon, NativeSelect, Skeleton, useT } from '@kn/ui';
import type { ReactNode } from 'react';
import { FieldBinder } from '../field-binder/LazyFieldBinder.tsx';
import type { FieldSample } from '../field-binder/sample.ts';
import { useCollectionName } from '../field-binder/useFields.ts';
import { FilterBuilder } from '../list/FilterBuilder.tsx';
import type { Condition } from '../list/state.ts';
import { conditionsOf, type FieldBinding, type FilterShape, storedFilter } from './fieldRefs.ts';

interface Shared {
  readonly binding: FieldBinding;
  readonly value: unknown;
  readonly onChange: (value: unknown) => void;
  readonly label: string;
  readonly disabled: boolean;
  readonly fields?: readonly CollectionSchemaField[] | undefined;
}

/** A field, or a list of fields. */
export function FieldRefControl({
  binding,
  value,
  onChange,
  label,
  aria,
  disabled,
  sample,
  fields,
  multiple = false,
  maxItems,
  uniqueItems,
}: Shared & {
  readonly aria: FieldAria;
  readonly sample?: FieldSample | undefined;
  readonly multiple?: boolean | undefined;
  readonly maxItems?: number | undefined;
  readonly uniqueItems?: boolean | undefined;
}): ReactNode {
  const { scope } = binding;
  const collection = useCollectionName(scope.state === 'unresolved' ? undefined : scope.collection);
  if (collection.loading) return <Skeleton className="h-9 w-full" />;
  return (
    <FieldBinder
      {...aria}
      label={label}
      collection={collection.name}
      through={scope.state === 'target' ? scope.field : undefined}
      fillFirst={scope.state === 'unresolved' ? (scope.prop ?? undefined) : undefined}
      hops={binding.hops}
      types={binding.types}
      reference={binding.reference}
      takesValues={binding.takesValues}
      fields={fields}
      sample={sample}
      multiple={multiple}
      maxItems={maxItems}
      uniqueItems={uniqueItems}
      value={value}
      onChange={onChange}
      disabled={disabled}
    />
  );
}

/** A filter as rows of field, operator and value; `fallback` while its collection is not known. */
export function FilterControl({
  binding,
  shape,
  value,
  onChange,
  disabled,
  fallback,
}: Omit<Shared, 'label' | 'fields'> & { readonly shape: FilterShape; readonly fallback: ReactNode }): ReactNode {
  const { scope } = binding;
  const collection = useCollectionName(scope.state === 'collection' ? scope.collection : undefined);
  const conditions = conditionsOf(value, shape);
  if (collection.loading) return <Skeleton className="h-9 w-full" />;
  if (collection.name === undefined || conditions === null) return fallback;
  return (
    <fieldset disabled={disabled} className="m-0 min-w-0 border-0 p-0">
      <FilterBuilder
        collection={collection.name}
        names
        value={conditions as readonly Condition[]}
        onChange={(next) => onChange(storedFilter(next, shape))}
      />
    </fieldset>
  );
}

/** `sort-keys`: a list of field names, `-` before one that sorts descending. */
export function SortKeysControl({
  binding,
  value,
  onChange,
  label,
  aria,
  disabled,
  fields,
  maxItems,
}: Shared & { readonly aria: FieldAria; readonly maxItems?: number | undefined }): ReactNode {
  const t = useT();
  const keys = Array.isArray(value) ? value.filter((key): key is string => typeof key === 'string') : [];
  const set = (next: readonly string[]) => onChange(next.length === 0 ? undefined : next);
  const at = (index: number, key: string) => set(keys.map((old, place) => (place === index ? key : old)));
  const control = (field: string | undefined, id: string, name: string, change: (field: unknown) => void) => (
    <FieldRefControl
      binding={binding}
      aria={{ ...aria, id }}
      label={name}
      value={field}
      onChange={change}
      disabled={disabled}
      fields={fields}
    />
  );
  return (
    // biome-ignore lint/a11y/useSemanticElements: its `Field` labels the group
    <div id={aria.id} role="group" aria-labelledby={`${aria.id}-label`} className="grid gap-2">
      {keys.map((key, index) => {
        const field = key.replace(/^-/, '');
        const name = `${label} ${index + 1}`;
        return (
          // biome-ignore lint/suspicious/noArrayIndexKey: a sort key has no identity; order is the meaning
          <div key={index} className="flex items-center gap-2">
            <div className="min-w-0 flex-1">
              {control(field, `${aria.id}-${index}`, name, (next) =>
                typeof next === 'string'
                  ? at(index, key.startsWith('-') ? `-${next}` : next)
                  : set(keys.filter((_, place) => place !== index)),
              )}
            </div>
            <NativeSelect
              className="w-36"
              aria-label={t('blocks.schemaForm.sortDirection', { label: name })}
              value={key.startsWith('-') ? 'desc' : 'asc'}
              disabled={disabled}
              onChange={(event) => at(index, event.target.value === 'desc' ? `-${field}` : field)}
            >
              <option value="asc">{t('blocks.schemaForm.ascending')}</option>
              <option value="desc">{t('blocks.schemaForm.descending')}</option>
            </NativeSelect>
            <Button
              variant="ghost"
              size="icon"
              disabled={disabled}
              aria-label={t('blocks.schemaForm.remove', { label: name })}
              onClick={() => set(keys.filter((_, place) => place !== index))}
            >
              <Icon name="x" />
            </Button>
          </div>
        );
      })}
      {maxItems !== undefined && keys.length >= maxItems
        ? null
        : control(undefined, `${aria.id}-add`, t('blocks.schemaForm.add', { label }), (next) => {
            if (typeof next === 'string') set([...keys, next]);
          })}
    </div>
  );
}
