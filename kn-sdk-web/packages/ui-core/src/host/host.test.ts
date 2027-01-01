import { describe, expect, it, vi } from 'vitest';
import type { AnswerResult, CoreEffect } from '../types.ts';
import { execute, FileTable, geolocationLocate, type Host, uploadAllowed } from './index.ts';

function host(overrides: Partial<Host> = {}): Host {
  return {
    http: vi.fn(() => Promise.resolve<AnswerResult>({ status: 200, headers: {} })),
    navigate: vi.fn(),
    openExternal: vi.fn(),
    toast: vi.fn(),
    confirm: vi.fn(() => Promise.resolve(true)),
    realtimeSend: vi.fn(),
    signedOut: vi.fn(),
    ...overrides,
  };
}

const effect = (value: Record<string, unknown>) => value as unknown as CoreEffect;
const signal = () => new AbortController().signal;

describe('uploadAllowed', () => {
  it('admits an https link with only its own headers', () => {
    expect(uploadAllowed('https://store.example/b/k?X-Amz-Signature=1', { 'Content-Type': 'text/plain' })).toBe(true);
    expect(uploadAllowed('https://store.example/b/k', { 'x-amz-checksum-sha256': 'a', 'If-None-Match': '*' })).toBe(
      true,
    );
  });

  it('refuses http, user info, a bad URL and any other header', () => {
    expect(uploadAllowed('http://store.example/b/k', {})).toBe(false);
    expect(uploadAllowed('https://user:pw@store.example/b/k', {})).toBe(false);
    expect(uploadAllowed('not a url', {})).toBe(false);
    expect(uploadAllowed('https://store.example/b/k', { Authorization: 'Bearer x' })).toBe(false);
    expect(uploadAllowed('https://store.example/b/k', { Cookie: 'a=b' })).toBe(false);
  });
});

describe('execute', () => {
  it('answers a pick with handles and the digest, never bytes', async () => {
    const file = new File(['abc'], 'a.txt', { type: 'text/plain' });
    const files = new FileTable();
    const pending = execute(
      host({ pickFiles: vi.fn(() => Promise.resolve([file, file])) }),
      effect({ kind: 'files.pick', id: 'e1', multiple: false, digest: 'sha256', accept: '.txt' }),
      signal(),
      files,
    );
    expect(await pending?.answer).toEqual({
      files: [
        {
          file: 'f1',
          name: 'a.txt',
          type: 'text/plain',
          size: 3,
          sha256: 'ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad',
        },
      ],
    });
    expect(files.get('f1')).toBe(file);
  });

  it('answers no files on a host with no chooser', async () => {
    const pending = execute(host(), effect({ kind: 'files.pick', id: 'e1' }), signal());
    expect(await pending?.answer).toEqual({ files: [] });
  });

  it('uploads the picked file by handle, and refuses an unknown handle or a bad link', async () => {
    const file = new File(['abc'], 'a.txt');
    const files = new FileTable();
    const handle = files.put(file);
    const upload = vi.fn(() => Promise.resolve<AnswerResult>({ status: 200, headers: { ETag: '"1"' } }));
    const sent = execute(
      host({ upload }),
      effect({ kind: 'upload', id: 'e2', url: 'https://store.example/k', headers: {}, file: handle, timeoutMs: 1 }),
      signal(),
      files,
    );
    expect(await sent?.answer).toEqual({ status: 200, headers: { ETag: '"1"' } });
    expect(upload).toHaveBeenCalledWith('https://store.example/k', {}, file, expect.any(AbortSignal));

    const unknown = execute(
      host({ upload }),
      effect({ kind: 'upload', id: 'e3', url: 'https://store.example/k', headers: {}, file: 'f9', timeoutMs: 1 }),
      signal(),
      files,
    );
    expect(await unknown?.answer).toEqual({ failure: 'network' });
    const credentialed = execute(
      host({ upload }),
      effect({
        kind: 'upload',
        id: 'e4',
        url: 'https://store.example/k',
        headers: { Authorization: 'x' },
        file: handle,
        timeoutMs: 1,
      }),
      signal(),
      files,
    );
    expect(await credentialed?.answer).toEqual({ failure: 'network' });
    expect(upload).toHaveBeenCalledTimes(1);
  });

  it('saves a module route path, and an /api/ path only as a list export or job results', async () => {
    const saveFile = vi.fn(() => Promise.resolve<AnswerResult>({ status: 200, headers: {} }));
    const save = (path: string) =>
      execute(
        host({ saveFile }),
        effect({ kind: 'files.save', id: 'e5', path, name: 'r.csv', maxBytes: 10, timeoutMs: 1 }),
        signal(),
      )?.answer;
    expect(await save('/modules/m/export')).toEqual({ status: 200, headers: {} });
    expect(await save('/api/records')).toEqual({ failure: 'network' });
    expect(await save('/modules/../api/x')).toEqual({ failure: 'network' });
    expect(saveFile).toHaveBeenCalledTimes(1);
    expect(
      await execute(host(), effect({ kind: 'files.save', id: 'e6', path: '/modules/m' }), signal())?.answer,
    ).toEqual({
      failure: 'network',
    });
  });

  it('saves a list export, job results and a report file only with their path, accept and query', async () => {
    const saveFile = vi.fn(() => Promise.resolve<AnswerResult>({ status: 200, headers: {} }));
    const save = (fields: Record<string, unknown>) =>
      execute(
        host({ saveFile }),
        effect({ kind: 'files.save', id: 'e7', name: 'r.csv', maxBytes: 10, timeoutMs: 1, ...fields }),
        signal(),
      )?.answer;
    const query = [
      ['sort', '-name'],
      ['filter[id][in]', 'a,b'],
    ];
    expect(await save({ path: '/api/items/_export', accept: 'text/csv', query })).toEqual({ status: 200, headers: {} });
    expect(await save({ path: '/api/bulk-jobs/j1/results', accept: 'application/json', query: [] })).toEqual({
      status: 200,
      headers: {},
    });
    const report = '/api/report-files/rpf1/content';
    expect(await save({ path: report, accept: 'application/pdf', query: [] })).toEqual({ status: 200, headers: {} });
    expect(saveFile).toHaveBeenCalledTimes(3);
    // No accept, another media type, another /api/ path, a dot segment or a bad query is refused.
    for (const refused of [
      { path: '/api/items/_export', query },
      { path: '/api/items/_export', accept: 'text/html', query },
      { path: '/api/items', accept: 'text/csv', query },
      { path: '/api/items/../_export', accept: 'text/csv', query },
      { path: '/api/items/_export', accept: 'text/csv', query: [['a']] },
      { path: '/api/items/_export', accept: 'application/pdf', query },
      { path: report, accept: 'application/json', query: [] },
      { path: '/api/report-files/rpf1', accept: 'application/pdf', query: [] },
      { path: '/api/report-files/a/b/content', accept: 'application/pdf', query: [] },
    ]) {
      expect(await save(refused)).toEqual({ failure: 'network' });
    }
    expect(saveFile).toHaveBeenCalledTimes(3);
  });

  it('hands focus, the theme and inert actions to the host, and answers none of them', () => {
    const focus = vi.fn();
    const applyTheme = vi.fn();
    const inert = vi.fn();
    const web = host({ focus, applyTheme, inert });
    expect(execute(web, effect({ kind: 'focus', node: 'n1', field: 'name' }), signal())).toBeNull();
    expect(execute(web, effect({ kind: 'theme.apply', resolved: { mode: 'dark' } }), signal())).toBeNull();
    expect(execute(web, effect({ kind: 'inert', session: 's1', action: 'navigate' }), signal())).toBeNull();
    expect(focus).toHaveBeenCalledWith('n1', 'name');
    expect(applyTheme).toHaveBeenCalledWith({ mode: 'dark' });
    expect(inert).toHaveBeenCalledWith('s1', 'navigate');
    expect(execute(host(), effect({ kind: 'focus', node: 'n1' }), signal())).toBeNull();
  });
});

describe('location.locate (kn-dev spec p2/45 R2)', () => {
  const locate = () => effect({ kind: 'location.locate', id: 'e9', accuracy: 'fine', timeoutMs: 10_000 });

  it('answers the host position as the device value', async () => {
    const position = { latitude: 52.1, longitude: 5.1, accuracyMeters: 12 };
    const located = vi.fn(() => Promise.resolve(position));
    const pending = execute(host({ locate: located }), locate(), signal());
    expect(await pending?.answer).toEqual({ value: position });
    expect(located).toHaveBeenCalledWith({ accuracy: 'fine', timeoutMs: 10_000 }, expect.anything());
  });

  it('a host with no locate, or one that throws, answers unavailable', async () => {
    expect(await execute(host(), locate(), signal())?.answer).toEqual({ value: { refused: 'unavailable' } });
    const broken = host({ locate: () => Promise.reject(new Error('x')) });
    expect(await execute(broken, locate(), signal())?.answer).toEqual({ value: { refused: 'unavailable' } });
  });

  it('geolocationLocate maps the browser answer, its refusals and its timeout', async () => {
    const coords = { latitude: 1, longitude: 2, accuracy: 30 };
    const ask = (geolocation: unknown) =>
      geolocationLocate(geolocation as Geolocation)({ accuracy: 'fine', timeoutMs: 50 }, signal());
    const ok = { getCurrentPosition: (yes: PositionCallback) => yes({ coords } as GeolocationPosition) };
    expect(await ask(ok)).toEqual({ latitude: 1, longitude: 2, accuracyMeters: 30 });
    const refused = (code: number) => ({
      getCurrentPosition: (_: PositionCallback, no: PositionErrorCallback) => no({ code } as GeolocationPositionError),
    });
    expect(await ask(refused(1))).toEqual({ refused: 'denied' });
    expect(await ask(refused(2))).toEqual({ refused: 'unavailable' });
    expect(await ask(refused(3))).toEqual({ refused: 'timeout' });
    expect(await ask({ getCurrentPosition: () => {} })).toEqual({ refused: 'timeout' });
  });
});

describe('routeQuery history (kn-dev spec p8/28 R13)', () => {
  const run = (fields: Record<string, unknown>) => {
    const routeQuery = vi.fn();
    execute(host({ routeQuery }), effect({ kind: 'routeQuery', session: 's1', ...fields }), signal());
    return routeQuery;
  };

  it('hands a list write to the host with no history (replace)', () => {
    expect(run({ query: { sort: 'name' } })).toHaveBeenCalledWith('s1', { sort: 'name' });
  });

  it('hands a drawer open as a push, with only its two parameters', () => {
    expect(run({ query: { panel: 'side', panelValue: 'r1' }, history: 'push' })).toHaveBeenCalledWith(
      's1',
      { panel: 'side', panelValue: 'r1' },
      'push',
    );
  });

  it('hands a drawer close as a pop', () => {
    expect(run({ query: {}, history: 'pop' })).toHaveBeenCalledWith('s1', {}, 'pop');
  });

  it('hands a drawer replacing another as a replace', () => {
    expect(run({ query: { panel: 'other' }, history: 'replace' })).toHaveBeenCalledWith(
      's1',
      { panel: 'other' },
      'replace',
    );
  });

  it('does nothing on a host with no address', () => {
    expect(() =>
      execute(host(), effect({ kind: 'routeQuery', session: 's1', query: {}, history: 'pop' }), signal()),
    ).not.toThrow();
  });
});

describe('report.build (kn-dev spec p11/07 R12)', () => {
  const built = effect({ kind: 'report.build', definition: { schemaVersion: 1 }, leftOut: ['The search'] });

  it('hands the report and what it lacks to the host', () => {
    const buildReport = vi.fn();
    expect(execute(host({ buildReport }), built, signal())).toBeNull();
    expect(buildReport).toHaveBeenCalledWith({ schemaVersion: 1 }, ['The search']);
  });

  it('does nothing on a host with no builder', () => {
    expect(() => execute(host(), built, signal())).not.toThrow();
  });
});
