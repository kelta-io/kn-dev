// The internal rules of spec p2/19 the browser cases cannot pin: what an audit page asks for, and
// how a quota's numbers become a state (R7, R10).
import { describe, expect, it } from 'vitest';
import { auditQuery, NO_AUDIT_FILTERS, nextPosition, nextRange, quotaReading, tenantWritable } from './model.ts';

describe('auditQuery', () => {
  it('sends only the filters set, trimmed, and the page size', () => {
    expect(auditQuery({ ...NO_AUDIT_FILTERS, configType: ' profiles ', actorId: '' }, 10, null)).toEqual({
      'page[size]': '10',
      'filter[configType][eq]': 'profiles',
    });
  });

  it("follows a page with the server's opaque position, never an offset", () => {
    const query = auditQuery(NO_AUDIT_FILTERS, 1, '1-abc');
    expect(query['filter[before]']).toBe('1-abc');
    expect(Object.keys(query).some((name) => name.startsWith('page[number]'))).toBe(false);
  });
});

describe('next link', () => {
  const next =
    '/acme/api/admin/config/audit?page%5Bsize%5D=1&filter%5Bsince%5D=2026-01-01T00%3A00%3A00Z&filter%5Buntil%5D=2026-01-02T00%3A00%3A00Z&filter%5Bbefore%5D=1-pos';

  it('yields its position and resolved range', () => {
    expect(nextPosition(next)).toBe('1-pos');
    expect(nextRange(next)).toEqual({ since: '2026-01-01T00:00:00Z', until: '2026-01-02T00:00:00Z' });
  });

  it('ends paging when absent', () => {
    expect(nextPosition(null)).toBeNull();
    expect(nextPosition(undefined)).toBeNull();
    expect(nextRange(null)).toBeNull();
  });
});

describe('quotaReading', () => {
  it('keeps unlimited, unknown, zero, over and within apart', () => {
    expect(quotaReading(null, 4)).toEqual({ state: 'unlimited', percent: null });
    expect(quotaReading(10, undefined)).toEqual({ state: 'unknown', percent: null });
    expect(quotaReading(0, 0)).toEqual({ state: 'at', percent: null });
    expect(quotaReading(0, 1)).toEqual({ state: 'over', percent: null });
    expect(quotaReading(10, 12)).toEqual({ state: 'over', percent: 120 });
    expect(quotaReading(10, 10)).toEqual({ state: 'at', percent: 100 });
    expect(quotaReading(10, 3)).toEqual({ state: 'within', percent: 30 });
  });

  it('never turns unavailable usage into zero', () => {
    expect(quotaReading(10, null).state).toBe('unknown');
  });
});

describe('tenantWritable', () => {
  it('needs the tenant scope and an unprotected definition', () => {
    expect(tenantWritable({ allowedScopes: ['platform', 'tenant'] })).toBe(true);
    expect(tenantWritable({ allowedScopes: ['platform'] })).toBe(false);
    expect(tenantWritable({ allowedScopes: ['tenant'], protected: true })).toBe(false);
    expect(tenantWritable(undefined)).toBe(false);
  });
});
