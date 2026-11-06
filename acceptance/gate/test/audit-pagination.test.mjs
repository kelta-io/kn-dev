import assert from 'node:assert/strict';
import test from 'node:test';
import { nextAuditPage } from '../../api/support/audit-pagination.ts';
const original = new URL('http://example.test/tenant/api/audit-events?filter[user][eq]=opaque-user&sort=-occurredAt&page[size]=100&page[number]=1');
const next = () => { const url = new URL(original); url.searchParams.set('page[number]', '2'); return url; };
test('audit pagination follows actual next link with identical decoded query', () => {
  const link = next();
  assert.equal(nextAuditPage(link.pathname + link.search, original, original, 1).href, link.href);
});
test('audit pagination rejects sibling, suffix, foreign origin and credentials', () => {
  for (const mutate of [u => u.pathname += '-extra', u => u.pathname += '/id', u => u.pathname = '/other/api/audit-events', u => u.hostname = 'foreign.test', u => u.username = 'caller', u => u.hash = '#tail']) {
    const url = next(); mutate(url);
    assert.throws(() => nextAuditPage(url.href, original, original, 1));
  }
});
test('audit pagination rejects rewritten, removed, extra and duplicate immutable parameters', () => {
  for (const mutate of [u => u.searchParams.set('filter[user][eq]', 'other'), u => u.searchParams.delete('filter[user][eq]'), u => u.searchParams.set('sort', 'occurredAt'), u => u.searchParams.set('page[size]', '1'), u => u.searchParams.set('include', 'user'), u => u.searchParams.append('filter[user][eq]', 'opaque-user')]) {
    const url = next(); mutate(url);
    assert.throws(() => nextAuditPage(url.href, original, original, 1));
  }
});
test('audit pagination rejects absent, repeated, skipped and duplicate page numbers', () => {
  for (const value of ['', '1', '3', '02', 'NaN', '9007199254740993']) {
    const url = next(); url.searchParams.set('page[number]', value);
    assert.throws(() => nextAuditPage(url.href, original, original, 1));
  }
  const duplicate = next(); duplicate.searchParams.append('page[number]', '2');
  assert.throws(() => nextAuditPage(duplicate.href, original, original, 1));
});
