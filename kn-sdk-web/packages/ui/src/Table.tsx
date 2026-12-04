import type { ComponentPropsWithRef, ReactNode } from 'react';
import { cn } from './cn.ts';
import { Icon } from './Icon.tsx';
import { useT } from './i18n.tsx';

export interface TableProps extends ComponentPropsWithRef<'table'> {
  readonly testId?: string | undefined;
}

/**
 * A data table with `<table>` semantics (spec p1/11 → Accessibility → Tables): `scope="col"`
 * headers, sort buttons in the header cells, `aria-sort` on the `th`.
 */
export function Table({ className, testId, ...rest }: TableProps): ReactNode {
  const t = useT();
  return (
    <section
      aria-label={rest['aria-label'] ?? t('ui.table.scroll')}
      // biome-ignore lint/a11y/noNoninteractiveTabindex: the bounded scroll region must be keyboard-scrollable
      tabIndex={0}
      className="kn-table-frame max-h-[min(70vh,48rem)] w-full overflow-auto rounded-lg border border-border bg-surface"
    >
      <table
        data-testid={testId}
        className={cn('w-full caption-bottom border-separate border-spacing-0 text-sm tabular-nums', className)}
        {...rest}
      />
    </section>
  );
}

export const TableHead = ({ className, ...rest }: ComponentPropsWithRef<'thead'>): ReactNode => (
  <thead className={cn('sticky top-0 z-10 bg-muted', className)} {...rest} />
);

export const TableBody = (props: ComponentPropsWithRef<'tbody'>): ReactNode => <tbody {...props} />;

export interface TableRowProps extends ComponentPropsWithRef<'tr'> {
  readonly testId?: string | undefined;
}

export function TableRow({ className, testId, ...rest }: TableRowProps): ReactNode {
  return (
    <tr
      data-testid={testId}
      className={cn(
        'h-[var(--kn-table-row-height)] transition-colors hover:bg-bg focus-within:bg-bg aria-selected:bg-[color-mix(in_srgb,var(--kn-color-primary)_8%,var(--kn-color-surface))] [&:last-child>td]:border-b-0',
        className,
      )}
      {...rest}
    />
  );
}

export interface TableHeaderCellProps extends ComponentPropsWithRef<'th'> {
  readonly testId?: string | undefined;
}

export function TableHeaderCell({ className, testId, ...rest }: TableHeaderCellProps): ReactNode {
  return (
    <th
      data-testid={testId}
      scope="col"
      className={cn(
        'whitespace-nowrap border-border border-b px-3 py-1.5 text-left font-medium text-muted-fg text-xs aria-[sort=ascending]:font-semibold aria-[sort=ascending]:text-fg aria-[sort=descending]:font-semibold aria-[sort=descending]:text-fg data-numeric:text-right',
        className,
      )}
      {...rest}
    />
  );
}

/**
 * A body cell. A number's cell carries `data-numeric` (kn-dev spec ops/ui-ledger R9): tabular
 * figures, aligned right; give its header cell the same attribute.
 */
export const TableCell = ({ className, ...rest }: ComponentPropsWithRef<'td'>): ReactNode => (
  <td
    className={cn(
      'border-accent border-b px-3 py-[var(--kn-table-cell-block)] align-middle text-fg data-numeric:text-right data-numeric:tabular-nums',
      className,
    )}
    {...rest}
  />
);

export type SortDirection = 'ascending' | 'descending' | 'none';

export interface SortHeaderProps {
  readonly label: string;
  readonly direction: SortDirection;
  readonly onSort: () => void;
  readonly testId?: string | undefined;
}

/**
 * A sortable column header: a `th` with `aria-sort` holding a button. Keyboard: the button
 * sorts (Enter, Space). ARIA: `aria-sort` on the header cell; the button's name is the label.
 */
export function SortHeader({ label, direction, onSort, testId }: SortHeaderProps): ReactNode {
  const icon = direction === 'ascending' ? 'arrow-up' : direction === 'descending' ? 'arrow-down' : 'arrow-up-down';
  return (
    <TableHeaderCell testId={testId} aria-sort={direction}>
      <button
        type="button"
        onClick={onSort}
        className={cn(
          'inline-flex min-h-6 items-center gap-1.5 rounded-sm text-left transition-colors hover:text-fg',
          direction === 'none' && '[&>svg]:opacity-40',
        )}
      >
        {label}
        <Icon name={icon} className="size-3" />
      </button>
    </TableHeaderCell>
  );
}
