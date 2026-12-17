import { describe, expect, it } from 'vitest';
import { readSnapshot, snapshotItems, snapshotRequest } from './snapshots.ts';

const document = {
  data: {
    type: 'data-snapshots',
    attributes: {
      items: [
        {
          kind: 'setting',
          key: { key: 'a.b' },
          version: null,
          value: 3,
          digest: 'sha256:1',
        },
        {
          kind: 'record',
          key: { collection: 'invoices', id: 'i1' },
          version: 2,
          value: { number: '1' },
          digest: 'sha256:2',
        },
      ],
    },
  },
};

describe('data snapshots', () => {
  it('builds the capture document', () => {
    expect(
      snapshotRequest({
        spec: 's',
        params: { invoice: 'i1' },
        subject: { collection: 'runs', id: 'r1' },
      }),
    ).toEqual({
      data: {
        type: 'data-snapshots',
        attributes: {
          spec: 's',
          params: { invoice: 'i1' },
          subject: { collection: 'runs', id: 'r1' },
        },
      },
    });
  });

  it('reads a pinned item by kind and key', () => {
    expect(readSnapshot(document, 'record', { collection: 'invoices', id: 'i1' })?.value).toEqual({ number: '1' });
    expect(readSnapshot(document, 'setting', { key: 'a.b' })?.value).toBe(3);
    expect(readSnapshot(document, 'record', { id: 'other' })).toBeUndefined();
    expect(snapshotItems(null)).toEqual([]);
  });
});
