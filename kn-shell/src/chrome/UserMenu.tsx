// The user menu (spec p1/11 → Workspaces; R14, R15, R31; spec p2/22 → Regions): the `user` row's
// items, filtered for the caller by the manifest. An action is shell mechanism: API tokens shows
// when its route exists and `pat.self-service-enabled` is on, or the caller holds a token
// (kn-dev spec p2/01); `shell.theme-mode` and `shell.density` are radio groups whose choice
// applies at once and is written as the caller's own value (kn-dev spec p2/23 → Shell, R2, R7).
// `shell.switch-assignment` is a radio group of the caller's live assignments, shown only with more
// than one, the active one checked; a choice switches this sign-in (kn-dev spec p9/02 C16). The
// group holds at most `ui.org-switcher.menu-items` of them in served order, the active one always
// among them, then "All places…", which opens `AssignmentDialog` (kn-dev spec p9/13 R18). Below the
// root the hub `core.setup` is not offered, so the Setup entry opens the first offered setup route
// (`setupEntry`, kn-dev spec p9/13 R1).

import type { UiMenuItems } from '@kn/sdk';
import { useApi } from '@kn/sdk/react';
import type { MenuArea } from '@kn/shell-api/setup';
import {
  Avatar,
  Button,
  Menu,
  type MenuItem,
  MenuLabel,
  MenuRadioGroup,
  MenuSeparator,
  THEME_MODES,
  useT,
} from '@kn/ui';
import { useQuery } from '@tanstack/react-query';
import { type ReactNode, useState } from 'react';
import { currentMount } from '../boot/mount.ts';
import { useShellNavigation } from '../router/navigation.ts';
import { holds, useShell } from '../shell/context.tsx';
import { DENSITIES } from '../theme/apply.ts';
import { useTheme } from '../theme/provider.tsx';
import { AssignmentDialog } from './AssignmentDialog.tsx';
import { boundedAssignments, MENU_ITEMS_SETTING, menuItemsLimit, useAssignments, useSwitchTo } from './assignments.ts';
import { useFrame, useIconOnly } from './framePlace.ts';
import { useRegionItems } from './MenuItems.tsx';
import { ProfileDialog } from './ProfileDialog.tsx';
import { IMPERSONATE_READ, StartImpersonationDialog } from './StartImpersonationDialog.tsx';
import { SETUP_HUB, setupEntry } from './setupEntry.ts';
import { WorkspaceSwitcher } from './WorkspaceSwitcher.tsx';

const API_TOKENS_ROUTE = 'core.account.tokens';
/** The value of the group's last option, "All places…": never an assignment id (those are UUIDs). */
const ALL_PLACES = 'shell.assignment.all';

/**
 * A `user` row with its action as a string: `@kn/sdk`'s generated enum does not name
 * `shell.switch-assignment` until kn-protocol's `ui-menu-items.v1` does (kn-dev spec p9/02 C16).
 */
type MenuRow = Omit<UiMenuItems[number], 'action'> & { readonly action?: string };

/**
 * Whether the menu shows API tokens: the route exists and self-service is on; with it off, only
 * when the caller holds a token (one list call, made only then), so they can still revoke it.
 */
function useApiTokensEntry(): boolean {
  const shell = useShell();
  const api = useApi();
  const routed = useShellNavigation().has(API_TOKENS_ROUTE);
  const selfService = shell.settings['pat.self-service-enabled'] !== false;
  const held = useQuery({
    queryKey: ['personal-access-tokens', 'me', 'held'],
    queryFn: async () => {
      const answer = await api.get<{ data?: unknown[] }>('/api/me/tokens');
      return (answer.data.data ?? []).length > 0;
    },
    enabled: routed && !selfService,
  });
  return routed && (selfService || held.data === true);
}

export function UserMenu({ area }: { readonly area: MenuArea }): ReactNode {
  const t = useT();
  const shell = useShell();
  const navigation = useShellNavigation();
  const look = useTheme();
  const [switching, setSwitching] = useState(false);
  const [allPlaces, setAllPlaces] = useState(false);
  const [impersonating, setImpersonating] = useState(false);
  const [profile, setProfile] = useState(false);
  const who = shell.principal.displayName ?? shell.email ?? shell.workspace.name;
  const frame = useFrame();
  const iconOnly = useIconOnly();
  const apiTokens = useApiTokensEntry();

  const rows: readonly MenuRow[] = useRegionItems('user', area);
  const assignments = useAssignments(rows.some((row) => row.action === 'shell.switch-assignment'));
  const switchTo = useSwitchTo();
  const active = shell.principal.orgAssignmentId;
  const bounded = boundedAssignments(assignments, active, menuItemsLimit(shell.settings[MENU_ITEMS_SETTING]));
  const chooseAssignment = (id: string): void => {
    if (id === ALL_PLACES) {
      // Open after the menu has closed and handed focus back, so the dialog keeps it.
      window.setTimeout(() => setAllPlaces(true), 0);
      return;
    }
    // Only an id read from `GET /api/me/org-assignments` is sent (kn-dev spec p9/13 R23).
    if (bounded.shown.some((assignment) => assignment.id === id)) {
      switchTo(id);
    }
  };
  // The hub's fallback (R1): only when the hub is not offered, and only in the app's chrome, where
  // the seeded Setup row sits.
  const setupFallback =
    area === 'app' && !navigation.has(SETUP_HUB) ? setupEntry(shell.routes.rows, shell.setupCategories) : null;

  const actions: Readonly<Record<string, MenuItem | null>> = {
    // A custom host is one workspace (kn-dev spec p9/10 R26): no chooser, no switcher.
    'shell.switch-workspace':
      currentMount().kind === 'host'
        ? null
        : {
            key: 'switch',
            label: t('shell.menu.switchWorkspace'),
            icon: 'building',
            // Open after the menu has closed and handed focus back, so the dialog keeps it.
            onSelect: () => window.setTimeout(() => setSwitching(true), 0),
          },
    'shell.api-tokens': apiTokens
      ? {
          key: 'tokens',
          label: t('shell.menu.apiTokens'),
          icon: 'key-round',
          onSelect: () => navigation.navigate(API_TOKENS_ROUTE),
        }
      : null,
    // Kn-dev spec p10/14 R39, R50: offered to a holder of the permission, never while acting as someone.
    'shell.impersonate':
      holds(shell.permissions, IMPERSONATE_READ) && shell.principal.impersonation === undefined
        ? {
            key: 'impersonate',
            label: t('shell.menu.impersonate'),
            icon: 'user-round',
            // Open after the menu has closed and handed focus back, so the dialog keeps it.
            onSelect: () => window.setTimeout(() => setImpersonating(true), 0),
          }
        : null,
    // Kn-dev spec p8/27 R20: the member's own profile; the web draws it, Apple ignores the action.
    'shell.profile': {
      key: 'profile',
      label: t('shell.menu.profile'),
      icon: 'user-round',
      // Open after the menu has closed and handed focus back, so the dialog keeps it.
      onSelect: () => window.setTimeout(() => setProfile(true), 0),
    },
    'shell.sign-out': { key: 'sign-out', label: t('auth.signOut'), icon: 'log-out', onSelect: shell.signOut },
  };

  const setupItem: MenuItem | null =
    setupFallback === null || rows.some((row) => row.route === setupFallback)
      ? null
      : {
          key: 'setup',
          label: t('shell.menu.setup'),
          icon: 'settings',
          testId: 'user-menu-setup',
          onSelect: () => navigation.navigate(setupFallback),
        };
  const items = rows.flatMap((row): MenuItem[] => {
    const icon = row.icon === undefined ? {} : { icon: row.icon };
    if (setupItem !== null && row.action === 'shell.sign-out') {
      const action = actions['shell.sign-out'];
      return action ? [setupItem, { ...action, key: row.key, testId: `user-menu-${row.key}`, ...icon }] : [setupItem];
    }
    if (row.route !== undefined) {
      const { route, params, query } = row;
      return [
        {
          key: row.key,
          label: row.label ?? row.key,
          ...icon,
          testId: `user-menu-${row.key}`,
          onSelect: () => navigation.navigate(route, params, { query }),
        },
      ];
    }
    const action = row.action === undefined ? null : (actions[row.action] ?? null);
    return action === null ? [] : [{ ...action, key: row.key, testId: `user-menu-${row.key}`, ...icon }];
  });
  // The radio groups, in the order of their rows, after the items.
  const groups = rows.flatMap((row): ReactNode[] => {
    if (row.action === 'shell.switch-assignment') {
      return assignments.length > 1
        ? [
            <MenuChoice
              key={row.key}
              label={t('shell.menu.whereYouWork')}
              value={active ?? ''}
              values={[...bounded.shown.map((assignment) => assignment.id), ...(bounded.more ? [ALL_PLACES] : [])]}
              onChoose={chooseAssignment}
              option={(id) => {
                if (id === ALL_PLACES) {
                  return { label: t('shell.assignment.all'), testId: 'assignment-all' };
                }
                const assignment = bounded.shown.find((candidate) => candidate.id === id);
                return {
                  label: t('shell.menu.assignment', {
                    node: assignment?.node ?? '',
                    profile: assignment?.profile ?? '',
                  }),
                  testId: `assignment-${id}`,
                };
              }}
            />,
          ]
        : [];
    }
    if (row.action === 'shell.theme-mode') {
      return [
        <MenuChoice
          key={row.key}
          label={t('shell.menu.theme')}
          value={look.mode}
          values={THEME_MODES}
          onChoose={look.chooseMode}
          option={(value) => ({ label: t(`shell.theme.${value}`), testId: `theme-mode-${value}` })}
        />,
      ];
    }
    if (row.action === 'shell.density') {
      return [
        <MenuChoice
          key={row.key}
          label={t('shell.menu.density')}
          value={look.density}
          values={DENSITIES}
          onChoose={look.chooseDensity}
          option={(value) => ({ label: t(`shell.density.${value}`), testId: `density-${value}` })}
        />,
      ];
    }
    return [];
  });

  if (frame?.covered === true) {
    return null;
  }
  return (
    <>
      <Menu
        testId="user-menu"
        align={frame === null || frame.place === 'bar' ? 'end' : 'start'}
        items={items}
        trigger={
          // Named by its text, `who` (WCAG 2.5.3 Label in Name: an aria-label without the avatar's
          // visible initials fails axe's label-content-name-mismatch). The avatar repeats it, so
          // assistive technology skips it; in the rail and the top bar the name stays for them only.
          <Button
            variant="ghost"
            size="sm"
            testId="user-menu-button"
            title={who}
            className={iconOnly ? 'px-1' : 'justify-start px-1.5'}
          >
            <span aria-hidden className="contents">
              <Avatar name={who} className="size-7" />
            </span>
            <span className={iconOnly ? 'sr-only' : 'truncate'}>{who}</span>
          </Button>
        }
      >
        {groups}
      </Menu>
      <WorkspaceSwitcher open={switching} onOpenChange={setSwitching} />
      <StartImpersonationDialog open={impersonating} onOpenChange={setImpersonating} />
      <ProfileDialog open={profile} onOpenChange={setProfile} />
      <AssignmentDialog open={allPlaces} onOpenChange={setAllPlaces} assignments={assignments} />
    </>
  );
}

/** One labelled radio group of the menu; a value outside `values` changes nothing. */
function MenuChoice<V extends string>({
  label,
  value,
  values,
  onChoose,
  option,
}: {
  readonly label: string;
  readonly value: V;
  readonly values: readonly V[];
  readonly onChoose: (value: V) => void;
  readonly option: (value: V) => { readonly label: string; readonly testId: string };
}): ReactNode {
  return (
    <>
      <MenuSeparator />
      <MenuLabel>{label}</MenuLabel>
      <MenuRadioGroup
        value={value}
        onValueChange={(next) => {
          const chosen = values.find((candidate) => candidate === next);
          if (chosen !== undefined) {
            onChoose(chosen);
          }
        }}
        options={values.map((candidate) => ({ value: candidate, ...option(candidate) }))}
      />
    </>
  );
}
