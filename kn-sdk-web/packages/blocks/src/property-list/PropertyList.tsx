import { useT } from '@kn/ui';
import type { ReactNode } from 'react';

export interface PropertyListProps {
  /** An object of name and value pairs, or a list of `{key, value}` objects. */
  readonly value?: Readonly<Record<string, unknown>> | readonly unknown[] | null | undefined;
  /** The accessible name of the list. */
  readonly title?: string | undefined;
  readonly testId?: string | undefined;
}

export interface Property {
  readonly name: string;
  readonly value: string;
}

function shown(value: unknown): string {
  if (value === null || value === undefined) {
    return '';
  }
  return typeof value === 'string' || typeof value === 'number' || typeof value === 'boolean'
    ? String(value)
    : JSON.stringify(value);
}

/**
 * The pairs of `value`, by name: an object's own entries, or a list's `{key, value}` items (the
 * shape of OpenTelemetry attributes). Every value is text; an object or list is its JSON.
 */
export function properties(value: unknown): readonly Property[] {
  const pairs: Property[] = [];
  if (Array.isArray(value)) {
    for (const item of value) {
      if (typeof item === 'object' && item !== null && !Array.isArray(item)) {
        const { key, value: inner } = item as { key?: unknown; value?: unknown };
        if (typeof key === 'string' && key !== '') {
          pairs.push({ name: key, value: shown(inner) });
        }
      }
    }
  } else if (typeof value === 'object' && value !== null) {
    for (const [name, inner] of Object.entries(value)) {
      pairs.push({ name, value: shown(inner) });
    }
  }
  return pairs.sort((a, b) => (a.name < b.name ? -1 : a.name > b.name ? 1 : 0));
}

/** Label and value pairs as a description list (kn-dev spec p4/16 G9), values as plain text. */
export function PropertyList({ value, title, testId = 'property-list' }: PropertyListProps): ReactNode {
  const t = useT();
  const pairs = properties(value);
  if (pairs.length === 0) {
    return (
      <p data-testid={`${testId}-empty`} className="text-muted-fg text-sm">
        {t('blocks.propertyList.empty')}
      </p>
    );
  }
  return (
    <dl
      data-testid={testId}
      aria-label={title}
      className="grid grid-cols-[minmax(8rem,auto)_1fr] gap-x-4 gap-y-1 text-sm"
    >
      {pairs.map((pair) => (
        <div key={pair.name} data-testid={`${testId}-item`} className="contents">
          <dt className="break-all font-mono text-muted-fg text-xs">{pair.name}</dt>
          <dd className="whitespace-pre-wrap break-all">{pair.value}</dd>
        </div>
      ))}
    </dl>
  );
}
