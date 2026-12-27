// What the frame remembers across pages (kn-dev spec p8/36): whether the sidebar is a rail (R4, R7:
// the caller's own `ui.nav.collapsed`, read at boot, so the first paint is right) and which menu
// groups the user opened or closed (R12: for the page session). Held above every chrome, so the
// app and setup share it.
import { useApi } from '@kn/sdk/react';
import { createContext, type ReactNode, useCallback, useContext, useMemo, useState, useSyncExternalStore } from 'react';
import { useShell } from '../shell/context.tsx';
import { writeOwnSetting } from '../theme/settings.ts';

const COLLAPSED_SETTING = 'ui.nav.collapsed';
/** Below this width the sidebar is a panel behind the top bar's menu button (R5). */
const COMPACT_QUERY = '(max-width: 1023.98px)';

/** A user's choice for one group; a closed one holds only while the page stays `page`. */
interface GroupChoice {
  readonly open: boolean;
  readonly page: string | null;
}

interface FrameState {
  readonly collapsed: boolean;
  readonly setCollapsed: (collapsed: boolean) => void;
  readonly groups: ReadonlyMap<string, GroupChoice>;
  readonly chooseGroup: (key: string, choice: GroupChoice) => void;
}

const FrameStateContext = createContext<FrameState | null>(null);

function useFrameStateValue(): FrameState {
  const api = useApi();
  const { settings } = useShell();
  const [collapsed, setChosen] = useState(settings[COLLAPSED_SETTING] === true);
  const [groups, setGroups] = useState<ReadonlyMap<string, GroupChoice>>(() => new Map());
  const setCollapsed = useCallback(
    (next: boolean) => {
      setChosen(next);
      writeOwnSetting(api, COLLAPSED_SETTING, next).catch(() => undefined);
    },
    [api],
  );
  const chooseGroup = useCallback(
    (key: string, choice: GroupChoice) => setGroups((current) => new Map(current).set(key, choice)),
    [],
  );
  return useMemo(
    () => ({ collapsed, setCollapsed, groups, chooseGroup }),
    [collapsed, setCollapsed, groups, chooseGroup],
  );
}

export function FrameStateProvider({ children }: { readonly children: ReactNode }): ReactNode {
  return <FrameStateContext.Provider value={useFrameStateValue()}>{children}</FrameStateContext.Provider>;
}

export function useFrameState(): FrameState {
  const value = useContext(FrameStateContext);
  if (value === null) {
    throw new Error('useFrameState: no FrameStateProvider above this component');
  }
  return value;
}

/**
 * Whether the group `key` is open, and its toggle. By default it is open (`openGroups` `all`), or
 * open while it holds the current page (`current`, R12). The user's choice wins: an opened group
 * stays open; closing the group of the current page lasts until the page changes.
 */
export function useGroupOpen(
  key: string,
  openGroups: 'all' | 'current',
  holdsCurrent: boolean,
  page: string | null,
): readonly [boolean, () => void] {
  const { groups, chooseGroup } = useFrameState();
  const choice = groups.get(key);
  const byDefault = openGroups === 'all' || holdsCurrent;
  const applies = choice !== undefined && (choice.open || openGroups === 'all' || choice.page === page);
  const open = applies ? choice.open : byDefault;
  return [open, () => chooseGroup(key, { open: !open, page })];
}

function subscribeCompact(notify: () => void): () => void {
  const query = window.matchMedia(COMPACT_QUERY);
  query.addEventListener('change', notify);
  return () => query.removeEventListener('change', notify);
}

/** Whether the window is narrower than the sidebar layout needs. */
export function useCompactWindow(): boolean {
  return useSyncExternalStore(subscribeCompact, () => window.matchMedia(COMPACT_QUERY).matches);
}
