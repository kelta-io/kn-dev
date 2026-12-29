// The run-as picker (kn-dev specs p3/13 C10, p6/17 R22): an active user's email.
import { fetchAllPages } from '@kn/sdk';
import { useApi } from '@kn/sdk/react';
import { Field, Input, useT } from '@kn/ui';
import { useQuery } from '@tanstack/react-query';
import { type ReactNode, useId } from 'react';
import { USERS } from '../../api.ts';
import type { Row } from './model.ts';

/** The tenant's active users' emails, for a run-as picker (C10). */
function useUserEmails(): readonly string[] {
  const api = useApi();
  const users = useQuery({
    queryKey: ['flow-designer', 'run-as-users'],
    queryFn: async ({ signal }) =>
      (
        await fetchAllPages<Row<{ readonly email?: string }>>(
          api,
          `/api/${USERS}`,
          { 'filter[status]': 'ACTIVE', [`fields[${USERS}]`]: 'email', sort: 'email', 'page[size]': '100' },
          { signal },
        )
      ).flatMap((row) => (typeof row.attributes.email === 'string' ? [row.attributes.email] : [])),
    staleTime: 60_000,
  });
  return users.data ?? [];
}

export function RunAsInput({
  id,
  value,
  onChange,
  error,
}: {
  readonly id: string;
  readonly value: string;
  readonly onChange: (value: string) => void;
  readonly error?: string | undefined;
}): ReactNode {
  const t = useT();
  const emails = useUserEmails();
  const listId = `${useId()}-users`;
  return (
    <Field id={id} label={t('core.flows.runAs')} description={t('core.flows.runAsHint')} error={error}>
      {(aria) => (
        <>
          <Input
            {...aria}
            list={listId}
            type="email"
            autoComplete="off"
            value={value}
            onChange={(event) => onChange(event.target.value)}
          />
          <datalist id={listId}>
            {emails.map((email) => (
              <option key={email} value={email} />
            ))}
          </datalist>
        </>
      )}
    </Field>
  );
}
