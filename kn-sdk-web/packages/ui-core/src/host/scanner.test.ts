import { afterEach, describe, expect, it, vi } from 'vitest';
import type { AnswerResult, CoreEffect } from '../types.ts';
import { execute, type Host } from './index.ts';
import { scannerAvailable, webScan } from './scanner.ts';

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

const request = { formats: ['qr', 'ean-13'], prompt: 'Scan Serial', cancelLabel: 'Cancel', viewfinderText: 'Camera' };
const scanEffect = { kind: 'scanner.scan', id: 'e1', ...request } as unknown as CoreEffect;

/** A camera whose stream records that it stopped, and a detector that reads `codes` once played. */
function fakeCamera(codes: { format: string; rawValue: string }[]) {
  const stop = vi.fn();
  const stream = { getTracks: () => [{ stop }] } as unknown as MediaStream;
  const getUserMedia = vi.fn(() => Promise.resolve(stream));
  vi.stubGlobal('navigator', { ...navigator, mediaDevices: { getUserMedia } });
  const formats: string[][] = [];
  vi.stubGlobal(
    'BarcodeDetector',
    class {
      constructor(options: { formats: string[] }) {
        formats.push(options.formats);
      }
      detect() {
        return Promise.resolve(codes);
      }
    },
  );
  Object.defineProperty(HTMLMediaElement.prototype, 'readyState', { configurable: true, get: () => 4 });
  vi.spyOn(HTMLMediaElement.prototype, 'play').mockResolvedValue();
  return { stop, getUserMedia, formats };
}

afterEach(() => {
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
  document.body.innerHTML = '';
});

describe('the scanner port (p2/45 R1)', () => {
  it('answers a scan with the host’s result, and a cancel without a scanner', async () => {
    const scan = vi.fn(() => Promise.resolve({ format: 'qr', text: 'A-1' }));
    expect(await execute(host({ scan }), scanEffect, new AbortController().signal)?.answer).toEqual({
      value: { format: 'qr', text: 'A-1' },
    });
    expect(scan).toHaveBeenCalledWith(request, expect.any(AbortSignal));
    expect(await execute(host(), scanEffect, new AbortController().signal)?.answer).toEqual({ value: null });
    const failing = vi.fn(() => Promise.reject(new Error('camera')));
    expect(await execute(host({ scan: failing }), scanEffect, new AbortController().signal)?.answer).toEqual({
      value: null,
    });
  });

  it('is available only where BarcodeDetector and getUserMedia both exist', () => {
    expect(scannerAvailable()).toBe(false);
    fakeCamera([]);
    expect(scannerAvailable()).toBe(true);
  });

  it('reads a code in a dialog with a text alternative, then stops the camera', async () => {
    const camera = fakeCamera([{ format: 'ean_13', rawValue: '4006381333931' }]);
    const result = webScan(request, new AbortController().signal);
    await vi.waitFor(() => expect(document.querySelector('[role="dialog"]')).not.toBeNull());
    const dialog = document.querySelector('[role="dialog"]') as HTMLElement;
    expect(dialog.getAttribute('aria-modal')).toBe('true');
    expect(dialog.textContent).toContain('Camera');
    expect(dialog.querySelector('video')?.getAttribute('aria-hidden')).toBe('true');
    expect(document.activeElement?.textContent).toBe('Cancel');
    expect(await result).toEqual({ format: 'ean-13', text: '4006381333931' });
    expect(camera.formats).toEqual([['qr_code', 'ean_13']]);
    expect(camera.stop).toHaveBeenCalled();
    expect(document.querySelector('[role="dialog"]')).toBeNull();
  });

  it('cancels on Cancel, Escape or an abort, and writes nothing', async () => {
    const camera = fakeCamera([]);
    const byButton = webScan(request, new AbortController().signal);
    await vi.waitFor(() => expect(document.querySelector('[role="dialog"] button')).not.toBeNull());
    (document.querySelector('[role="dialog"] button') as HTMLButtonElement).click();
    expect(await byButton).toBeNull();

    const byEscape = webScan(request, new AbortController().signal);
    await vi.waitFor(() => expect(document.querySelector('[role="dialog"]')).not.toBeNull());
    document
      .querySelector('[role="dialog"]')
      ?.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', bubbles: true }));
    expect(await byEscape).toBeNull();

    const abort = new AbortController();
    const byAbort = webScan(request, abort.signal);
    await vi.waitFor(() => expect(document.querySelector('[role="dialog"]')).not.toBeNull());
    abort.abort();
    expect(await byAbort).toBeNull();
    expect(camera.stop).toHaveBeenCalledTimes(3);
    expect(document.querySelector('[role="dialog"]')).toBeNull();
  });

  it('answers a cancel when the camera is refused', async () => {
    const camera = fakeCamera([]);
    camera.getUserMedia.mockImplementation(() => Promise.reject(new Error('NotAllowedError')));
    expect(await webScan(request, new AbortController().signal)).toBeNull();
    expect(document.querySelector('[role="dialog"]')).toBeNull();
  });
});
