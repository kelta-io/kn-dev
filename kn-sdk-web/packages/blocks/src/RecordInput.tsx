import {
  fieldValue,
  filterParam,
  type JsonApiListDocument,
  type QueryPair,
  type RecordResource,
  recordPath,
} from '@kn/sdk';
import { useApi, useRecord } from '@kn/sdk/react';
import { Combobox, type ComboboxOption, Field, useT } from '@kn/ui';
import { type ReactNode, useCallback, useId } from 'react';
import { useStateEntry } from './view-runtime/statePort.ts';

/** How many rows one search asks for. */
const RECORD_INPUT_OPTIONS = 10;

export interface RecordInputProps {
  /** The view state entry the chosen record's id is written to: a string entry the view declares. */
  readonly state: string;
  /** The accessible name and visible label. */
  readonly label: string;
  /** The collection searched, as the signed-in user. */
  readonly collection: string;
  /** The fields a row shows, in order; the search matches the first one. */
  readonly displayFields: readonly string[];
  /** Fixed equality filters every search carries. */
  readonly filters?: Readonly<Record<string, string>>;
  /** Marks the field required, in text; the action that reads it decides what empty means. */
  readonly required?: boolean;
  readonly testId?: string;
}

/** A row's text: its display fields' values that are text or numbers, in order. */
function rowLabel(record: Pick<RecordResource, 'attributes' | 'relationships'>, fields: readonly string[]): string {
  return fields
    .map((name) => fieldValue(record, name))
    .filter((value) => (typeof value === 'string' && value !== '') || typeof value === 'number')
    .join(' ');
}

/**
 * A labelled record lookup that writes the chosen record's id to one view state entry (kn-dev spec
 * p6/06 C17). Typing searches the collection through the records API as the signed-in user: the
 * first display field by `icontains`, and every fixed filter by `eq`. Clearing it clears the entry.
 */
export function RecordInput({
  state,
  label,
  collection,
  displayFields,
  filters,
  required = false,
  testId = 'record-input',
}: RecordInputProps): ReactNode {
  const t = useT();
  const id = useId();
  const client = useApi();
  const entry = useStateEntry(state);
  const value = entry.value === '' ? null : entry.value;
  const selected = useRecord(collection, value ?? '', { enabled: value !== null });
  const selectedLabel =
    value === null || selected.data === undefined ? value : rowLabel(selected.data.record, displayFields) || value;
  const search = useCallback(
    async (query: string, signal: AbortSignal): Promise<readonly ComboboxOption[]> => {
      const pairs: QueryPair[] = [];
      const text = query.trim();
      const first = displayFields[0];
      if (text !== '' && first !== undefined) {
        pairs.push(filterParam(first, 'icontains', text));
      }
      for (const [name, wanted] of Object.entries(filters ?? {})) {
        pairs.push(filterParam(name, 'eq', wanted));
      }
      pairs.push(['page[size]', String(RECORD_INPUT_OPTIONS)]);
      const response = await client.get<JsonApiListDocument>(recordPath(collection), { query: pairs, signal });
      return response.data.data.map((record) => ({
        value: record.id,
        label: rowLabel(record, displayFields) || record.id,
      }));
    },
    [client, collection, displayFields, filters],
  );
  return (
    <Field id={id} label={label} required={required} testId={testId}>
      {(aria) => (
        <Combobox
          {...aria}
          testId={`${testId}-control`}
          value={value}
          selectedLabel={selectedLabel}
          onChange={(next) => entry.write(next)}
          search={search}
          placeholder={t('blocks.recordInput.search')}
        />
      )}
    </Field>
  );
}
