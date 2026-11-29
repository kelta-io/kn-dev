import { describe, expect, it, vi } from 'vitest';
import { type CoreHandle, createDriver } from './driver.ts';
import type { Host } from './host/index.ts';
import type { AnswerResult, CoreOutput, HttpEffect } from './types.ts';

/** A core that answers each input from a script and records what it was sent, as JSON text. */
function scripted(outputs: CoreOutput[]): CoreHandle & { inputs: string[] } {
  const inputs: string[] = [];
  return {
    inputs,
    handle(input: string) {
      inputs.push(input);
      return JSON.stringify(outputs.shift() ?? { patches: [], effects: [] });
    },
  };
}

function host(overrides: Partial<Host> = {}): Host {
  return {
    http: vi.fn(() => new Promise<AnswerResult>(() => {})),
    navigate: vi.fn(),
    openExternal: vi.fn(),
    toast: vi.fn(),
    confirm: vi.fn(() => Promise.resolve(true)),
    realtimeSend: vi.fn(),
    signedOut: vi.fn(),
    ...overrides,
  };
}

const http: HttpEffect = {
  kind: 'http',
  id: 'e1',
  method: 'GET',
  path: '/api/items',
  query: [],
  headers: {},
  timeoutMs: 30000,
};

describe('createDriver', () => {
  it('aborts on cancel', () => {
    let signal: AbortSignal | undefined;
    const core = scripted([
      { patches: [], effects: [http] },
      { patches: [], effects: [{ kind: 'cancel', id: 'e1' }] },
    ]);
    const driver = createDriver({
      core,
      host: host({
        http: (_effect, given) => {
          signal = given;
          return new Promise(() => {});
        },
      }),
      onPatch: () => {},
      now: () => '2026-11-28T00:00:00Z',
    });
    driver.send({ kind: 'open', target: { view: 'a.b' } });
    expect(signal?.aborted).toBe(false);
    driver.send({ kind: 'event', session: 's1', generation: '1', node: 'n', name: 'click' });
    expect(signal?.aborted).toBe(true);
  });

  it('timer effects use setTimeout', () => {
    const scheduled: [() => void, number][] = [];
    const core = scripted([{ patches: [], effects: [{ kind: 'timer', id: 'e2', afterMs: 5000 }] }]);
    const driver = createDriver({
      core,
      host: host(),
      onPatch: () => {},
      now: () => '2026-11-28T00:00:00Z',
      setTimeout: (run, ms) => scheduled.push([run, ms]),
      clearTimeout: () => {},
    });
    driver.send({ kind: 'open', target: { view: 'a.b' } });
    expect(scheduled.map(([, ms]) => ms)).toEqual([5000]);
    scheduled[0]?.[0]();
    expect(JSON.parse(core.inputs[1] ?? 'null')).toEqual({ kind: 'answer', id: 'e2', result: { fired: true } });
  });

  it('answers cross as JSON', async () => {
    const core = scripted([{ patches: [{ session: 's1', generation: '1', ops: [] }], effects: [http] }]);
    const patches: unknown[] = [];
    const driver = createDriver({
      core,
      host: host({ http: () => Promise.resolve({ status: 200, headers: {}, body: { data: [] } }) }),
      onPatch: (patch) => patches.push(patch),
      now: () => '2026-11-28T00:00:00Z',
    });
    driver.send({ kind: 'open', target: { view: 'a.b' } });
    expect(patches).toEqual([{ session: 's1', generation: '1', ops: [] }]);
    await Promise.resolve();
    await Promise.resolve();
    expect(core.inputs.every((input) => typeof input === 'string')).toBe(true);
    expect(JSON.parse(core.inputs[1] ?? 'null')).toEqual({
      kind: 'answer',
      id: 'e1',
      result: { status: 200, headers: {}, body: { data: [] } },
    });
  });

  it('never sends a request outside the workspace or opens a refused URL', async () => {
    const h = host();
    const core = scripted([
      {
        patches: [],
        effects: [
          { ...http, path: 'https://evil.example/api/x' },
          { kind: 'openExternal', url: 'javascript:alert(1)', newTab: true, replace: false },
        ],
      },
    ]);
    const driver = createDriver({ core, host: h, onPatch: () => {}, now: () => '2026-11-28T00:00:00Z' });
    driver.send({ kind: 'open', target: { view: 'a.b' } });
    await Promise.resolve();
    expect(h.http).not.toHaveBeenCalled();
    expect(h.openExternal).not.toHaveBeenCalled();
    expect(JSON.parse(core.inputs[1] ?? 'null')).toEqual({ kind: 'answer', id: 'e1', result: { failure: 'network' } });
  });
});
