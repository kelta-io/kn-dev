import { describe, expect, it, vi } from 'vitest';
import type { AnswerResult, CoreEffect } from '../types.ts';
import { execute, FileTable, type Host } from './index.ts';
import { drawInk, type InkContext, type InkRequest, inkAllowed, inkPixels } from './ink.ts';

const STROKES: InkRequest = {
  strokes: [
    [
      [0.1, 0.5],
      [0.9, 0.5],
    ],
    [[0.5, 0.2]],
  ],
  width: 600,
  height: 200,
  scale: 2,
  background: '#ffffff',
};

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

function recorder(): InkContext & { readonly calls: unknown[][] } {
  const calls: unknown[][] = [];
  const record =
    (name: string) =>
    (...args: unknown[]) => {
      calls.push([name, ...args]);
    };
  return {
    calls,
    fillStyle: '',
    strokeStyle: '',
    lineWidth: 1,
    lineCap: 'butt',
    lineJoin: 'miter',
    font: '',
    textAlign: 'start',
    textBaseline: 'alphabetic',
    fillRect: record('fillRect'),
    beginPath: record('beginPath'),
    moveTo: record('moveTo'),
    lineTo: record('lineTo'),
    arc: record('arc'),
    fill: record('fill'),
    stroke: record('stroke'),
    fillText: record('fillText'),
    measureText: (text: string) => ({ width: text.length * 10 }) as TextMetrics,
  } as InkContext & { readonly calls: unknown[][] };
}

describe('the Ink port', () => {
  it('renders at the scale, at most 1200 × 400 pixels', () => {
    expect(inkPixels(STROKES)).toEqual({ width: 1200, height: 400 });
    expect(inkPixels({ ...STROKES, width: 900, height: 300, scale: 4 / 3 })).toEqual({ width: 1200, height: 400 });
    expect(inkPixels({ ...STROKES, scale: 3 })).toBeNull();
    expect(inkPixels({ ...STROKES, width: 0 })).toBeNull();
  });

  it('takes strokes or text, in bounds, and nothing else', () => {
    expect(inkAllowed(STROKES)).toBe(true);
    expect(inkAllowed({ width: 600, height: 200, scale: 2, background: '#ffffff', text: 'Alex Example' })).toBe(true);
    expect(inkAllowed({ ...STROKES, text: 'both' })).toBe(false);
    expect(inkAllowed({ width: 600, height: 200, scale: 2, background: '#ffffff' })).toBe(false);
    expect(inkAllowed({ ...STROKES, strokes: [[[1.5, 0]]] })).toBe(false);
    expect(inkAllowed({ ...STROKES, strokes: [[]] })).toBe(false);
    expect(inkAllowed({ ...STROKES, background: 'red' })).toBe(false);
    expect(inkAllowed({ width: 600, height: 200, scale: 2, background: '#ffffff', text: 'a'.repeat(101) })).toBe(false);
  });

  it('draws the background, then each stroke in pixels, and a dot as a disc', () => {
    const context = recorder();
    drawInk(context, STROKES, { width: 1200, height: 400 });
    expect(context.calls[0]).toEqual(['fillRect', 0, 0, 1200, 400]);
    expect(context.calls).toContainEqual(['moveTo', 120, 200]);
    expect(context.calls).toContainEqual(['lineTo', 1080, 200]);
    expect(context.calls.some((call) => call[0] === 'arc' && call[1] === 600 && call[2] === 80)).toBe(true);
    expect(context.lineWidth).toBe(4);
  });

  it('draws typed text centred, shrunk to fit the width', () => {
    const context = recorder();
    drawInk(
      context,
      { width: 300, height: 100, scale: 2, background: '#ffffff', text: 'x'.repeat(100) },
      {
        width: 600,
        height: 200,
      },
    );
    expect(context.calls).toContainEqual(['fillText', 'x'.repeat(100), 300, 100]);
    expect(context.textAlign).toBe('center');
    expect(context.font).toMatch(/system-ui/);
  });

  it('answers a handle with the size and digest of the PNG, never its bytes', async () => {
    const png = new Blob([new Uint8Array([137, 80, 78, 71])], { type: 'image/png' });
    const renderInk = vi.fn(() => Promise.resolve(png));
    const files = new FileTable();
    const pending = execute(
      host({ renderInk }),
      { kind: 'ink.render', id: 'e7', ...STROKES } as unknown as CoreEffect,
      new AbortController().signal,
      files,
    );
    const answer = (await pending?.answer) as { files: { file: string; sha256: string; size: number; type: string }[] };
    expect(pending?.id).toBe('e7');
    expect(answer.files).toHaveLength(1);
    expect(answer.files[0]).toMatchObject({ file: 'f1', name: 'signature.png', type: 'image/png', size: 4 });
    expect(answer.files[0]?.sha256).toMatch(/^[0-9a-f]{64}$/);
    expect(files.get('f1')?.type).toBe('image/png');
  });

  it('answers no files for a request out of bounds or a failed render', async () => {
    const renderInk = vi.fn(() => Promise.reject(new Error('no canvas')));
    const run = (request: Record<string, unknown>) =>
      execute(
        host({ renderInk }),
        { kind: 'ink.render', id: 'e1', ...request } as unknown as CoreEffect,
        new AbortController().signal,
      )?.answer;
    expect(await run({ ...STROKES, scale: 5 })).toEqual({ files: [] });
    expect(renderInk).not.toHaveBeenCalled();
    expect(await run({ ...STROKES })).toEqual({ files: [] });
  });
});
