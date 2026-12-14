// The way into setup below the root (kn-dev spec p9/13 R1).
import { describe, expect, it } from 'vitest';
import { SEED_CATEGORIES, SEED_ROUTES } from '../testing/shell.tsx';
import { regionItems } from './menus.ts';
import { SETUP_HUB, setupEntry } from './setupEntry.ts';

const withoutHub = SEED_ROUTES.filter((row) => row.name !== SETUP_HUB);

describe('setupEntry', () => {
  it('a missing hub falls back to the first offered setup route', () => {
    // The hub offered: it is the entry.
    expect(setupEntry(SEED_ROUTES, SEED_CATEGORIES)).toBe(SETUP_HUB);
    // Not offered: the first category's (Data model, 10) first route by sortOrder.
    expect(setupEntry(withoutHub, SEED_CATEGORIES)).toBe('core.collections');
    // The category order decides before the route's own.
    const adminFirst = SEED_CATEGORIES.map((category) =>
      category.name === 'administration' ? { ...category, sortOrder: 1 } : category,
    );
    expect(setupEntry(withoutHub, adminFirst)).toBe('core.users');
    // A route with a path parameter or no category is never the entry.
    const onlyDetail = withoutHub.filter((row) => row.setupCategory === null || row.path.includes(':'));
    expect(onlyDetail.length).toBeGreaterThan(0);
    expect(setupEntry(onlyDetail, SEED_CATEGORIES)).toBeNull();
    // No setup route at all: no entry.
    expect(setupEntry([], SEED_CATEGORIES)).toBeNull();
  });

  it("the setup menu's last resort opens the entry, or nothing", () => {
    const has = (route: string) => withoutHub.some((row) => row.name === route);
    expect(regionItems('setup', [], 'setup', has, 'core.collections').map((item) => item.route)).toEqual([
      'core.collections',
    ]);
    expect(regionItems('setup', [], 'setup', has, null)).toEqual([]);
    // The hub stays the default.
    expect(regionItems('setup', [], 'setup', () => true).map((item) => item.route)).toEqual([SETUP_HUB]);
  });
});
