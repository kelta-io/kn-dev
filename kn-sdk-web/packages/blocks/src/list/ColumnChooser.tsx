import type { CollectionSchemaField } from '@kn/sdk';
import { useCollectionDefinition } from '@kn/sdk/react';
import { Button, Icon, Input, LiveRegion, Popover, useT } from '@kn/ui';
import { type ReactNode, useEffect, useRef, useState } from 'react';
import { useBlocks } from '../context.tsx';
import { fieldLabel, listColumns, readableFields } from '../fields.ts';

export interface ColumnChooserProps {
  /** The collection whose fields are the columns. */
  readonly collection: string;
  /** The shown columns, in order; default the list's default columns. */
  readonly value?: readonly string[] | undefined;
  /** The shown columns after a change: never fewer than one. */
  readonly onChange?: ((value: string[]) => void) | undefined;
  readonly testId?: string | undefined;
}

/**
 * The list's column chooser (spec p2/28 → Column chooser): show, hide and order the columns, by
 * pointer or keyboard; the last shown column cannot be hidden. Test ids: `column-chooser` (the
 * button that opens it), `column-toggle-<field>`, `column-up-<field>`, `column-down-<field>`.
 */
export function ColumnChooser({
  collection,
  value,
  onChange,
  testId = 'column-chooser',
}: ColumnChooserProps): ReactNode {
  const schema = useCollectionDefinition(collection);
  const { permissions } = useBlocks();
  const readable = schema.data === undefined ? [] : readableFields(schema.data, permissions);
  const shown =
    schema.data === undefined ? [] : listColumns(schema.data, permissions, value).map((field) => field.name);
  const option = (field: CollectionSchemaField): ColumnOption => ({ value: field.name, label: fieldLabel(field) });
  return (
    <ColumnChooserPanel
      shown={shown.flatMap((name) => readable.filter((field) => field.name === name)).map(option)}
      hidden={readable.filter((field) => !shown.includes(field.name)).map(option)}
      onChange={onChange}
      testId={testId}
    />
  );
}

/** A column: its field name and label. */
export interface ColumnOption {
  readonly value: string;
  readonly label: string;
}

export interface ColumnChooserPanelProps {
  /** The shown columns, in order. */
  readonly shown: readonly ColumnOption[];
  /** The other readable columns. */
  readonly hidden: readonly ColumnOption[];
  readonly onChange?: ((value: string[]) => void) | undefined;
  readonly testId?: string | undefined;
}

/** The chooser itself, from its columns: `ColumnChooser`'s and a record list model's (`columnChooser`). */
export function ColumnChooserPanel({
  shown: shownColumns,
  hidden,
  onChange,
  testId = 'column-chooser',
}: ColumnChooserPanelProps): ReactNode {
  const t = useT();
  const shown = shownColumns.map((column) => column.value);
  const ordered: readonly ColumnOption[] = [...shownColumns, ...hidden];
  const focus = useRef<string | null>(null);
  const list = useRef<HTMLUListElement | null>(null);
  const [query, setQuery] = useState('');
  const needle = query.trim().toLowerCase();
  const matching = ordered.filter(
    (column) => column.label.toLowerCase().includes(needle) || column.value.toLowerCase().includes(needle),
  );

  // A moved column keeps the keyboard focus on the button that moved it.
  useEffect(() => {
    const id = focus.current;
    if (id !== null) {
      focus.current = null;
      list.current?.querySelector<HTMLElement>(`[data-testid="${id}"]`)?.focus();
    }
  });

  function move(name: string, by: -1 | 1, id: string): void {
    const at = shown.indexOf(name);
    const to = at + by;
    if (at < 0 || to < 0 || to >= shown.length) return;
    const next = [...shown];
    next.splice(at, 1);
    next.splice(to, 0, name);
    focus.current = id;
    onChange?.(next);
  }

  return (
    <Popover
      trigger={
        <Button variant="secondary" size="sm" testId={testId}>
          <Icon name="list" />
          {t('blocks.columns.label')}
        </Button>
      }
      onOpenChange={() => setQuery('')}
      className="w-72"
    >
      <p className="m-0 mb-2 font-medium text-sm">{t('blocks.columns.title')}</p>
      <Input
        type="search"
        className="mb-2"
        testId="column-search"
        aria-label={t('blocks.fieldBinder.search')}
        placeholder={t('blocks.fieldBinder.search')}
        value={query}
        onChange={(event) => setQuery(event.target.value)}
      />
      <LiveRegion message={needle === '' ? '' : t('blocks.fieldBinder.matches', { count: matching.length })} />
      {matching.length > 0 ? null : <p className="m-0 text-muted-fg text-sm">{t('blocks.fieldBinder.noMatch')}</p>}
      <ul ref={list} className="m-0 flex max-h-80 list-none flex-col gap-1 overflow-auto p-0">
        {matching.map((column) => {
          const field = { name: column.value };
          const on = shown.includes(field.name);
          const at = shown.indexOf(field.name);
          const label = column.label;
          return (
            <li key={field.name} className="flex items-center gap-2">
              <label className="flex flex-1 items-center gap-2 text-sm">
                <input
                  type="checkbox"
                  data-testid={`column-toggle-${field.name}`}
                  checked={on}
                  disabled={on && shown.length <= 1}
                  onChange={() => onChange?.(on ? shown.filter((name) => name !== field.name) : [...shown, field.name])}
                  className="size-4 accent-[var(--kn-color-primary)]"
                />
                {label}
              </label>
              <Button
                variant="ghost"
                size="icon"
                testId={`column-up-${field.name}`}
                aria-label={t('blocks.columns.up', { field: label })}
                disabled={!on || at === 0}
                onClick={() => move(field.name, -1, `column-up-${field.name}`)}
              >
                <Icon name="arrow-up" />
              </Button>
              <Button
                variant="ghost"
                size="icon"
                testId={`column-down-${field.name}`}
                aria-label={t('blocks.columns.down', { field: label })}
                disabled={!on || at === shown.length - 1}
                onClick={() => move(field.name, 1, `column-down-${field.name}`)}
              >
                <Icon name="arrow-down" />
              </Button>
            </li>
          );
        })}
      </ul>
    </Popover>
  );
}
