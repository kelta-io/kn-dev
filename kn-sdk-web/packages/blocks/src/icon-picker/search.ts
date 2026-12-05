/**
 * What `kn.icon-picker` offers for a search (kn-dev spec p8/14 R13): the set's icons by name, alias
 * and tag, or its flags by code and country name; and the user's recent picks
 * (`ui.icons.recent`, newest first, at most 12).
 */

/** kn-protocol `ui/icons/icon-set.json`, the members the picker reads. */
export interface IconSet {
  readonly icons: readonly { readonly name: string; readonly tags: readonly string[] }[];
  readonly aliases: Readonly<Record<string, string>>;
  readonly flags: readonly string[];
}

/** One cell: the name the pick writes and the cell's accessible name. */
export interface PickerItem {
  readonly value: string;
  readonly label: string;
}

/** `ui.icons.recent` keeps at most this many names. */
export const MAX_RECENT = 12;

/** The setting's value: its string entries, at most `MAX_RECENT`. */
export function recentOf(value: unknown): readonly string[] {
  return Array.isArray(value)
    ? value.filter((name): name is string => typeof name === 'string' && name !== '').slice(0, MAX_RECENT)
    : [];
}

/** `list` with `name` first and once; past `MAX_RECENT` the oldest go. */
export function withRecent(list: readonly string[], name: string): readonly string[] {
  return [name, ...list.filter((each) => each !== name)].slice(0, MAX_RECENT);
}

const aliasIndex = new WeakMap<IconSet, ReadonlyMap<string, readonly string[]>>();

/** Each icon's aliases, by the icon's name. */
function aliasesOf(set: IconSet): ReadonlyMap<string, readonly string[]> {
  let index = aliasIndex.get(set);
  if (index === undefined) {
    const built = new Map<string, string[]>();
    for (const [alias, target] of Object.entries(set.aliases)) {
      built.set(target, [...(built.get(target) ?? []), alias]);
    }
    index = built;
    aliasIndex.set(set, index);
  }
  return index;
}

/**
 * The matches of `query` in `tab`, best first: an exact name, a name that starts with it, a name
 * that holds it, an alias that holds it, then a tag (or, for flags, a country name) that holds it.
 * An empty query lists everything in name order. A pick always writes the icon's own name.
 */
export function iconMatches(
  set: IconSet,
  tab: 'icons' | 'flags',
  query: string,
  country: (code: string) => string,
): readonly PickerItem[] {
  const q = query.trim().toLowerCase();
  const ranked: { readonly item: PickerItem; readonly rank: number }[] = [];
  if (tab === 'flags') {
    for (const code of set.flags) {
      const name = country(code);
      const value = `flag:${code}`;
      const rank =
        q === '' || code === q || value === q
          ? 0
          : name.toLowerCase().startsWith(q)
            ? 1
            : name.toLowerCase().includes(q)
              ? 2
              : -1;
      if (rank >= 0) ranked.push({ item: { value, label: `${name} (${code.toUpperCase()})` }, rank });
    }
  } else {
    const aliases = aliasesOf(set);
    for (const icon of set.icons) {
      const rank =
        q === '' || icon.name === q
          ? 0
          : icon.name.startsWith(q)
            ? 1
            : icon.name.includes(q)
              ? 2
              : (aliases.get(icon.name) ?? []).some((alias) => alias.includes(q))
                ? 3
                : icon.tags.some((tag) => tag.toLowerCase().includes(q))
                  ? 4
                  : -1;
      if (rank >= 0) ranked.push({ item: { value: icon.name, label: icon.name }, rank });
    }
  }
  return ranked
    .sort((a, b) => a.rank - b.rank || (a.item.label < b.item.label ? -1 : a.item.label > b.item.label ? 1 : 0))
    .map(({ item }) => item);
}
