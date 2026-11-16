import { describe, expect, it } from 'vitest';
import { isSafeExternalUrl, parseTarget } from './targets.ts';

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
