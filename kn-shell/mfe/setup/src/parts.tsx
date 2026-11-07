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
