import { CoreRuntime } from '@kn/ui-core';
import { act, screen } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { component, renderCoreView, text } from '../testing/coreView.tsx';

describe('CoreView', () => {
  const width = window.innerWidth;
  afterEach(() => {
    vi.restoreAllMocks();
    window.innerWidth = width;
  });

  // Kn-dev spec p11/02 R38: a report draws for a phone when the page is that narrow.
  it('tells the core the page width, and each change of its size class', async () => {
    const open = vi.spyOn(CoreRuntime.prototype, 'open');
    const resize = vi.spyOn(CoreRuntime.prototype, 'resize');
    window.innerWidth = 1280;
    await renderCoreView({ definition: { nodes: [text('t', 'Plain')] } });
    expect(open.mock.lastCall?.[1]).toMatchObject({ sizeClass: 'wide' });
    expect(resize).not.toHaveBeenCalled();
    const narrow = (to: number): void =>
      act(() => {
        window.innerWidth = to;
        window.dispatchEvent(new Event('resize'));
      });
    narrow(390);
    narrow(400);
    narrow(700);
    expect(resize.mock.calls.map(([, size]) => size)).toEqual(['compact', 'regular']);
  });

  it('draws a layout view from the core', async () => {
    await renderCoreView({
      definition: {
        nodes: [
          component(
            'page',
            'kn.page',
            {},
            { slots: { children: [component('header', 'kn.page-header', { title: 'Hello' })] } },
          ),
          text('t', 'Plain'),
        ],
      },
    });
    expect(screen.getByTestId('view-runtime')).toBeTruthy();
    expect(screen.getByText('Hello')).toBeTruthy();
    expect(screen.getByTestId('view-node-t').textContent).toBe('Plain');
  });
});
