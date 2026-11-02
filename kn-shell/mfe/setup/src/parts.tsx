// Small parts the setup pages share: reading a route parameter and the misconfigured-route page
// (the shell's own copies stay in the shell; a bundle imports only `@kn/shell-api`).
import { ErrorMessage, Page, PageHeader, useT } from '@kn/ui';
import type { ReactNode } from 'react';

export function text(value: unknown): string | null {
  return typeof value === 'string' && value !== '' ? value : null;
}

/** A route row whose `params` this page cannot use. */
export function Misconfigured({ route }: { readonly route: string }): ReactNode {
  const t = useT();
  return (
    <Page testId="misconfigured-page">
      <PageHeader title={t('shell.misconfigured.title')} />
      <ErrorMessage detail={t('shell.misconfigured.detail', { route })} />
    </Page>
  );
}

const isObject = (value: unknown): value is Readonly<Record<string, unknown>> =>
  typeof value === 'object' && value !== null && !Array.isArray(value);

/** A scalar as the filter value a list sends (`true` → `'true'`). */
function scalar(value: unknown): string | undefined {
  return typeof value === 'string' || typeof value === 'number' || typeof value === 'boolean'
    ? String(value)
    : undefined;
}

export interface StatSpec {
  readonly label: string;
  readonly collection: string;
  /** Field → value, sent as `filter[<field>][eq]`. */
  readonly filter: Readonly<Record<string, string>>;
}

/** The setup hub's `params.stats`: `[{label, collection, filter?}]`. */
export function statSpecs(value: unknown): StatSpec[] {
  if (!Array.isArray(value)) {
    return [];
  }
  return value.flatMap((item): StatSpec[] => {
    if (!isObject(item) || typeof item.label !== 'string' || text(item.collection) === null) {
      return [];
    }
    const filter: Record<string, string> = {};
    if (isObject(item.filter)) {
      for (const [key, v] of Object.entries(item.filter)) {
        const s = scalar(v);
        if (s !== undefined) {
          filter[key] = s;
        }
      }
    }
    return [{ label: item.label, collection: String(item.collection), filter }];
  });
}
