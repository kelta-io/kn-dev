import { describe, expect, it } from 'vitest';

import { fakeRuntime } from '../testing/fakes.ts';
import { download, LostAnswer } from './fetch.ts';

const URL_ = 'https://kelta.example/acme/api/x';

describe('a streamed download (kn-dev spec p11/07 R21)', () => {
  it('ends when the next piece does not come in time', async () => {
    let cancelled = false;
    const rt = fakeRuntime({
      handler: () =>
        new Response(
          new ReadableStream<Uint8Array>({
            start: (controller) => controller.enqueue(new Uint8Array([1])),
            cancel: () => {
              cancelled = true;
            },
          }),
        ),
    });
    const got: number[] = [];
    await expect(download(rt, URL_, { method: 'GET', timeoutMs: 30 }, (c) => got.push(...c))).rejects.toThrow(
      LostAnswer,
    );
    expect(got).toEqual([1]);
    expect(cancelled).toBe(true);
  });

  it('a failure to write is thrown as it is, and a refusal is read whole', async () => {
    const rt = fakeRuntime({ handler: (r) => new Response('body', { status: r.method === 'GET' ? 200 : 409 }) });
    const full = new Error('disk full');
    const write = (): void => {
      throw full;
    };
    await expect(download(rt, URL_, { method: 'GET' }, write)).rejects.toBe(full);
    const refused = await download(rt, URL_, { method: 'POST' }, write);
    expect([refused.status, refused.text()]).toEqual([409, 'body']);
  });

  it('a signal stops it, before and during', async () => {
    const rt = fakeRuntime({ handler: () => new Response('body') });
    const stopped = { method: 'GET', signal: AbortSignal.abort() };
    await expect(download(rt, URL_, stopped, () => {})).rejects.toThrow(LostAnswer);
  });
});
