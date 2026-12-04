import { screen } from '@testing-library/react';
import { expect, it } from 'vitest';
import { list, renderShell } from '../testing/shell.tsx';

// Kn-dev spec ops/ui-ledger C3, release N: `ui.theme.appearance` is accepted and ignored. Every
// value draws the one default frame, and the chrome never reads the setting.
it.each(['slate', 'default', undefined, 'unknown'])('the frame ignores the appearance setting (%s)', async (value) => {
  const asked: string[] = [];
  renderShell('/app/home', {
    settings: value === undefined ? {} : { 'ui.theme.appearance': value },
    api: {
      'GET /api/collections': () => list([]),
      'GET /api/me/settings/ui.theme.appearance': () => {
        asked.push('appearance');
        return list([]);
      },
    },
  });
  const menu = await screen.findByTestId('user-menu-button');
  expect(menu.closest('[data-ui-style]')).toBeNull();
  expect(menu.closest('header')).toHaveClass('kn-app-bar');
  expect(asked).toEqual([]);
});
