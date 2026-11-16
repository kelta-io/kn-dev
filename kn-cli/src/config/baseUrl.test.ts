import { describe, expect, it } from 'vitest';

import { readBaseUrl } from './baseUrl.ts';

describe('base URLs (spec p5/19 C29)', () => {
  it("parseBaseUrl's refusals", () => {
    for (const bad of [
      'kelta.example/acme',
      'https://kelta.example',
      'https://kelta.example/',
      'https://kelta.example/a/b',
      'https://kelta.example/acme?x=1',
      'https://kelta.example/acme#f',
      'https://user:pw@kelta.example/acme',
      'https://kelta.example/../acme',
      'https://kelta.example/ACME',
      'ftp://kelta.example/acme',
    ]) {
      expect(() => readBaseUrl(bad), bad).toThrow(expect.objectContaining({ code: 'INVALID_ARGUMENTS', exitCode: 2 }));
    }
    expect(readBaseUrl('https://kelta.example/acme/')).toEqual({
      value: 'https://kelta.example/acme',
      origin: 'https://kelta.example',
      slug: 'acme',
    });
  });

  it('http only on loopback', () => {
    expect(() => readBaseUrl('http://example.com/acme')).toThrow(
      expect.objectContaining({ code: 'INVALID_ARGUMENTS' }),
    );
    for (const ok of [
      'http://localhost:8080/acme',
      'http://app.localhost:8080/acme',
      'http://127.0.0.1/acme',
      'http://[::1]:8080/acme',
    ]) {
      expect(readBaseUrl(ok).slug).toBe('acme');
    }
  });
});
