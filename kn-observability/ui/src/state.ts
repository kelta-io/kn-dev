// Range and filters kept in the page URL's query (kn-dev spec p5/17 C26), so a reload or a shared
// link shows the same rows. Only the keys a component names are read or written. Components placed
// on one view share the URL (spec p5/18 C15): a write is announced to every other component of the
// page, which reads its own keys again.
import { useCallback, useEffect, useState } from 'react';

/** The request log's and log viewer's presets (their range cap is 17's 168 h). */
export const PRESETS = ['1h', '6h', '24h', '7d'] as const;
export type Preset = (typeof PRESETS)[number];

/** The dashboards' presets (spec p5/18 R4): metrics are aggregated, so their cap is longer. */
export const METRIC_PRESETS = ['1h', '6h', '24h', '7d', '30d'] as const;
export type MetricPreset = (typeof METRIC_PRESETS)[number];
/** The dashboards' range when the URL names none (R4: the overview defaults to 24 h). */
export const METRIC_DEFAULT_RANGE: MetricPreset = '24h';

const HOURS: Readonly<Record<MetricPreset, number>> = { '1h': 1, '6h': 6, '24h': 24, '7d': 168, '30d': 720 };

/** The window event a URL write sends, so every component of the page reads its keys again. */
const URL_EVENT = 'kn-observability:url';
/** The window event a Refresh button sends to every component of the page. */
const REFRESH_EVENT = 'kn-observability:refresh';

export type UrlState<K extends string> = Readonly<Record<K, string>>;

function read<K extends string>(keys: readonly K[]): UrlState<K> {
  const params = new URLSearchParams(window.location.search);
  const out = {} as Record<K, string>;
  for (const key of keys) {
    out[key] = params.get(key) ?? '';
  }
  return out;
}

function same<K extends string>(keys: readonly K[], a: UrlState<K>, b: UrlState<K>): boolean {
  return keys.every((key) => a[key] === b[key]);
}

/** The named query keys of the page URL, and a setter that replaces the history entry. */
export function useUrlState<K extends string>(
  keys: readonly K[],
): [UrlState<K>, (changes: Partial<UrlState<K>>) => void] {
  const [state, setState] = useState(() => read(keys));
  const names = keys.join(',');
  // biome-ignore lint/correctness/useExhaustiveDependencies: `names` stands for `keys`
  useEffect(() => {
    const reread = () =>
      setState((current) => {
        const next = read(keys);
        return same(keys, current, next) ? current : next;
      });
    window.addEventListener(URL_EVENT, reread);
    window.addEventListener('popstate', reread);
    // A sibling may have written the URL before this listener was added.
    reread();
    return () => {
      window.removeEventListener(URL_EVENT, reread);
      window.removeEventListener('popstate', reread);
    };
  }, [names]);
  const update = useCallback((changes: Partial<UrlState<K>>) => {
    const url = new URL(window.location.href);
    for (const [key, value] of Object.entries(changes) as [K, string | undefined][]) {
      if (value === undefined || value === '') {
        url.searchParams.delete(key);
      } else {
        url.searchParams.set(key, value);
      }
    }
    window.history.replaceState(window.history.state, '', url);
    window.dispatchEvent(new Event(URL_EVENT));
  }, []);
  return [state, update];
}

/** A counter that moves each time any component of the page asks for a refresh (no timer, C26). */
export function useRefresh(): number {
  const [count, setCount] = useState(0);
  useEffect(() => {
    const bump = () => setCount((n) => n + 1);
    window.addEventListener(REFRESH_EVENT, bump);
    return () => window.removeEventListener(REFRESH_EVENT, bump);
  }, []);
  return count;
}

/** Asks every component of the page that reads `useRefresh` to fetch again. */
export function refreshAll(): void {
  window.dispatchEvent(new Event(REFRESH_EVENT));
}

/**
 * The `filter[from]`/`filter[to]` of a range: a preset ending now, or the custom `from`/`to`. A
 * range that is not one of `presets` is `fallback`.
 */
export function rangeQuery(
  range: string,
  from: string,
  to: string,
  now: () => number = Date.now,
  presets: readonly string[] = PRESETS,
  fallback: MetricPreset = '1h',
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
  const hours = HOURS[presets.includes(range) ? (range as MetricPreset) : fallback];
  const end = now();
  return [
    ['filter[from]', new Date(end - hours * 3_600_000).toISOString()],
    ['filter[to]', new Date(end).toISOString()],
  ];
}
