import { describe, expect, it } from 'vitest';
import { LEDGER_POSTINGS, LEDGER_REVERSALS, ledgerPosting, ledgerReversal } from './ledger.ts';

describe('ledger documents', () => {
  it('posts entries as attributes, or as resources when one has relationships', () => {
    const cash = { account: 'cash', amount: { amount: '10.00', currency: 'USD' } };
    const sales = { account: 'sales', amount: { amount: '-10.00', currency: 'USD' } };
    expect(ledgerPosting('k1', [{ attributes: cash }, { attributes: sales }])).toEqual({
      data: { type: LEDGER_POSTINGS, attributes: { postingKey: 'k1', entries: [cash, sales] } },
    });
    expect(
      ledgerPosting('k2', [{ attributes: cash, relationships: { customer: { type: 'customers', id: '7' } } }]),
    ).toEqual({
      data: {
        type: LEDGER_POSTINGS,
        attributes: {
          postingKey: 'k2',
          entries: [{ attributes: cash, relationships: { customer: { data: { type: 'customers', id: '7' } } } }],
        },
      },
    });
  });

  it('reverses a group, with the optional date and reason', () => {
    expect(ledgerReversal('r1', 'g1')).toEqual({
      data: { type: LEDGER_REVERSALS, attributes: { postingKey: 'r1', group: 'g1' } },
    });
    expect(ledgerReversal('r1', 'g1', { effectiveDate: '2026-12-31', reason: 'duplicate' }).data.attributes).toEqual({
      postingKey: 'r1',
      group: 'g1',
      effectiveDate: '2026-12-31',
      reason: 'duplicate',
    });
  });
});
