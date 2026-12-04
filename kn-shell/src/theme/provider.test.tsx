import { THEME_MODE_KEY, tokenVar } from '@kn/ui';
import { act, screen, waitFor } from '@testing-library/react';
import { afterEach, describe, expect, it } from 'vitest';
import { renderWithShell } from '../testing/shell.tsx';
import { THEME } from '../testing/theme.ts';
import { useTheme } from './provider.tsx';

const root = document.documentElement;
const primary = (): string => root.style.getPropertyValue(tokenVar('primary'));

afterEach(() => {
  delete root.dataset.theme;
});

/** A `prefers-color-scheme` the test flips. */
function media(initial: boolean) {
  let matches = initial;
  const listeners = new Set<() => void>();
  const list = (query: string): MediaQueryList =>
    ({
      get matches() {
        return matches;
      },
      media: query,
      addEventListener: (_: string, listener: () => void) => listeners.add(listener),
      removeEventListener: (_: string, listener: () => void) => listeners.delete(listener),
    }) as unknown as MediaQueryList;
  const flip = (next: boolean): void => {
    matches = next;
    for (const listener of listeners) {
      listener();
    }
  };
  return { list, flip, listeners };
}

function Probe() {
  const look = useTheme();
  return (
    <div>
      <p data-testid="look">{`${look.mode} ${look.resolved} ${look.density}`}</p>
      <button type="button" onClick={() => look.chooseMode('dark')}>
        dark
      </button>
      <button type="button" onClick={() => look.chooseDensity('comfortable')}>
        comfortable
      </button>
    </div>
  );
}

describe('theme/provider', () => {
  it('applies the theme in its default mode with the theme density, and keeps it for first paint', async () => {
    const view = renderWithShell(<Probe />, { theme: { ...THEME, defaultMode: 'dark', density: 'normal' } });
    expect(await screen.findByTestId('look')).toHaveTextContent('dark dark normal');
    expect(primary()).toBe('#abcdef');
    expect(root.dataset.theme).toBe('dark');
    expect(root.dataset.density).toBe('normal');
    const styles = Array.from(document.querySelectorAll('style'));
    expect(styles.filter((node) => node.textContent?.includes('#abcdef'))).toEqual([]);
    // The server value rewrote the warm cache, and the theme is kept for the next page.
    expect(view.storage.getItem(THEME_MODE_KEY)).toBe('dark');
    expect(view.storage.getItem('kelta_theme:acme-co')).not.toBeNull();
    view.unmount();
    expect(primary()).toBe('');
    expect(root.dataset.density).toBeUndefined();
  });

  it('the user values win over the theme; no theme is the built-in tokens, normal', async () => {
    renderWithShell(<Probe />, {
      theme: { ...THEME, defaultMode: 'dark', density: 'normal' },
      settings: { 'ui.theme.mode': 'light', 'ui.density': 'comfortable' },
    });
    expect(await screen.findByTestId('look')).toHaveTextContent('light light comfortable');
    expect(primary()).toBe('#123456');
  });

  it('no theme: built-in tokens and normal; the stored theme is removed', async () => {
    // Kn-dev spec ops/ui-ledger R20: the built-in density is normal.
    const view = renderWithShell(<Probe />, {});
    view.storage.setItem('kelta_theme:acme-co', '{}');
    expect(await screen.findByTestId('look')).toHaveTextContent('system light normal');
    expect(primary()).toBe('');
    expect(root.dataset.theme).toBeUndefined();
    expect(root.dataset.density).toBe('normal');
  });

  it('a cached mode with no server value is not pushed up, and loses to the theme default', async () => {
    const view = renderWithShell(<Probe />, { theme: { ...THEME, defaultMode: 'light' } });
    expect(await screen.findByTestId('look')).toHaveTextContent('light light compact');
    expect(view.requests.filter((request) => request.method !== 'GET')).toEqual([]);
  });

  it('system follows prefers-color-scheme as it changes (R1)', async () => {
    const scheme = media(false);
    renderWithShell(<Probe />, { theme: THEME, matchMedia: scheme.list });
    expect(await screen.findByTestId('look')).toHaveTextContent('system light compact');
    expect(primary()).toBe('#123456');
    act(() => scheme.flip(true));
    expect(screen.getByTestId('look')).toHaveTextContent('system dark compact');
    expect(primary()).toBe('#abcdef');
    expect(root.dataset.theme).toBeUndefined();
  });

  it('a choice applies at once and is written as the caller’s own value (R2, C6)', async () => {
    const view = renderWithShell(<Probe />, { theme: THEME, ownValues: { 'ui.theme.mode': 'light' } });
    await view.user.click(await screen.findByRole('button', { name: 'dark' }));
    expect(screen.getByTestId('look')).toHaveTextContent('dark dark compact');
    expect(root.dataset.theme).toBe('dark');
    expect(primary()).toBe('#abcdef');
    await view.user.click(screen.getByRole('button', { name: 'comfortable' }));
    expect(root.dataset.density).toBe('comfortable');
    // The stored mode is replaced after the conflict; density is created.
    await waitFor(() => expect(view.ownValues.get('ui.theme.mode')?.value).toBe('dark'));
    await waitFor(() => expect(view.ownValues.get('ui.density')?.value).toBe('comfortable'));
  });

  it('a failed write reaches no one; the choice stays (R6)', async () => {
    const view = renderWithShell(<Probe />, {
      api: { 'POST /api/me/setting-values': () => new Response(null, { status: 503 }) },
    });
    await view.user.click(await screen.findByRole('button', { name: 'dark' }));
    await waitFor(() => expect(view.requests.some((request) => request.method === 'POST')).toBe(true));
    expect(screen.getByTestId('look')).toHaveTextContent('dark dark normal');
    expect(screen.queryByRole('alert')).toBeNull();
  });

  it('useTheme outside a provider is a defect', () => {
    expect(() => useTheme()).toThrow();
  });
});
