import type { ApiClient } from '@kn/sdk';
import { expect, it, vi } from 'vitest';
import { directoryRecords } from './directoryRecords.ts';

it('keeps employees below their own account and retains the configured status', async () => {
  const definition = {
    sources: { workers: { collection: 'workers', fields: ['account', 'name', 'status'] } },
    branches: [
      {
        source: 'workers',
        joins: [],
        key: ['base.account', 'base.id'],
        parent: ['base.account'],
        label: 'base.name',
        search: 'base.id',
        target: 'base',
        kind: 'Employee',
        status: 'base.status',
      },
    ],
  };
  const workers = ['east', 'west'].map((account) => ({
    type: 'workers',
    id: `${account}-worker`,
    attributes: { name: 'Alex', status: 'working' },
    relationships: { account: { data: { type: 'accounts', id: account } } },
  }));
  const get = vi
    .fn()
    .mockResolvedValueOnce({ data: { data: [{ attributes: { definition } }] } })
    .mockResolvedValueOnce({ data: { data: workers } });
  const { rows } = await directoryRecords({ get } as unknown as ApiClient, 'directory', new AbortController().signal);
  expect(rows.map((row) => [row.id, row.relationships.parent_node?.data?.id, row.attributes.status])).toEqual([
    ['east/east-worker', 'east', 'working'],
    ['west/west-worker', 'west', 'working'],
  ]);
});
