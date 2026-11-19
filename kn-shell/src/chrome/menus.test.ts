import type { UiMenuItems } from '@kn/sdk';
import { describe, expect, it } from 'vitest';
import { appChromeArea, inArea, regionItems } from './menus.ts';

describe('menus', () => {
  it('portal items show in the portal area', () => {
    const items = [
      { key: 'home', route: 'core.portal.home', areas: ['portal'] },
      { key: 'records', route: 'core.app.records', areas: ['app'] },
      { key: 'help', route: 'tenant.help' },
      { key: 'group', label: 'Group', areas: ['app'], children: [{ key: 'inner', route: 'tenant.inner' }] },
    ] as unknown as UiMenuItems;
    expect(appChromeArea('portal')).toBe('portal');
    expect(appChromeArea('app')).toBe('app');
    expect(appChromeArea(undefined)).toBe('app');
    expect(inArea(items, 'portal').map((item) => item.key)).toEqual(['home', 'help']);
    expect(inArea(items, 'app').map((item) => item.key)).toEqual(['records', 'help', 'group']);
    // The app region's last resort names an app route, which a portal caller's table lacks.
    expect(regionItems('app', [], 'portal', (route) => route.startsWith('core.portal'))).toEqual([]);
  });
});
