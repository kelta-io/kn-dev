// The page's address as the shared core writes it (kn-dev spec p8/34 R2, p8/28 R13): a list's state
// replaces the entry's query and keeps the other parameters; a drawer's effect changes only `panel`
// and `panelValue`, by `push` (a new entry marked in its state), `pop` (back when the current
// entry is marked, else a replace) or `replace`. A report's page (`parameters`, kn-dev spec p11/02
// R34) replaces the `p.` parameters in one new entry, so Back undoes a change.
import { LIST_PARAMS } from '@kn/blocks';
import type { RouteHistory } from '@kn/ui-core';
import { useCallback, useRef } from 'react';
import { useLocation, useNavigate } from 'react-router';

/** The location state an entry a drawer pushed carries. */
export const PANEL_MARK = 'knPanel';

const PANEL_PARAMS = ['panel', 'panelValue'] as const;

/** Whether a location's state says a drawer pushed the entry. */
export function isPanelEntry(state: unknown): boolean {
  return typeof state === 'object' && state !== null && (state as Record<string, unknown>)[PANEL_MARK] === true;
}

/** Whether the effect owns the address's parameter `name`. */
function owns(name: string, history: RouteHistory | undefined): boolean {
  if (history === 'parameters') return name.startsWith('p.');
  // A drawer's effect owns only its two parameters; a list's, the list's.
  const own: readonly string[] = history === undefined ? LIST_PARAMS : PANEL_PARAMS;
  return own.includes(name);
}

/** The query after `written`, given the entry's `search`. */
export function nextSearch(
  search: string,
  written: Readonly<Record<string, string>>,
  history: RouteHistory | undefined,
): string {
  const next = new URLSearchParams(search);
  for (const name of new Set(next.keys())) if (owns(name, history)) next.delete(name);
  for (const [name, value] of Object.entries(written)) next.set(name, value);
  const text = next.toString();
  return text === '' ? '' : `?${text}`;
}

/** The writer of the page's address for `CoreView`'s `onQuery`. */
export function useAddressWriter(): (query: Readonly<Record<string, string>>, history?: RouteHistory) => void {
  const navigate = useNavigate();
  const location = useLocation();
  const current = useRef(location);
  current.current = location;
  return useCallback(
    (query, history) => {
      const here = current.current;
      const search = nextSearch(here.search, query, history);
      const to = { pathname: here.pathname, search, hash: here.hash };
      if (history === 'push') {
        void navigate(to, { state: { ...(typeof here.state === 'object' ? here.state : {}), [PANEL_MARK]: true } });
      } else if (history === 'parameters') {
        void navigate(to);
      } else if (history === 'pop' && isPanelEntry(here.state)) {
        void navigate(-1);
      } else {
        void navigate(to, { replace: true, state: here.state });
      }
    },
    [navigate],
  );
}
