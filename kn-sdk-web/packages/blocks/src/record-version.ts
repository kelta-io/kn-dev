import type { JsonApiResource } from '@kn/sdk';
import { recordKeys, recordsQuery, useApi } from '@kn/sdk/react';
import { useT } from '@kn/ui';
import { skipToken, useQuery } from '@tanstack/react-query';
import { createContext, useMemo } from 'react';
import { isRecordId } from './fields.ts';

/** The open version of the record's History tab, shared with the timeline's links (R20, R23). */
export interface RecordVersionSelection {
  readonly version: number | null;
  open(version: number): void;
  back(): void;
}

export const RecordVersion = createContext<RecordVersionSelection | null>(null);

/** The display names of `ids`; unavailable UUIDs use a generic label. */
export function useUserLabels(ids: readonly string[]): (id: string) => string {
  const client = useApi();
  const t = useT();
  const unique = useMemo(() => [...new Set(ids)].sort(), [ids]);
  const users = useQuery({
    ...(unique.length === 0
      ? { queryKey: [...recordKeys.all(client.slug), 'no-users'], queryFn: skipToken }
      : recordsQuery(client, 'users', { filter: { id: { in: unique } }, page: { number: 1, size: unique.length } })),
    retry: false,
  });
  return useMemo(() => {
    const labels = new Map<string, string>();
    for (const row of (users.data?.data ?? []) as readonly JsonApiResource[]) {
      const { firstName, lastName, email } = row.attributes;
      const name = [firstName, lastName].filter((part) => typeof part === 'string' && part !== '').join(' ');
      labels.set(row.id, name !== '' ? name : typeof email === 'string' ? email : t('blocks.reference.unknownUser'));
    }
    return (id: string) => labels.get(id) ?? (isRecordId(id) ? t('blocks.reference.unknownUser') : id);
  }, [users.data, t]);
}
