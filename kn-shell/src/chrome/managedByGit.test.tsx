import { screen } from '@testing-library/react';
import { Route, Routes } from 'react-router';
import { describe, expect, it } from 'vitest';
import { managedByGitOf, readUiManifest } from '../boot/loads.ts';
import { renderWithShell } from '../testing/shell.tsx';
import { ChromeOutlet } from './setupOutlet.tsx';

function page(mode: 'off' | 'warn' | 'block') {
  return renderWithShell(
    <Routes>
      <Route element={<ChromeOutlet />}>
        <Route
          index
          element={
            <form>
              <input aria-label="Name" />
              <button type="submit">Save</button>
            </form>
          }
        />
      </Route>
    </Routes>,
    { managedByGit: mode },
  );
}

describe('managed by git (kn-dev spec p2/37 R18)', () => {
  it('off shows no banner and an editable page', () => {
    page('off');
    expect(screen.queryByTestId('managed-by-git-banner')).not.toBeInTheDocument();
    expect(screen.getByRole('textbox', { name: 'Name' })).toBeEnabled();
  });

  it('warn shows the drift banner and keeps the page editable', () => {
    page('warn');
    const banner = screen.getByTestId('managed-by-git-banner');
    expect(banner).toHaveAttribute('role', 'status');
    expect(banner).toHaveAttribute('data-mode', 'warn');
    expect(screen.getByRole('button', { name: 'Save' })).toBeEnabled();
  });

  it('block shows the repository banner and makes the page read-only', () => {
    page('block');
    expect(screen.getByTestId('managed-by-git-banner')).toHaveTextContent('read-only');
    expect(screen.getByRole('textbox', { name: 'Name' })).toBeDisabled();
    expect(screen.getByRole('button', { name: 'Save' })).toBeDisabled();
  });

  it('the manifest carries the mode; anything else is off', () => {
    const doc = (managedByGit: unknown) => ({
      data: { attributes: { version: 'v1', managedByGit }, relationships: {} },
    });
    expect(readUiManifest(doc('block')).managedByGit).toBe('block');
    expect(readUiManifest(doc('warn')).managedByGit).toBe('warn');
    expect(readUiManifest(doc(undefined)).managedByGit).toBe('off');
    expect(managedByGitOf('BLOCK')).toBe('off');
  });
});
