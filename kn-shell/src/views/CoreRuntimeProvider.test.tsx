// The runtime's locale (kn-dev spec p8/14 R29, C3): the core formats in the manifest principal's
// `locale`, and in the browser's only when it is null.
import { afterEach, describe, expect, it, vi } from 'vitest';
import { renderWithShell } from '../testing/shell.tsx';

const loads = vi.hoisted(() => ({ calls: [] as unknown[][] }));

vi.mock('@kn/ui-core', async (original) => ({
  ...(await original<typeof import('@kn/ui-core')>()),
  // The arguments the provider compiles the core with; the core itself never loads here.
  loadUiCore: (...args: unknown[]) => {
    loads.calls.push(args);
    return new Promise(() => {});
  },
}));

type Locale = { format(spec: string): string };

async function compiledWith(options: { readonly locale?: string | null }) {
  loads.calls.length = 0;
  renderWithShell(<div />, options);
  await vi.waitFor(() => expect(loads.calls).toHaveLength(1));
  const [, , environment, , locale] = loads.calls[0] as [unknown, unknown, { locale: string }, unknown, Locale];
  return { tag: environment.locale, locale };
}

const NUMBER = JSON.stringify({ kind: 'number', value: '1234.5', digits: 1 });

describe('views/CoreRuntimeProvider', () => {
  afterEach(() => {
    vi.restoreAllMocks();
  });

  it("the principal's locale wins over the browser", async () => {
    vi.spyOn(navigator, 'language', 'get').mockReturnValue('en-US');
    const chosen = await compiledWith({ locale: 'de-DE' });
    expect(chosen.tag).toBe('de-DE');
    // The host's Locale draws the same locale's glyphs.
    expect(chosen.locale.format(NUMBER)).toBe('1.234,5');

    // No locale of the user's or the tenant's: the browser's.
    const fallback = await compiledWith({ locale: null });
    expect(fallback.tag).toBe('en-US');
    expect(fallback.locale.format(NUMBER)).toBe('1,234.5');
  });
});
