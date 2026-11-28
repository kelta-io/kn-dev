/**
 * `kn.tree-select` (kn-dev spec p2/42 R24): the control of a hierarchical self lookup. It shows
 * the current value's path and opens a `kn.tree` with single selection to choose another. The
 * picker never offers the record being edited or anything under it, so a choice can never make
 * a cycle (the server refuses one anyway, R15).
 */
import {
  fieldValue,
  filterParam,
  type JsonApiDocument,
  type JsonApiListDocument,
  type JsonApiResource,
  recordPath,
} from '@kn/sdk';
import { recordKeys, useApi } from '@kn/sdk/react';
import { Button, Dialog, useT } from '@kn/ui';
import { useQuery } from '@tanstack/react-query';
import { type ReactNode, useMemo, useState } from 'react';
import { Tree, type TreeSelectPayload } from './Tree.tsx';
import type { TreeLevel } from './tree/levels.ts';
import { nodeKey } from './tree/model.ts';

export interface TreeSelectProps {
  /** The collection of the record and of the lookup's target. */
  readonly collection: string;
  /** The hierarchical self lookup. */
  readonly field: string;
  /** The field a node shows: the collection's display field. */
  readonly label: string;
  readonly value: string | null;
  readonly onChange: (value: string | null) => void;
  /** The record being edited: never offered, nor anything under it. Absent for a new record. */
  readonly recordId?: string | undefined;
  readonly disabled?: boolean | undefined;
  /** The visible field label, for the dialog's title. */
  readonly fieldLabel: string;
  readonly id?: string | undefined;
  readonly 'aria-describedby'?: string | undefined;
  readonly 'aria-invalid'?: boolean | undefined;
  readonly testId?: string | undefined;
}

const LEVEL = 'node';

/** The labels from the root to `id`: its ancestors through `ancestorsOf` (R11), then the record. */
function usePath(collection: string, field: string, label: string, id: string | null): readonly string[] {
  const client = useApi();
  const read = useQuery({
    queryKey: recordKeys.list(client.slug, collection, [['kn.tree-select', `${field}:${id ?? ''}`]]),
    enabled: id !== null,
    queryFn: async ({ signal }) => {
      const fields: [string, string] = [`fields[${collection}]`, label];
      const options = signal === undefined ? {} : { signal };
      const [ancestors, record] = await Promise.all([
        client.get<JsonApiListDocument>(recordPath(collection), {
          query: [filterParam(field, 'ancestorsOf', id ?? ''), fields],
          ...options,
        }),
        client.get<JsonApiDocument>(recordPath(collection, id ?? ''), { query: [fields], ...options }),
      ]);
      return [...ancestors.data.data, record.data.data];
    },
  });
  if (id === null) {
    return [];
  }
  const text = (row: JsonApiResource) => {
    const value = fieldValue(row, label);
    return typeof value === 'string' && value !== '' ? value : row.id;
  };
  return read.data === undefined ? [id] : read.data.map(text);
}

export function TreeSelect({
  collection,
  field,
  label,
  value,
  onChange,
  recordId,
  disabled = false,
  fieldLabel,
  id,
  testId = 'tree-select',
  ...aria
}: TreeSelectProps): ReactNode {
  const t = useT();
  const [open, setOpen] = useState(false);
  const [choice, setChoice] = useState<TreeSelectPayload | null>(null);
  const path = usePath(collection, field, label, value);
  const levels = useMemo<readonly TreeLevel[]>(
    () => [{ key: LEVEL, collection, recursive: field, label }],
    [collection, field, label],
  );
  const hidden = useMemo(() => (recordId === undefined ? undefined : new Set([nodeKey(LEVEL, recordId)])), [recordId]);
  return (
    <div className="flex flex-wrap items-center gap-2" data-testid={testId}>
      <output id={id} {...aria} className="min-w-0 truncate" data-testid={`${testId}-path`}>
        {path.length === 0 ? t('blocks.treeSelect.none') : path.join(' / ')}
      </output>
      <Button size="sm" variant="secondary" disabled={disabled} onClick={() => setOpen(true)} testId={`${testId}-open`}>
        {t('blocks.treeSelect.choose')}
      </Button>
      {value !== null && (
        <Button size="sm" variant="ghost" disabled={disabled} onClick={() => onChange(null)} testId={`${testId}-clear`}>
          {t('blocks.treeSelect.clear')}
        </Button>
      )}
      {open && (
        <Dialog
          open
          onOpenChange={setOpen}
          title={t('blocks.treeSelect.title', { field: fieldLabel })}
          testId={`${testId}-dialog`}
          footer={
            <>
              <Button variant="secondary" onClick={() => setOpen(false)} testId={`${testId}-cancel`}>
                {t('blocks.tree.cancel')}
              </Button>
              <Button
                disabled={choice === null}
                onClick={() => {
                  if (choice !== null) onChange(choice.id);
                  setOpen(false);
                }}
                testId={`${testId}-confirm`}
              >
                {t('blocks.treeSelect.pick')}
              </Button>
            </>
          }
        >
          <Tree
            hierarchy={collection}
            levels={levels}
            selection="single"
            persistKey=""
            hidden={hidden}
            selected={value === null ? null : nodeKey(LEVEL, value)}
            height={320}
            onSelect={setChoice}
            testId={`${testId}-tree`}
          />
        </Dialog>
      )}
    </div>
  );
}
