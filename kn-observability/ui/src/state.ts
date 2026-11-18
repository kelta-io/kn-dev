// Range and filters kept in the page URL's query (kn-dev spec p5/17 C26), so a reload or a shared
// link shows the same rows. Only the keys a component names are read or written.
import { useCallback, useState } from 'react';

export const PRESETS = ['1h', '6h', '24h', '7d'] as const;
export type Preset = (typeof PRESETS)[number];

const HOURS: Readonly<Record<Preset, number>> = { '1h': 1, '6h': 6, '24h': 24, '7d': 168 };

export type UrlState<K extends string> = Readonly<Record<K, string>>;

function read<K extends string>(keys: readonly K[]): UrlState<K> {
  const params = new URLSearchParams(window.location.search);
  const out = {} as Record<K, string>;
  for (const key of keys) {
    out[key] = params.get(key) ?? '';
  }
  return out;
}

/** The named query keys of the page URL, and a setter that replaces the history entry. */
export function useUrlState<K extends string>(
  keys: readonly K[],
): [UrlState<K>, (changes: Partial<UrlState<K>>) => void] {
  const [state, setState] = useState(() => read(keys));
  const update = useCallback((changes: Partial<UrlState<K>>) => {
    setState((current) => {
      const next = { ...current, ...changes };
      const url = new URL(window.location.href);
      for (const [key, value] of Object.entries(next) as [K, string][]) {
        if (value === '') {
          url.searchParams.delete(key);
        } else {
          url.searchParams.set(key, value);
        }
      }
      window.history.replaceState(window.history.state, '', url);
      return next;
    });
  }, []);
  return [state, update];
}

/** The `filter[from]`/`filter[to]` of a range: a preset ending now, or the custom `from`/`to`. */
export function rangeQuery(
  range: string,
  from: string,
  to: string,
  now: () => number = Date.now,
): Array<readonly [string, string]> {
  if (range === 'custom') {
    const out: Array<readonly [string, string]> = [];
    const start = Date.parse(from);
    const end = Date.parse(to);
    if (Number.isFinite(start)) {
      out.push(['filter[from]', new Date(start).toISOString()]);
    }
    if (Number.isFinite(end)) {
      out.push(['filter[to]', new Date(end).toISOString()]);
    }
    return out;
  }
  const hours = HOURS[(PRESETS as readonly string[]).includes(range) ? (range as Preset) : '1h'];
  const end = now();
  return [
    ['filter[from]', new Date(end - hours * 3_600_000).toISOString()],
    ['filter[to]', new Date(end).toISOString()],
  ];
}
