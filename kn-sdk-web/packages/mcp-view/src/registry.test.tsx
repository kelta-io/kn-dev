/** The view app's registry (kn-dev spec p8/08 R9): `@kn/blocks`' table for the kept keys only. */
import { createViewRegistry as blocksRegistry } from '@kn/blocks/view-runtime';
import { render, screen, waitFor } from '@testing-library/react';
import { afterEach, describe, expect, it } from 'vitest';
import { coreCatalog } from './catalog.ts';
import { EXCLUDED_KEYS } from './excluded.ts';
import { Icon } from './icon.tsx';
import { installIconSheet, resetIconSheet } from './icon-sheet.ts';
import { encodeSheet } from './icon-sheet-encode.ts';
import { createViewRegistry, NODES, PRIMITIVES, VIEW_COMPONENT_KEYS } from './registry.tsx';

describe('the view app registry', () => {
  it('has one entry per kept key and none of the excluded ones', () => {
    const registry = createViewRegistry();
    const kept = coreCatalog().map((entry) => entry.key);
    expect([...registry.keys()]).toEqual(kept);
    expect(VIEW_COMPONENT_KEYS).toEqual(kept);
    for (const key of EXCLUDED_KEYS) expect(registry.has(key), key).toBe(false);
    expect(Object.keys(NODES).filter((key) => Object.hasOwn(PRIMITIVES, key))).toEqual([]);
  });

  it("draws each kept key as @kn/blocks' own registry does", () => {
    const own = createViewRegistry();
    const theirs = blocksRegistry();
    for (const [key, entry] of own) {
      const blocks = theirs.get(key);
      expect(blocks, key).toBeDefined();
      // `@kn/blocks` loads a report's two lazily, the one-file View cannot.
      const lazy = key === 'kn.report-page' || key === 'kn.pivot';
      if (Object.hasOwn(NODES, key) && !lazy) expect(entry.Component, key).toBe(blocks?.Component);
      expect(entry.role, key).toBe(blocks?.role);
      expect(entry.children, key).toBe(blocks?.children);
      expect(entry.version, key).toBe(blocks?.version);
    }
  });
});

// Kn-dev spec p8/14 R9: the view app draws every icon from its inline sheet, fetching nothing.
describe('the view app icons', () => {
  afterEach(() => {
    resetIconSheet();
    for (const sheet of document.querySelectorAll('[data-kn-icon-sheet]')) sheet.remove();
  });

  it('an icon draws from the inline sheet', async () => {
    await installIconSheet(encodeSheet());
    const sheet = document.querySelector('[data-kn-icon-sheet]');
    expect(sheet?.querySelectorAll('symbol').length).toBeGreaterThan(2000);
    expect(sheet?.querySelector('#kn-icon-rocket path')?.getAttribute('d')).toBeTruthy();
    // An alias's symbol uses its target's.
    expect(sheet?.querySelector('#kn-icon-home use')?.getAttribute('href')).toBe('#kn-icon-house');
    expect(sheet?.querySelector('script, foreignObject')).toBeNull();
    render(
      <>
        <Icon name="rocket" testId="rocket" />
        <Icon name="home" label="Home" />
        <Icon name="not-an-icon" testId="unknown" />
      </>,
    );
    await waitFor(() =>
      expect(screen.getByTestId('rocket').querySelector('use')?.getAttribute('href')).toBe('#kn-icon-rocket'),
    );
    expect(screen.getByTestId('rocket')).toHaveAttribute('data-icon', 'rocket');
    expect(screen.getByTestId('rocket')).toHaveAttribute('aria-hidden', 'true');
    expect(screen.getByRole('img', { name: 'Home' }).querySelector('use')?.getAttribute('href')).toBe('#kn-icon-home');
    expect(screen.getByTestId('unknown').querySelector('use')?.getAttribute('href')).toBe('#kn-icon-square');
  });

  it('a flag draws its code', () => {
    render(<Icon name="flag:de" testId="flag" />);
    const flag = screen.getByTestId('flag');
    expect(flag.tagName).toBe('SPAN');
    expect(flag).toHaveTextContent('DE');
    expect(flag).toHaveAttribute('data-icon', 'flag:de');
    expect(document.querySelector('img')).toBeNull();
  });
});
