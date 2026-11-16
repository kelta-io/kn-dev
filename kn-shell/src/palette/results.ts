// What the command palette searches (spec p2/22 → Command palette): the manifest only. Results are
// grouped by source; slice 32 adds record results as another provider of this list.
import type { UiMenuItems } from '@kn/sdk';
import type { UiMenuRow, UiRouteRow, UiSetupCategoryRow } from '../boot/loads.ts';

export interface PaletteOption {
  /** `palette-option-<id>`: the route name for a page, the item's key for a link. */
  readonly id: string;
  readonly label: string;
  readonly route: string;
  readonly params?: Readonly<Record<string, string>> | undefined;
  readonly query?: Readonly<Record<string, string>> | undefined;
}

export interface PaletteGroup {
  readonly source: 'pages' | 'menu' | 'favorites';
  readonly options: readonly PaletteOption[];
}

export interface PaletteInput {
  readonly routes: readonly UiRouteRow[];
  readonly categories: readonly UiSetupCategoryRow[];
  readonly menu: UiMenuItems;
  readonly favorites: UiMenuRow | null;
}

function links(items: UiMenuItems): PaletteOption[] {
  return items.flatMap((item) =>
    item.children !== undefined
      ? links(item.children)
      : item.route === undefined
        ? []
        : [{ id: item.key, label: item.label ?? item.key, route: item.route, params: item.params, query: item.query }],
  );
}

const matches = (text: string, parts: readonly (string | null | undefined)[]): boolean =>
  parts.some((part) => part?.toLowerCase().includes(text) === true);

/** The options for the typed text, in source order; an empty source is left out. */
export function search(text: string, input: PaletteInput): readonly PaletteGroup[] {
  const wanted = text.trim().toLowerCase();
  const category = new Map(input.categories.map((row) => [row.name, row.displayName]));
  const pages = input.routes.filter(
    (row) =>
      !row.path.includes(':') &&
      row.title !== null &&
      matches(wanted, [row.title, row.description, category.get(row.setupCategory ?? '')]),
  );
  const named = (options: PaletteOption[]) => options.filter((option) => matches(wanted, [option.label]));
  const groups: PaletteGroup[] = [
    { source: 'pages', options: pages.map((row) => ({ id: row.name, label: row.title ?? row.name, route: row.name })) },
    { source: 'menu', options: named(links(input.menu)).filter((link) => link.params !== undefined) },
    { source: 'favorites', options: named(links(input.favorites?.items ?? [])) },
  ];
  return groups.filter((group) => group.options.length > 0);
}
