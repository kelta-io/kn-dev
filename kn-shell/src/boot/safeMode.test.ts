import { describe, expect, it } from 'vitest';
import { MemoryStorage } from '../testing/fakes.ts';
import {
  keepSafeMode,
  rememberSafeMode,
  SAFE_MODE_KEY,
  safeModeRequested,
  storedSafeModeFor,
  uiPaths,
  withSafeModeParam,
} from './safeMode.ts';

describe('safe mode (kn-dev spec p2/41 → Safe mode)', () => {
  it('safe_mode_clears_on_principal_change', () => {
    const storage = new MemoryStorage();
    rememberSafeMode(storage, 'acme', 'u1');
    expect(storage.getItem(SAFE_MODE_KEY)).toBe('acme:u1');
    expect(keepSafeMode(storage, 'acme', 'u1')).toBe(true);
    // Another principal in this tab: the mode ends.
    expect(keepSafeMode(storage, 'acme', 'u2')).toBe(false);
    expect(storage.getItem(SAFE_MODE_KEY)).toBeNull();
    expect(keepSafeMode(storage, 'acme', 'u1')).toBe(false);
  });

  it('another tenant in the tab clears it', () => {
    const storage = new MemoryStorage();
    rememberSafeMode(storage, 'acme', 'u1');
    expect(storedSafeModeFor(storage, 'other')).toBe(false);
    expect(storage.getItem(SAFE_MODE_KEY)).toBeNull();
    rememberSafeMode(storage, 'acme', 'u1');
    expect(storedSafeModeFor(storage, 'acme')).toBe(true);
    // A slug that only starts like this one is another tenant.
    expect(keepSafeMode(storage, 'acme-co', 'u1')).toBe(false);
  });

  it('an unknown principal never keeps it', () => {
    const storage = new MemoryStorage();
    rememberSafeMode(storage, 'acme', 'u1');
    expect(keepSafeMode(storage, 'acme', null)).toBe(false);
    expect(storage.getItem(SAFE_MODE_KEY)).toBeNull();
  });

  it('reads and writes the query parameter', () => {
    expect(safeModeRequested('?safe-mode=1')).toBe(true);
    expect(safeModeRequested('?safe-mode=true')).toBe(false);
    expect(safeModeRequested('')).toBe(false);
    expect(withSafeModeParam('?sort=name', true)).toBe('?sort=name&safe-mode=1');
    expect(withSafeModeParam('?safe-mode=1&sort=name', false)).toBe('?sort=name');
    expect(withSafeModeParam('?safe-mode=1', false)).toBe('');
  });

  it('every re-read goes to the safe routes while it is on', () => {
    expect(uiPaths(true)).toMatchObject({ manifest: '/api/ui/safe/manifest', messages: '/api/ui/safe/messages' });
    expect(uiPaths(true).view('core.setup')).toBe('/api/ui/safe/views/core.setup');
    expect(uiPaths(false)).toMatchObject({ manifest: '/api/ui/manifest', messages: '/api/ui/messages' });
    expect(uiPaths(false).view('core.setup')).toBe('/api/ui-views/core.setup/render');
  });
});
