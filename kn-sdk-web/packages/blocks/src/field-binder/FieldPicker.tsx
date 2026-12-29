/**
 * The binder's search box and tree (kn-dev spec p8/40 R9–R15, R37): what opens from a chip, what
 * the value editor keeps on its left and what a formula inserts from. It loads with its first use.
 */
import type { CollectionSchemaField } from '@kn/sdk';
import { useFieldTypes } from '@kn/sdk/react';
import { cn, Icon, Input, LiveRegion, useT } from '@kn/ui';
import { type KeyboardEvent, type ReactNode, useEffect, useId, useMemo, useRef, useState } from 'react';
import { fieldLabel } from '../fields.ts';
import { useRenderers } from '../hooks.ts';
import {
  type Accept,
  completionOf,
  type FieldRow,
  type FieldSet,
  type Reason,
  type Rows,
  searchRows,
  segmentsLabel,
  treeRows,
  windowOf,
} from './model.ts';
import { type FieldSample, sampleText } from './sample.ts';
import { typeIcon, useDefinitions, useSampleReads, useSampleWords } from './useFields.ts';

export interface FieldPickerProps {
  readonly collection: string;
  /** The offered fields, in place of the collection's served definition: a draft, or a caller's own list. */
  readonly fields?: readonly CollectionSchemaField[] | undefined;
  readonly accept: Accept;
  readonly onPick: (path: string, row: FieldRow) => void;
  /** Paths already in a list that holds each once. */
  readonly chosen?: readonly string[] | undefined;
  readonly sample?: FieldSample | undefined;
  /** False hides the stored names (R35). */
  readonly names?: boolean | undefined;
  /** Why relationships do not open here (R18). */
  readonly note?: string | undefined;
  readonly footer?: ReactNode;
  readonly autoFocus?: boolean | undefined;
}

const ROW_HEIGHT = 36;
const VIEWPORT = 320;
const NO_CHOSEN: readonly string[] = [];

export function FieldPicker({
  collection,
  fields,
  accept,
  onPick,
  chosen = NO_CHOSEN,
  sample,
  names = true,
  note,
  footer,
  autoFocus = true,
}: FieldPickerProps): ReactNode {
  const t = useT();
  const id = useId();
  const types = useFieldTypes();
  const { rendererOf } = useRenderers();
  const words = useSampleWords();
  const own = useMemo<FieldSet | undefined>(
    () => (fields === undefined ? undefined : { collection, fields }),
    [collection, fields],
  );
  const [query, setQuery] = useState('');
  const [expanded, setExpanded] = useState<ReadonlySet<string>>(new Set());
  const [reads, setReads] = useState<readonly string[]>([]);
  const [active, setActive] = useState<string | null>(null);
  const [scrollTop, setScrollTop] = useState(0);
  const input = useRef<HTMLInputElement>(null);
  const tree = useRef<HTMLDivElement>(null);
  const definitions = useDefinitions([collection, ...reads], own);
  const searching = query.trim() !== '';
  const { rows, needs, exact }: Rows = useMemo(
    () =>
      searching
        ? searchRows(query, collection, definitions, accept)
        : treeRows(collection, definitions, accept, expanded),
    [searching, query, collection, definitions, accept, expanded],
  );
  const missing = needs.filter((name) => name !== collection && !reads.includes(name));
  if (missing.length > 0) setReads([...reads, ...missing]);
  const sampled = useSampleReads(sample?.collection === collection ? sample : undefined, [...expanded]);

  const found = rows.findIndex((row) => row.id === active);
  const at = found >= 0 ? found : Math.max(0, exact === null ? 0 : rows.indexOf(exact));
  const current = rows[at];
  const pickable = (row: FieldRow): boolean => row.reason === null && !chosen.includes(row.path);

  useEffect(() => {
    if (autoFocus) input.current?.focus();
  }, [autoFocus]);

  // The highlighted row stays in view, drawn or not.
  useEffect(() => {
    const box = tree.current;
    if (box === null || found < 0) return;
    const top = found * ROW_HEIGHT;
    if (top < box.scrollTop) box.scrollTop = top;
    else if (top + ROW_HEIGHT > box.scrollTop + VIEWPORT) box.scrollTop = top + ROW_HEIGHT - VIEWPORT;
  }, [found]);

  const toggle = (row: FieldRow, open: boolean): void => {
    const next = new Set(expanded);
    if (open) next.add(row.path);
    else next.delete(row.path);
    setExpanded(next);
    setActive(row.id);
  };
  const type = (text: string): void => {
    setQuery(text);
    setActive(null);
    setScrollTop(0);
    if (tree.current !== null) tree.current.scrollTop = 0;
  };
  /** Opens a relationship: in place in the tree, as a typed path in a search. */
  const open = (row: FieldRow): void => {
    if (searching) type(completionOf(row));
    else toggle(row, !row.expanded);
  };
  const pick = (row: FieldRow | undefined): void => {
    if (row === undefined) return;
    if (pickable(row)) onPick(row.path, row);
    else if (row.expandable) open(row);
  };

  function onKeyDown(event: KeyboardEvent<HTMLInputElement>): void {
    const move = (to: number): void => {
      event.preventDefault();
      setActive(rows[Math.max(0, Math.min(rows.length - 1, to))]?.id ?? null);
    };
    if (event.nativeEvent.isComposing) return;
    switch (event.key) {
      case 'ArrowDown':
        move(at + 1);
        break;
      case 'ArrowUp':
        move(at - 1);
        break;
      case 'PageDown':
        move(at + 8);
        break;
      case 'PageUp':
        move(at - 8);
        break;
      case 'ArrowRight':
        // In a search the arrows stay the text's own.
        if (searching || current === undefined || !current.expandable) break;
        event.preventDefault();
        if (current.expanded) move(at + 1);
        else toggle(current, true);
        break;
      case 'ArrowLeft': {
        if (searching || current === undefined) break;
        event.preventDefault();
        if (current.expanded) {
          toggle(current, false);
          break;
        }
        const parent = rows.slice(0, at).findLastIndex((row) => row.level < current.level);
        if (parent >= 0) move(parent);
        break;
      }
      case 'Tab':
        // With nothing left to complete, Tab leaves the box as everywhere else.
        if (!event.shiftKey && searching && current !== undefined && completionOf(current) !== query) {
          event.preventDefault();
          type(completionOf(current));
        }
        break;
      case 'Enter':
        event.preventDefault();
        pick(exact !== null && found < 0 ? exact : current);
        break;
      default:
        break;
    }
  }

  const typeName = (field: CollectionSchemaField): string => types.data?.get(field.type)?.displayName ?? field.type;
  const reasonText = (reason: Reason): string => {
    switch (reason.key) {
      case 'types':
        return t('blocks.fieldBinder.reason.types', {
          types: (reason.types ?? []).map((key) => types.data?.get(key)?.displayName ?? key).join(', '),
        });
      case 'reference':
        return t('blocks.fieldBinder.reason.reference');
      case 'link':
        return t('blocks.fieldBinder.reason.link');
      default:
        return t(reason.message ?? '');
    }
  };
  const labelOf = (row: FieldRow): string =>
    row.link
      ? t('blocks.fieldBinder.link', { label: fieldLabel(row.field) })
      : searching
        ? segmentsLabel(row.segments)
        : fieldLabel(row.field);

  const { start, end } = windowOf(rows.length, scrollTop, VIEWPORT, ROW_HEIGHT);
  const loading = !definitions.has(collection) || (searching && needs.length > 0);
  const status = loading
    ? t('blocks.fieldBinder.loading')
    : rows.length === 0
      ? t(searching ? 'blocks.fieldBinder.noMatch' : 'blocks.fieldBinder.noFields')
      : null;

  return (
    <div className="flex min-w-0 flex-col gap-2" data-testid="field-binder-panel">
      <Input
        ref={input}
        role="combobox"
        aria-label={t('blocks.fieldBinder.search')}
        aria-expanded="true"
        aria-haspopup="tree"
        aria-autocomplete="list"
        aria-controls={`${id}-tree`}
        {...(current === undefined ? {} : { 'aria-activedescendant': `${id}-${current.id}` })}
        autoComplete="off"
        autoCapitalize="none"
        spellCheck={false}
        placeholder={t(accept.hops > 0 && names ? 'blocks.fieldBinder.searchPath' : 'blocks.fieldBinder.search')}
        testId="field-binder-search"
        value={query}
        onChange={(event) => type(event.target.value)}
        onKeyDown={onKeyDown}
      />
      {/* The wheel stays the list's own inside a modal dialog, whose scroll lock would take it. */}
      <div
        ref={tree}
        id={`${id}-tree`}
        role="tree"
        aria-label={t('blocks.fieldBinder.fields')}
        aria-busy={loading || undefined}
        data-testid="field-binder-tree"
        className="relative overflow-auto"
        style={{ maxHeight: VIEWPORT }}
        onScroll={(event) => setScrollTop(event.currentTarget.scrollTop)}
        onWheel={(event) => event.stopPropagation()}
        onTouchMove={(event) => event.stopPropagation()}
      >
        <div role="none" style={{ paddingTop: start * ROW_HEIGHT, paddingBottom: (rows.length - end) * ROW_HEIGHT }}>
          {rows.slice(start, end).map((row, offset) => {
            const taken = chosen.includes(row.path);
            const fits = pickable(row);
            const label = labelOf(row);
            const reason = taken ? t('blocks.fieldBinder.chosen') : row.reason === null ? null : reasonText(row.reason);
            const value = sampleText(sampled, row.segments, undefined, words);
            const kind = types.data === undefined && fields !== undefined ? '' : typeName(row.field);
            return (
              // biome-ignore lint/a11y/useKeyWithClickEvents: the search box holds focus and handles every key
              <div
                key={row.id}
                id={`${id}-${row.id}`}
                role="treeitem"
                tabIndex={-1}
                aria-level={searching ? 1 : row.level}
                {...(searching ? { 'aria-posinset': start + offset + 1, 'aria-setsize': rows.length } : {})}
                aria-selected={row === current}
                {...(row.expandable && !searching ? { 'aria-expanded': row.expanded } : {})}
                {...(fits || row.expandable ? {} : { 'aria-disabled': true })}
                data-testid={`field-binder-row-${row.id}`}
                title={names ? row.path : undefined}
                className={cn(
                  'flex cursor-default select-none items-center gap-2 rounded-sm pe-2 text-sm',
                  row === current ? 'bg-accent' : 'hover:bg-accent',
                )}
                style={{ height: ROW_HEIGHT, paddingInlineStart: searching ? 8 : 8 + (row.level - 1) * 16 }}
                onMouseDown={(event) => event.preventDefault()}
                onClick={() => {
                  setActive(row.id);
                  pick(row);
                }}
              >
                {row.expandable ? (
                  <button
                    type="button"
                    tabIndex={-1}
                    aria-hidden="true"
                    data-testid={`field-binder-toggle-${row.id}`}
                    className="flex size-5 shrink-0 items-center justify-center"
                    onClick={(event) => {
                      event.stopPropagation();
                      open(row);
                    }}
                  >
                    <Icon
                      name={
                        row.loading ? 'loader-circle' : row.expanded && !searching ? 'chevron-down' : 'chevron-right'
                      }
                      size="sm"
                    />
                  </button>
                ) : (
                  <span className="size-5 shrink-0" />
                )}
                <Icon
                  name={typeIcon(row.field, rendererOf(row.field))}
                  className={fits ? 'text-muted-fg' : 'opacity-50'}
                />
                <span className={cn('min-w-0 truncate', fits ? undefined : 'text-muted-fg')}>{label}</span>
                {/* The row's name (R37): label, type, path, and why it does not fit. A sample is not part of it. */}
                <span className="sr-only">{[kind === '' ? '' : `, ${kind}`, names ? ', ' : ''].join('')}</span>
                {names ? <span className="min-w-0 truncate font-mono text-muted-fg text-xs">{row.path}</span> : null}
                {reason === null ? null : <span className="sr-only">{`, ${reason}`}</span>}
                <span aria-hidden="true" className="ms-auto max-w-[45%] shrink-0 truncate ps-2 text-muted-fg text-xs">
                  {reason ?? value ?? kind}
                </span>
                {taken ? <Icon name="check" size="sm" /> : null}
              </div>
            );
          })}
        </div>
      </div>
      {status === null ? null : <p className="m-0 px-2 text-muted-fg text-sm">{status}</p>}
      <LiveRegion
        message={searching && !loading ? t('blocks.fieldBinder.matches', { count: rows.length }) : ''}
        testId="field-binder-matches"
      />
      {note === undefined ? null : <p className="m-0 px-2 text-muted-fg text-xs">{note}</p>}
      {footer}
    </div>
  );
}
