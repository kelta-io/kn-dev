import { describe, expect, it } from 'vitest';
import { isSafeExternalUrl, parseTarget, resolveBindings } from './targets.ts';

describe('router/targets external', () => {
  it.each(['https://example.com/docs', 'http://example.com', 'mailto:help@example.com', 'tel:+15550100'])(
    '%s is safe',
    (url) => {
      expect(isSafeExternalUrl(url)).toBe(true);
    },
  );

  it.each([
    '//example.com',
    '/relative',
    'javascript:alert(1)',
    'data:text/html,x',
    'https:example.com',
    'https://user:secret@example.com',
    `https://example.com/${'a'.repeat(2048)}`,
  ])('%s is refused', (url) => {
    expect(isSafeExternalUrl(url)).toBe(false);
  });

  it('newTab defaults to true', () => {
    expect(parseTarget({ kind: 'external', url: 'https://example.com' })).toEqual({
      kind: 'external',
      url: 'https://example.com',
      newTab: true,
    });
    expect(parseTarget({ kind: 'external', url: 'https://example.com', newTab: false })).toMatchObject({
      newTab: false,
    });
  });

  it('a bad url in the manifest is the placeholder, never a navigation', () => {
    expect(parseTarget({ kind: 'external', url: 'javascript:alert(1)' })).toEqual({
      kind: 'unsupported',
      ref: 'external',
    });
  });
});

describe('router/targets resolveBindings', () => {
  it('replaces a binding at any depth', () => {
    expect(resolveBindings({ a: { b: [{ $route: 'id' }] }, c: 'x' }, { id: '7' })).toEqual({ a: { b: ['7'] }, c: 'x' });
  });

  it('keeps every value with no binding under it, by identity (a re-render keeps the bundle loader)', () => {
    const blocks = { kindOf: () => undefined, load: () => Promise.resolve(null) };
    const target = { params: { collection: 'tasks' }, setup: true, blocks };
    const params = { name: 'core.views.edit', target };
    expect(resolveBindings(params, {})).toBe(params);
    const bound = { name: { $route: 'view' }, target };
    const resolved = resolveBindings(bound, { view: 'v' }) as typeof params;
    expect(resolved).not.toBe(bound);
    expect(resolved.name).toBe('v');
    expect(resolved.target).toBe(target);
    expect(resolved.target.blocks).toBe(blocks);
    const list = [target, 'x'];
    expect(resolveBindings(list, {})).toBe(list);
  });
});
