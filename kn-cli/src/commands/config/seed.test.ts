import { existsSync, mkdtempSync, readFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { describe, expect, it } from 'vitest';

import { cli } from '../../testing/seed.ts';
import { sent, world } from '../../testing/world.ts';
import { keyPart, seedFiles } from './seed.ts';

const json = (document: unknown) =>
  new Response(JSON.stringify(document), { status: 200, headers: { 'content-type': 'application/vnd.api+json' } });

const SET = {
  type: 'field-definition-sets',
  id: 's1',
  attributes: {
    selector: { country: 'DE' },
    selectorHash: 'ab12',
    effectiveFrom: '2026-01-01',
    status: 'published',
    version: 2,
    createdAt: '2026-01-01T00:00:00Z',
    publishedAt: '2026-01-02T00:00:00Z',
  },
  relationships: { field: { data: { type: 'fields', id: 'f1' } } },
};
const DRAFT = { ...SET, id: 's0', attributes: { ...SET.attributes, status: 'draft', version: null } };
const ITEM = {
  type: 'field-definitions',
  id: 'i1',
  attributes: { key: 'taxId', label: 'Tax id', itemType: 'STRING', required: true, set: undefined },
  relationships: { set: { data: { type: 'field-definition-sets', id: 's1' } } },
};

describe('kelta config seed pull (kn-dev spec p10/11 R8)', () => {
  it('a seed key part escapes upper case and underscore, so two names never collide', () => {
    expect(keyPart('workerDetails')).toBe('worker_details');
    expect(keyPart('a_b')).toBe('a__b');
    expect(keyPart('aB')).not.toBe(keyPart('a_b'));
    expect(() => keyPart('a.b')).toThrow();
  });

  it('writes a published set and its items as seed files, relationships by seed key; drafts are left out', () => {
    const files = seedFiles([SET, DRAFT], [ITEM], new Map([['f1', 'workers.details']]));
    expect(files.map((f) => f.file)).toEqual([
      'seed/field-definition-sets/k~workers-details-ab12-v2.json',
      'seed/field-definitions/k~workers-details-ab12-v2-tax_id.json',
    ]);
    expect(files[0]?.content).toEqual({
      key: 'workers-details-ab12-v2',
      attributes: { selector: { country: 'DE' }, effectiveFrom: '2026-01-01', status: 'published' },
      relationships: { field: { collection: 'fields', key: 'workers.details' } },
    });
    expect(files[1]?.content).toEqual({
      key: 'workers-details-ab12-v2-tax_id',
      attributes: { key: 'taxId', label: 'Tax id', itemType: 'STRING', required: true },
      relationships: { set: { collection: 'field-definition-sets', key: 'workers-details-ab12-v2' } },
    });
  });

  it('reads only (GET), writes the files and never overwrites them', async () => {
    const { rt, fake } = await world();
    fake.answers.set('GET /api/field-definition-sets', () =>
      json({
        data: [SET],
        included: [
          {
            type: 'fields',
            id: 'f1',
            attributes: { name: 'details' },
            relationships: { collection: { data: { type: 'collections', id: 'c1' } } },
          },
          { type: 'collections', id: 'c1', attributes: { name: 'workers' } },
        ],
        links: { next: null },
      }),
    );
    fake.answers.set('GET /api/field-definitions', () => json({ data: [ITEM], links: { next: null } }));
    const out = mkdtempSync(path.join(tmpdir(), 'kn-cli-seed-'));
    expect(await cli(rt, ['config', 'seed', 'pull', 'field-definition-sets', '--out', out])).toBe(0);
    expect(sent(rt).every((line) => line.startsWith('GET '))).toBe(true);
    const file = path.join(out, 'seed/field-definition-sets/k~workers-details-ab12-v2.json');
    expect(JSON.parse(readFileSync(file, 'utf8')).key).toBe('workers-details-ab12-v2');
    expect(existsSync(path.join(out, 'seed/field-definitions/k~workers-details-ab12-v2-tax_id.json'))).toBe(true);
    expect(await cli(rt, ['config', 'seed', 'pull', 'field-definition-sets', '--out', out])).not.toBe(0);
    expect(rt.captured.err).toContain('FILE_EXISTS');
    expect(await cli(rt, ['config', 'seed', 'pull', 'accounts', '--out', out])).toBe(2);
  });
});
