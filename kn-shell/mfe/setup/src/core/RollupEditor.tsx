// The field dialog's rollup and auto-number controls (spec p2/27). A filter has no control here:
// it is set through the API, and a stored one is kept on an edit.
import { fetchAllPages, filterParam, type JsonApiResource, sortParam } from '@kn/sdk';
import { recordKeys, useApi } from '@kn/sdk/react';
import { Field, Input, NativeSelect, useT } from '@kn/ui';
import { useQuery } from '@tanstack/react-query';
import type { ReactNode } from 'react';
import {
  type AutoNumberDraft,
  type FieldTypes,
  isReferenceType,
  ROLLUP_FUNCTIONS,
  type RollupDraft,
} from './fields.ts';

const AGGREGATED_STORAGE = ['integer', 'float', 'decimal', 'date', 'datetime'];

interface CollectionOption {
  readonly id: string;
  readonly name: string;
  readonly displayName: string;
}

function useChildFields(collectionId: string | undefined) {
  const client = useApi();
  return useQuery({
    queryKey: [...recordKeys.collection(client.slug, 'fields'), 'list', 'all-pages', collectionId],
    enabled: collectionId !== undefined,
    queryFn: ({ signal }) =>
      fetchAllPages<JsonApiResource>(
        client,
        '/api/fields',
        [filterParam('collectionId', 'eq', collectionId ?? ''), sortParam('fieldOrder')],
        { signal },
      ),
  });
}

const nameOf = (field: JsonApiResource): string => String(field.attributes.name ?? '');
const typeOf = (field: JsonApiResource): string => String(field.attributes.fieldType ?? '');

export function RollupEditor({
  value,
  onChange,
  collections,
  types,
  locked,
  error,
}: {
  readonly value: RollupDraft;
  readonly onChange: (value: RollupDraft) => void;
  readonly collections: readonly CollectionOption[];
  readonly types: FieldTypes | undefined;
  readonly locked: boolean;
  readonly error: string | undefined;
}): ReactNode {
  const t = useT();
  const child = collections.find((collection) => collection.name === value.childCollection);
  const fields = useChildFields(child?.id).data ?? [];
  const references = fields.filter((field) => isReferenceType(types, typeOf(field)));
  const aggregated = fields.filter((field) => {
    const entry = types?.get(typeOf(field));
    return entry !== undefined && 'storageType' in entry && AGGREGATED_STORAGE.includes(String(entry.storageType));
  });
  const hint = locked ? t('core.field.locked') : t('core.rollup.help');
  const { field: _field, ...counted } = value;
  return (
    <>
      <Field id="rollup-child-collection" label={t('core.rollup.child')} description={hint} error={error}>
        {(aria) => (
          <NativeSelect
            {...aria}
            aria-required
            testId="rollup-child-collection"
            disabled={locked}
            value={value.childCollection}
            onChange={(event) =>
              onChange({ childCollection: event.target.value, relationshipField: '', function: value.function })
            }
          >
            <option value="">{t('core.rollup.choose')}</option>
            {collections.map((collection) => (
              <option key={collection.id} value={collection.name}>
                {collection.displayName}
              </option>
            ))}
          </NativeSelect>
        )}
      </Field>
      <Field id="rollup-relationship-field" label={t('core.rollup.relationship')}>
        {(aria) => (
          <NativeSelect
            {...aria}
            aria-required
            testId="rollup-relationship-field"
            disabled={locked}
            value={value.relationshipField}
            onChange={(event) => onChange({ ...value, relationshipField: event.target.value })}
          >
            <option value="">{t('core.rollup.choose')}</option>
            {references.map((field) => (
              <option key={field.id} value={nameOf(field)}>
                {nameOf(field)}
              </option>
            ))}
          </NativeSelect>
        )}
      </Field>
      <Field id="rollup-function" label={t('core.rollup.function')}>
        {(aria) => (
          <NativeSelect
            {...aria}
            aria-required
            testId="rollup-function"
            value={value.function}
            onChange={(event) =>
              onChange({ ...(event.target.value === 'COUNT' ? counted : value), function: event.target.value })
            }
          >
            {ROLLUP_FUNCTIONS.map((name) => (
              <option key={name} value={name}>
                {name}
              </option>
            ))}
          </NativeSelect>
        )}
      </Field>
      {value.function === 'COUNT' ? null : (
        <Field id="rollup-field" label={t('core.rollup.field')}>
          {(aria) => (
            <NativeSelect
              {...aria}
              aria-required
              testId="rollup-field"
              value={value.field ?? ''}
              onChange={(event) => onChange({ ...value, field: event.target.value })}
            >
              <option value="">{t('core.rollup.choose')}</option>
              {aggregated.map((field) => (
                <option key={field.id} value={nameOf(field)}>
                  {nameOf(field)}
                </option>
              ))}
            </NativeSelect>
          )}
        </Field>
      )}
    </>
  );
}

export function AutoNumberEditor({
  value,
  onChange,
  locked,
  error,
}: {
  readonly value: AutoNumberDraft;
  readonly onChange: (value: AutoNumberDraft) => void;
  readonly locked: boolean;
  readonly error: string | undefined;
}): ReactNode {
  const t = useT();
  const { prefix: _prefix, ...unprefixed } = value;
  return (
    <>
      <Field id="auto-number-prefix" label={t('core.autoNumber.prefix')}>
        {(aria) => (
          <Input
            {...aria}
            testId="auto-number-prefix"
            autoComplete="off"
            value={value.prefix ?? ''}
            onChange={(event) =>
              onChange(event.target.value === '' ? unprefixed : { ...value, prefix: event.target.value })
            }
          />
        )}
      </Field>
      <Field id="auto-number-padding" label={t('core.autoNumber.padding')} error={error}>
        {(aria) => (
          <Input
            {...aria}
            testId="auto-number-padding"
            type="number"
            value={value.padding}
            onChange={(event) => onChange({ ...value, padding: event.target.valueAsNumber })}
          />
        )}
      </Field>
      <Field
        id="auto-number-start"
        label={t('core.autoNumber.startValue')}
        description={locked ? t('core.field.locked') : undefined}
      >
        {(aria) => (
          <Input
            {...aria}
            testId="auto-number-start"
            type="number"
            disabled={locked}
            value={value.startValue}
            onChange={(event) => onChange({ ...value, startValue: event.target.valueAsNumber })}
          />
        )}
      </Field>
    </>
  );
}
