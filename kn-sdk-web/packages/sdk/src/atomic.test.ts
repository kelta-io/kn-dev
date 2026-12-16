import { describe, expect, it } from 'vitest';
import { ATOMIC_MEDIA_TYPE, add, atomicErrors, atomicRequest, remove, update } from './atomic.ts';

describe('atomic request builder', () => {
  it('builds the extension document in order, with lids and linkages', () => {
    const document = atomicRequest([
      add('orders', { attributes: { name: 'o-1' } }, 'o1'),
      add('lines', { attributes: { qty: 2 }, relationships: { order: { type: 'orders', lid: 'o1' } } }),
      update({ type: 'orders', lid: 'o1' }, { attributes: { note: 'x' } }, '"v1"'),
      remove({ type: 'lines', id: '7' }),
    ]);
    expect(document['atomic:operations']).toEqual([
      { op: 'add', data: { type: 'orders', lid: 'o1', attributes: { name: 'o-1' } } },
      {
        op: 'add',
        data: {
          type: 'lines',
          attributes: { qty: 2 },
          relationships: { order: { data: { type: 'orders', lid: 'o1' } } },
        },
      },
      {
        op: 'update',
        ref: { type: 'orders', lid: 'o1' },
        data: { type: 'orders', attributes: { note: 'x' } },
        meta: { ifMatch: '"v1"' },
      },
      { op: 'remove', ref: { type: 'lines', id: '7' } },
    ]);
    expect(ATOMIC_MEDIA_TYPE).toContain('ext="https://jsonapi.org/ext/atomic"');
  });

  it('maps errors back to their operations by pointer', () => {
    expect(
      atomicErrors([
        { code: 'required', source: { pointer: '/atomic:operations/1/data/attributes/name' }, meta: { lid: 'b' } },
        { code: 'maxItems', source: { pointer: '/atomic:operations' } },
        { code: 'ATOMIC_DDL_MIXED', source: { pointer: '/atomic:operations/3' } },
      ]),
    ).toEqual([
      { operation: 1, code: 'required', pointer: '/data/attributes/name', lid: 'b' },
      { operation: 3, code: 'ATOMIC_DDL_MIXED', pointer: '' },
    ]);
  });
});
