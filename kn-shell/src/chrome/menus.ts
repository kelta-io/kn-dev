// The rules of a region's items (spec p2/22 → Regions): the area filter, what counts as usable,
// and the last resort that keeps the chrome working when no row is.
import type { UiMenuItems } from '@kn/sdk';
import type { MenuArea, MenuRegion } from '@kn/shell-api/setup';
import { SETUP_HUB } from './setupEntry.ts';

const SIGN_OUT = 'shell.sign-out';
const LAST_RESORT: Readonly<Record<MenuRegion, UiMenuItems>> = {
  app: [{ key: 'home', route: 'core.app.home' }],
  setup: [{ key: 'setup', route: SETUP_HUB }],
  user: [{ key: 'sign-out', action: SIGN_OUT }],
  bar: [],
};

/**
 * The menu area of the app chrome on a row of `routeArea` (kn-dev spec p5/10): a `portal` row with
 * chrome `app` shows the portal's items, any other row the app's.
 */
export function appChromeArea(routeArea: string | null | undefined): MenuArea {
  return routeArea === 'portal' ? 'portal' : 'app';
}

/** The items shown in this area; a group with nothing left goes too. */
export function inArea(items: UiMenuItems, area: MenuArea): UiMenuItems {
  return items.flatMap((item) => {
    if (item.areas !== undefined && !item.areas.includes(area)) {
      return [];
    }
    if (item.children === undefined) {
      return [item];
    }
    const children = inArea(item.children, area);
    return children.length === 0 ? [] : [{ ...item, children }];
  });
}

/** A database update can bypass the lockout guard, so the chrome never trusts a row (p2/22). */
function usable(region: MenuRegion, items: UiMenuItems): boolean {
  return region === 'user' ? items.some((item) => item.action === SIGN_OUT) : items.length > 0;
}

/**
 * The row's items for the area, or the region's one last-resort item the caller may use. The
 * setup hub's last resort opens `setupRoute` (kn-dev spec p9/13 R1: `setupEntry`, the first offered
 * setup route when the hub is not offered).
 */
export function regionItems(
  region: MenuRegion,
  items: UiMenuItems | undefined,
  area: MenuArea,
  has: (route: string) => boolean,
  setupRoute: string | null = SETUP_HUB,
): UiMenuItems {
  const shown = inArea(items ?? [], area);
  if (usable(region, shown)) {
    return shown;
  }
  return LAST_RESORT[region].flatMap((item) => {
    const route = item.route === SETUP_HUB ? setupRoute : item.route;
    if (route === undefined) {
      return [item];
    }
    return route !== null && has(route) ? [{ ...item, route }] : [];
  });
}
