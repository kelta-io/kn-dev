import { describe, expect, it } from 'vitest';

import { BASE, FakePlatform, fakeRuntime, jsonApi } from '../testing/fakes.ts';
import { browserLogin, cli } from '../testing/seed.ts';
import { checkApiPath, checkHeader } from './api.ts';

async function signedIn() {
  const platform = new FakePlatform();
  const rt = fakeRuntime({ handler: platform.handler, env: { KN_CREDENTIAL_STORE: 'file' } });
  expect(await browserLogin(rt)).toBe(0);
  rt.captured.out = '';
  rt.captured.err = '';
  return { platform, rt };
}

describe('kelta api (spec p5/19 C18)', () => {
  it('path refusals', async () => {
    for (const bad of [
      'https://example.com/api/me',
      'HTTP://example.com/api/me',
      '//example.com/api/me',
      '/api/../api/me',
      '/api/./me',
      '/api//me',
      '/api/%2e%2e/me',
      '/api/a%2Fb',
      '/api/a%5cb',
      '/api/a\\b',
      '/api/me#frag',
      'api/me',
      '/ws/realtime',
      '/app/home',
      '/apix/me',
      '/api/me\nx',
      '/api/me x',
    ]) {
      expect(() => checkApiPath(bad), bad).toThrow(expect.objectContaining({ code: 'INVALID_ARGUMENTS' }));
    }
    expect(checkApiPath('/api/collections/a/records?page[size]=5&sort=-x')).toEqual({
      path: '/api/collections/a/records',
      query: 'page[size]=5&sort=-x',
    });
    const { rt } = await signedIn();
    const before = rt.requests.length;
    expect(await cli(rt, ['api', 'GET', '//evil.example/api/me', '--output', 'json'])).toBe(2);
    expect(rt.requests.length).toBe(before);
  });

  it('refused headers', () => {
    for (const bad of [
      'Authorization: Bearer x',
      'authorization:x',
      'Cookie: a=b',
      'Host: evil',
      'Kn-Assertion: x',
      'Content-Length: 1',
      'Transfer-Encoding: chunked',
      'X-A: b\r\nX-B: c',
      'X-A: b\nX-B: c',
      'NoColon',
      'Bad Name: x',
    ]) {
      expect(() => checkHeader(bad), JSON.stringify(bad)).toThrow(
        expect.objectContaining({ code: 'INVALID_ARGUMENTS' }),
      );
    }
    expect(checkHeader('If-Match: "abc"')).toEqual(['If-Match', '"abc"']);
  });

  it('no redirect is followed', async () => {
    const { platform, rt } = await signedIn();
    platform.extra = (request) =>
      request.url.endsWith('/api/moved')
        ? new Response(null, { status: 302, headers: { Location: 'https://evil.example/' } })
        : new Response(null, { status: 599 });
    expect(await cli(rt, ['api', 'GET', '/api/moved', '--output', 'json'])).toBe(1);
    expect(rt.captured.err).toContain('REDIRECT_REFUSED');
    expect(rt.requests.every((r) => r.redirect === 'manual')).toBe(true);
    expect(rt.requests.some((r) => r.url.startsWith('https://evil.example'))).toBe(false);
  });

  it('default content type', async () => {
    const { platform, rt } = await signedIn();
    platform.extra = (request) =>
      request.url.endsWith('/api/things') ? jsonApi({ data: { id: '1' } }, 201) : new Response(null, { status: 599 });
    expect(await cli(rt, ['api', 'POST', '/api/things', '--data', '{"data":{}}', '--yes'])).toBe(0);
    const sent = rt.requests.find((r) => r.url.endsWith('/api/things'));
    expect(sent?.headers['content-type']).toBe('application/vnd.api+json');
    expect(sent?.body).toBe('{"data":{}}');
    expect(rt.captured.out).toBe('{"data":{"id":"1"}}\n');
    expect(
      await cli(rt, [
        'api',
        'POST',
        '/api/things',
        '--data',
        '{}',
        '--header',
        'Content-Type: application/json',
        '--yes',
      ]),
    ).toBe(0);
    expect(rt.requests.filter((r) => r.url.endsWith('/api/things'))[1]?.headers['content-type']).toBe(
      'application/json',
    );
    expect(await cli(rt, ['api', 'POST', '/api/things', '--data', 'not json', '--yes', '--output', 'json'])).toBe(2);
  });

  it('asks on a terminal', async () => {
    const { platform, rt } = await signedIn();
    platform.extra = (request) =>
      request.url.endsWith('/api/things') ? jsonApi({ data: null }) : new Response(null, { status: 599 });
    rt.tty.stdin = true;
    rt.tty.stderr = true;
    rt.confirmAnswer = false;
    expect(await cli(rt, ['api', 'DELETE', '/api/things', '--output', 'json'])).toBe(2);
    expect(rt.requests.some((r) => r.url.endsWith('/api/things'))).toBe(false);
    rt.confirmAnswer = true;
    expect(await cli(rt, ['api', 'DELETE', '/api/things'])).toBe(0);
    expect(rt.requests.some((r) => r.method === 'DELETE' && r.url.endsWith('/api/things'))).toBe(true);
  });

  it('--yes skips', async () => {
    const { platform, rt } = await signedIn();
    platform.extra = (request) =>
      request.url.endsWith('/api/things') ? jsonApi({ data: null }) : new Response(null, { status: 599 });
    expect(await cli(rt, ['api', 'PATCH', '/api/things', '--data', '{}', '--yes'])).toBe(0);
  });

  it('refuses with no terminal', async () => {
    const { rt } = await signedIn();
    const before = rt.requests.length;
    expect(await cli(rt, ['api', 'POST', '/api/me/tokens', '--data', '{}', '--output', 'json'])).toBe(2);
    expect(rt.captured.err).toContain('CONFIRMATION_REQUIRED');
    expect(rt.requests.length).toBe(before);
  });

  it('answers verbatim and maps statuses', async () => {
    const { platform, rt } = await signedIn();
    const body = '{"data":{"type":"x","id":"1"},  "meta":{"spacing":"kept"}}';
    platform.extra = (request) => {
      const url = new URL(request.url);
      if (url.pathname.endsWith('/api/verbatim'))
        return new Response(body, { headers: { 'Content-Type': 'application/vnd.api+json' } });
      const status = /\/api\/status\/(\d+)$/.exec(url.pathname)?.[1];
      if (status !== undefined) return jsonApi({ errors: [{ status, code: `E${status}` }] }, Number(status));
      return new Response(null, { status: 599 });
    };
    expect(await cli(rt, ['api', 'GET', '/api/verbatim'])).toBe(0);
    expect(rt.captured.out).toBe(`${body}\n`);
    for (const [status, exit] of [
      [401, 3],
      [403, 1],
      [404, 4],
      [409, 5],
      [422, 1],
      [429, 5],
      [500, 1],
    ] as const) {
      rt.captured.err = '';
      expect(await cli(rt, ['api', 'GET', `/api/status/${status}`, '--output', 'json']), String(status)).toBe(exit);
      expect(JSON.parse(rt.captured.err.trim()).errors[0]).toEqual({ status: String(status), code: `E${status}` });
    }
  });
});

void BASE;
