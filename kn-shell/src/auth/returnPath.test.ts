import { screen, waitFor } from '@testing-library/react';
import { describe, expect, it } from 'vitest';
import { shellPaths } from '../boot/tenant.ts';
import { ORIGIN, SLUG } from '../testing/fakes.ts';
import { renderShell } from '../testing/shell.tsx';
import { resolveReturnPath } from './returnPath.ts';

describe('the return path', () => {
  it('the fallback is the manifest home', async () => {
    // No return path, or a refused one (p1/11 R5), is the home path, whatever the caller's type.
    for (const candidate of [null, '', 'https://other.example/x', `/${SLUG}/login`, '/other-co/app']) {
      expect(resolveReturnPath(candidate, ORIGIN, SLUG), String(candidate)).toBe(shellPaths.home(SLUG));
    }
    expect(resolveReturnPath(`/${SLUG}/portal/home`, ORIGIN, SLUG)).toBe(`/${SLUG}/portal/home`);

    // The router opens the manifest's `home` there: an internal caller's `core.app` ...
    const app = renderShell('/auth/home', { home: 'core.app' });
    await waitFor(() => expect(app.router.state.location.pathname).toBe(`/${SLUG}/app/home`));
    app.unmount();

    // ... and not-found when `home` is null.
    const none = renderShell('/auth/home', { home: null });
    expect(await screen.findByTestId('not-found-page')).toBeInTheDocument();
    expect(none.router.state.location.pathname).toBe(`/${SLUG}/auth/home`);
  });
});
