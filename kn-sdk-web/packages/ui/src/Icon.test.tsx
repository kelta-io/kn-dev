import { render, screen, waitFor } from '@testing-library/react';
import { describe, expect, it } from 'vitest';
import { CHROME_ICON_NAMES, DEFAULT_ICON, hasChromeIcon, Icon, loadIcon } from './Icon.tsx';
import iconSet from './icon-set.json' with { type: 'json' };

/** The element once the lazy module has drawn it. */
async function drawnSvg(testId: string): Promise<HTMLElement> {
  await waitFor(() => expect(screen.getByTestId(testId).tagName).toBe('svg'));
  return screen.getByTestId(testId);
}

describe('Icon', () => {
  it('is decorative without a label and an image with one', () => {
    render(
      <>
        <Icon name="lock" testId="decorative" />
        <Icon name="lock" label="Locked" />
      </>,
    );
    expect(screen.getByTestId('decorative')).toHaveAttribute('aria-hidden', 'true');
    expect(screen.getByRole('img', { name: 'Locked' })).toBeInTheDocument();
  });

  it('any set name draws', async () => {
    render(<Icon name="rocket" testId="lazy" />);
    const drawn = await drawnSvg('lazy');
    expect(drawn).toHaveAttribute('data-icon', 'rocket');
    expect(drawn.getAttribute('class')).toContain('lucide-rocket');
    // Every name and alias of the set has a module (spec p8/14 R7).
    const names = [...iconSet.icons.map((icon) => icon.name), ...Object.keys(iconSet.aliases)];
    const { default: imports } = await import('lucide-react/dynamicIconImports');
    expect(names.filter((name) => !Object.hasOwn(imports, name))).toEqual([]);
  });

  it('an alias draws its target', async () => {
    render(<Icon name="alert-circle" testId="alias" />);
    const drawn = await drawnSvg('alias');
    expect(drawn).toHaveAttribute('data-icon', 'alert-circle');
    expect(drawn.getAttribute('class')).toContain('lucide-circle-alert');
  });

  it('a flag is a same-origin img', () => {
    render(
      <>
        <Icon name="flag:de" testId="flag" />
        <Icon name="flag:fr" label="France" />
      </>,
    );
    const flag = screen.getByTestId('flag');
    expect(flag.tagName).toBe('IMG');
    expect(flag).toHaveAttribute('src', '/ui/shell/flags/de.svg');
    expect(flag).toHaveAttribute('data-icon', 'flag:de');
    expect(flag).toHaveAttribute('aria-hidden', 'true');
    expect(screen.getByRole('img', { name: 'France' })).toHaveAttribute('src', '/ui/shell/flags/fr.svg');
  });

  it('unknown draws the default', async () => {
    render(
      <>
        <Icon name="not-a-name" testId="unknown" />
        <Icon name="Not A Name" testId="malformed" />
        <Icon name={DEFAULT_ICON} testId="default" />
      </>,
    );
    const unknown = await drawnSvg('unknown');
    const square = screen.getByTestId('default');
    expect(unknown.getAttribute('class')).toBe(square.getAttribute('class'));
    expect(unknown).toHaveAttribute('data-icon', 'not-a-name');
    expect(screen.getByTestId('malformed').getAttribute('class')).toBe(square.getAttribute('class'));
    expect(await loadIcon('not-a-name')).toBeNull();
  });

  it('a lazy icon keeps its box', async () => {
    render(<Icon name="sailboat" testId="box" className="size-5" />);
    const box = screen.getByTestId('box');
    expect(box.tagName).toBe('SPAN');
    expect(box).toHaveAttribute('data-icon-loading');
    expect(box).toHaveAttribute('data-icon', 'sailboat');
    expect(box.className).toContain('size-5');
    expect(await drawnSvg('box')).toHaveAttribute('data-icon', 'sailboat');
  });

  it('chrome names draw at once and are set names', () => {
    expect(CHROME_ICON_NAMES).toContain(DEFAULT_ICON);
    expect(hasChromeIcon('trash')).toBe(true);
    expect(hasChromeIcon('bell')).toBe(true);
    expect(hasChromeIcon('inbox')).toBe(true);
    expect(hasChromeIcon('toString')).toBe(false);
    const names = new Set([...iconSet.icons.map((icon) => icon.name), ...Object.keys(iconSet.aliases)]);
    expect(CHROME_ICON_NAMES.filter((name) => !names.has(name))).toEqual([]);
    render(
      <>
        <Icon name="trash" testId="chrome" />
        <Icon name="bell" testId="bell" />
        <Icon name="inbox" testId="inbox" />
      </>,
    );
    expect(screen.getByTestId('chrome').tagName).toBe('svg');
    expect(screen.getByTestId('bell').tagName).toBe('svg');
    expect(screen.getByTestId('inbox').tagName).toBe('svg');
  });
});
