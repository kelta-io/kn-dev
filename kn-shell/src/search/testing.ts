// Fixtures for the search tests: hits as kn-core answers `GET /api/_search` (spec p2/32 C2).
import type { SearchHit } from '@kn/sdk';
import { jsonApi } from '../testing/shell.tsx';

export const hit = (collection: string, id: string, label: string): SearchHit => ({
  type: collection,
  id,
  links: { self: `/acme-co/api/${collection}/${id}` },
  meta: { label },
});

export const hits = (data: readonly SearchHit[]): Response =>
  jsonApi(200, { data, links: { self: '/acme-co/api/_search' } });

export const collection = (name: string, displayName: string) => ({
  type: 'collections',
  id: `id-${name}`,
  attributes: { name, displayName, active: true, systemCollection: false },
});
