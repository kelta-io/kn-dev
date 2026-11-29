import { screen } from '@testing-library/react';
import { describe, expect, it } from 'vitest';
import { component, renderCoreView, text } from '../testing/coreView.tsx';

describe('CoreView', () => {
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
