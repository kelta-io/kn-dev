/**
 * The table of a record list (spec p1/11 → Record list; spec p2/28): sortable headers with
 * numbered levels, the first column sticky on horizontal scroll (C9), and optional group headers.
 */
import { type CollectionSchemaField, fieldValue, type JsonApiListDocument, type JsonApiResource } from '@kn/sdk';
import {
  Badge,
  cn,
  Icon,
  Table,
  TableBody,
  TableCell,
  TableHead,
  TableHeaderCell,
  TableRow,
  useMessages,
  useT,
} from '@kn/ui';
import { type KeyboardEvent, type MouseEvent, type ReactNode, useState } from 'react';
import { RouteLink, type RouteParams } from '../context.tsx';
import { FieldValue } from '../FieldValue.tsx';
import { fieldLabel, isSortable } from '../fields.ts';
import { type ReferenceLabels, referenceOf, useRenderers } from '../hooks.ts';
import type { RelatedColumn } from './related-columns.ts';
import type { SortLevel } from './state.ts';

/** The first column stays in place when the table scrolls sideways (spec p2/28 C9). */
export const STICKY_CELL = 'sticky left-0 z-[1] bg-surface';
export const STICKY_HEADER = 'sticky left-0 z-20 bg-muted';

export interface TableGroup {
  /** The group's value as text; null groups under "—". */
  readonly key: string | null;
  readonly label: string;
  readonly records: readonly JsonApiResource[];
  /** Undefined while the totals load or when the aggregate refused them. */
  readonly count?: number | undefined;
  readonly sums?: ReadonlyArray<{ readonly label: string; readonly value: string }> | undefined;
}

/**
 * A column a host adds after the field columns (code only): its own heading and cell per record,
 * such as the config editor's provenance (kn-dev spec p2/33 R32). Not sortable.
 */
export interface ExtraColumn {
  readonly key: string;
  readonly label: string;
  readonly cell: (record: JsonApiResource) => ReactNode;
}

export interface RecordTableProps {
  readonly collection: string;
  readonly label: string;
  readonly columnLabels?: ReadonlyMap<string, string | undefined>;
  readonly shown: readonly CollectionSchemaField[];
  readonly records: readonly JsonApiResource[];
  readonly references: ReferenceLabels;
  readonly relatedColumns?: ReadonlyMap<string, RelatedColumn> | undefined;
  readonly included?: JsonApiListDocument['included'];
  readonly detailRoute: string;
  readonly linkParams: (record: JsonApiResource) => RouteParams;
  readonly sort: readonly SortLevel[];
  /** A header's click; `add` when Shift is held (a further sort level). */
  readonly onSort: (field: string, add: boolean) => void;
  /** Numbered badges for the sort levels (the views toolbar's multi-sort). */
  readonly numbered?: boolean;
  readonly actionsLabel?: string | undefined;
  readonly actions?: ((record: JsonApiResource, index: number) => ReactNode) | undefined;
  readonly onOpen: (event: MouseEvent<HTMLTableRowElement>, record: JsonApiResource) => void;
  /** Rows by group, in order; without it the rows are `records`. */
  readonly groups?: readonly TableGroup[] | undefined;
  /** Host columns after the field columns. */
  readonly extraColumns?: readonly ExtraColumn[] | undefined;
}

export function groupTestId(key: string | null): string {
  return `group-header-${key ?? '—'}`;
}

const NO_EXTRA_COLUMNS: readonly ExtraColumn[] = [];
const NUMERIC: ReadonlySet<string> = new Set(['integer', 'number', 'currency', 'percent']);

export function RecordTable({
  collection,
  label,
  shown,
  columnLabels,
  records,
  references,
  relatedColumns,
  included,
  detailRoute,
  linkParams,
  sort,
  onSort,
  numbered = false,
  actionsLabel,
  actions,
  onOpen,
  groups,
  extraColumns = NO_EXTRA_COLUMNS,
}: RecordTableProps): ReactNode {
  const t = useT();
  const { formatterOf } = useRenderers();
  // Kn-dev spec ops/ui-ledger R9: a number's cells and header are tabular and right-aligned.
  const numeric = (field: CollectionSchemaField) => NUMERIC.has(formatterOf(field)) || undefined;
  const messages = useMessages();
  const [collapsed, setCollapsed] = useState<ReadonlySet<string>>(() => new Set());
  const includedById = new Map(included?.map((record) => [`${record.type}/${record.id}`, record] as const));
  const width = shown.length + extraColumns.length + (actions === undefined ? 0 : 1);
  let index = -1;
  const row = (record: JsonApiResource): ReactNode => {
    index += 1;
    const at = index;
    return (
      // The first cell's link is the keyboard path to the record; the row click is a mouse shortcut.
      <TableRow
        key={record.id}
        testId={`row-${at}`}
        className="cursor-pointer"
        onClick={(event) => onOpen(event, record)}
      >
        {shown.map((field, column) => {
          const related = relatedColumns?.get(field.name);
          const linkage = related === undefined ? undefined : record.relationships?.[related.relationship]?.data;
          const source =
            linkage && !Array.isArray(linkage) && linkage.type === related?.collection
              ? includedById.get(`${linkage.type}/${linkage.id}`)
              : undefined;
          const value =
            related === undefined ? fieldValue(record, field.name) : source?.attributes?.[related.fieldName];
          const target = related === undefined ? referenceOf(references, field, record) : undefined;
          const cell = (
            <FieldValue
              field={related?.field ?? field}
              value={value}
              reference={target}
              linkReference={column !== 0}
              attributes={related === undefined ? record.attributes : source?.attributes}
              diagnostic={record.meta?.formulaErrors?.[field.name]}
              className="inline-block max-w-80 truncate whitespace-nowrap align-middle"
            />
          );
          return (
            <TableCell
              key={field.name}
              className={column === 0 ? STICKY_CELL : undefined}
              data-numeric={numeric(related?.field ?? field)}
              title={
                target?.label ??
                (value === null || value === undefined
                  ? undefined
                  : typeof value === 'object'
                    ? JSON.stringify(value)
                    : String(value))
              }
            >
              {column === 0 ? (
                <RouteLink
                  route={detailRoute}
                  params={linkParams(record)}
                  className="font-medium text-primary underline-offset-4 hover:underline"
                >
                  {cell}
                </RouteLink>
              ) : (
                cell
              )}
            </TableCell>
          );
        })}
        {extraColumns.map((column) => (
          <TableCell key={`extra:${column.key}`} data-testid={`cell-${column.key}-${at}`}>
            {column.cell(record)}
          </TableCell>
        ))}
        {actions === undefined ? null : (
          <TableCell className="whitespace-nowrap py-0 text-right">{actions(record, at)}</TableCell>
        )}
      </TableRow>
    );
  };
  return (
    <Table testId="data-table" aria-label={label} className="min-w-[48rem]">
      <TableHead>
        <tr>
          {shown.map((field, column) => {
            const level = sort.findIndex((candidate) => candidate.field === field.name);
            // An app's message catalog can override table copy independently of field metadata.
            const key = `tenant.record-list.${collection}.${field.name}`;
            const text = columnLabels?.get(field.name) || (Object.hasOwn(messages, key) ? t(key) : fieldLabel(field));
            const sticky = column === 0 ? STICKY_HEADER : undefined;
            if (!isSortable(field)) {
              return (
                <TableHeaderCell key={field.name} testId={`header-${field.name}`} className={sticky}>
                  {text}
                </TableHeaderCell>
              );
            }
            return (
              <SortableHeader
                key={field.name}
                field={field.name}
                label={text}
                className={sticky}
                direction={sort[level]?.direction}
                first={level === 0}
                badge={numbered && sort.length > 1 && level >= 0 ? level + 1 : null}
                onSort={onSort}
              />
            );
          })}
          {extraColumns.map((column) => (
            <TableHeaderCell key={`extra:${column.key}`} testId={`header-${column.key}`}>
              {column.label}
            </TableHeaderCell>
          ))}
          {actions === undefined ? null : (
            <TableHeaderCell>
              <span className="sr-only">{actionsLabel}</span>
            </TableHeaderCell>
          )}
        </tr>
      </TableHead>
      <TableBody>
        {groups === undefined
          ? records.map(row)
          : groups.map((group) => {
              const id = group.key ?? '';
              const closed = collapsed.has(id);
              return [
                <tr key={`group:${id}`} className="bg-muted/60">
                  <td colSpan={width} className={cn('border-border border-b px-3 py-1')}>
                    <button
                      type="button"
                      data-testid={groupTestId(group.key)}
                      aria-expanded={!closed}
                      onClick={() =>
                        setCollapsed((current) => {
                          const next = new Set(current);
                          if (closed) next.delete(id);
                          else next.add(id);
                          return next;
                        })
                      }
                      className="inline-flex items-center gap-2 rounded-sm font-medium text-fg text-sm"
                    >
                      <Icon name={closed ? 'chevron-right' : 'chevron-down'} className="size-3.5" />
                      <span>{group.label}</span>
                      {group.count === undefined ? null : (
                        <Badge>{t('blocks.list.groupCount', { count: group.count })}</Badge>
                      )}
                      {(group.sums ?? []).map((sum) => (
                        <span key={sum.label} className="text-muted-fg text-xs">
                          {t('blocks.list.groupSum', { field: sum.label, sum: sum.value })}
                        </span>
                      ))}
                    </button>
                  </td>
                </tr>,
                ...(closed ? [] : group.records.map(row)),
              ];
            })}
      </TableBody>
    </Table>
  );
}

export interface SortableHeaderProps {
  readonly field: string;
  readonly label: string;
  readonly className?: string | undefined;
  readonly direction: 'asc' | 'desc' | undefined;
  /** `aria-sort` goes on the first level only. */
  readonly first: boolean;
  readonly badge: number | null;
  readonly onSort: (field: string, add: boolean) => void;
}

/**
 * A sortable header: a button that sorts; Shift-click or Shift+Enter adds a level. ARIA:
 * `aria-sort` on the first level's header cell.
 */
export function SortableHeader({
  field,
  label,
  className,
  direction,
  first,
  badge,
  onSort,
}: SortableHeaderProps): ReactNode {
  const icon = direction === 'asc' ? 'arrow-up' : direction === 'desc' ? 'arrow-down' : 'arrow-up-down';
  const ariaSort = first && direction !== undefined ? (direction === 'asc' ? 'ascending' : 'descending') : 'none';
  function onKeyDown(event: KeyboardEvent<HTMLButtonElement>): void {
    if (event.key === 'Enter' && event.shiftKey) {
      event.preventDefault();
      onSort(field, true);
    }
  }
  return (
    <TableHeaderCell testId={`header-${field}`} aria-sort={ariaSort} className={className}>
      <button
        type="button"
        onClick={(event) => onSort(field, event.shiftKey)}
        onKeyDown={onKeyDown}
        className={cn(
          'inline-flex min-h-6 w-full items-center gap-2 rounded-sm text-left transition-colors hover:text-fg',
          // Kn-dev spec ops/ui-ledger R15: the sorted column is fg and semibold, with its arrow.
          direction !== undefined && 'font-semibold text-fg',
        )}
      >
        {label}
        <Icon name={icon} className="size-3" />
        {badge === null ? null : (
          <span aria-hidden className="rounded-full bg-primary/15 px-1.5 text-[0.65rem] text-primary tabular-nums">
            {badge}
          </span>
        )}
      </button>
    </TableHeaderCell>
  );
}
