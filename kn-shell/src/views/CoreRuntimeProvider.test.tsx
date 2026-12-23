// The runtime's locale (kn-dev spec p8/14 R29, C3): the core formats in the manifest principal's
// `locale`, and in the browser's only when it is null. The catalog joins the setup contracts' lazy
// chunk, and a core that cannot load is the route's error page, never a skeleton for good.
import { screen } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { renderShell, renderWithShell } from '../testing/shell.tsx';
import setupContracts from './setup-compiled.json' with { type: 'json' };

const loads = vi.hoisted(() => ({ calls: [] as unknown[][], failure: null as Error | null }));

vi.mock('@kn/ui-core', async (original) => ({
  ...(await original<typeof import('@kn/ui-core')>()),
  // The arguments the provider compiles the core with; the core itself never loads here.
  loadUiCore: (...args: unknown[]) => {
    loads.calls.push(args);
    return loads.failure === null ? new Promise(() => {}) : Promise.reject(loads.failure);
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
    loads.failure = null;
  });

  it('compiles the core with the setup contracts from their own chunk', async () => {
    loads.calls.length = 0;
    renderWithShell(<div />);
    await vi.waitFor(() => expect(loads.calls).toHaveLength(1));
    const catalog = loads.calls[0]?.[0] as readonly { key: string }[];
    const keys = new Set(catalog.map((entry) => entry.key));
    expect(setupContracts.length).toBeGreaterThan(0);
    for (const contract of setupContracts) expect(keys).toContain(contract.key);
  });

  it('a core that cannot load shows the error page', async () => {
    loads.failure = new Error('the core did not load');
    vi.spyOn(console, 'error').mockImplementation(() => undefined);
    renderShell('/app');
    expect(await screen.findByText('This page could not be shown')).toBeInTheDocument();
    expect(screen.getByText('the core did not load')).toBeInTheDocument();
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

  it('passes a random seed', async () => {
    const seeds: string[] = [];
    for (let mount = 0; mount < 2; mount += 1) {
      loads.calls.length = 0;
      renderWithShell(<div />);
      await vi.waitFor(() => expect(loads.calls).toHaveLength(1));
      seeds.push(((loads.calls[0] ?? [])[2] as { seed: string }).seed);
    }
    expect(seeds[0]).toMatch(/^[0-9a-f]{32}$/);
    expect(seeds[1]).not.toBe(seeds[0]);
  });
});
