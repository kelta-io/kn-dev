// The user menu (spec p1/11 → Workspaces; R14, R15, R31; spec p2/22 → Regions): the `user` row's
// items, filtered for the caller by the manifest. An action is shell mechanism: API tokens shows
// when its route exists and `pat.self-service-enabled` is on, or the caller holds a token
// (kn-dev spec p2/01); `shell.theme-mode` and `shell.density` are radio groups whose choice
// applies at once and is written as the caller's own value (kn-dev spec p2/23 → Shell, R2, R7).
// `shell.switch-assignment` is a radio group of the caller's live assignments, shown only with more
// than one, the active one checked; a choice switches this sign-in (kn-dev spec p9/02 C16).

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
  toast,
  useT,
} from '@kn/ui';
import { useQuery } from '@tanstack/react-query';
import { type ReactNode, useState } from 'react';
import { currentMount } from '../boot/mount.ts';
import { useShellNavigation } from '../router/navigation.ts';
import { useShell } from '../shell/context.tsx';
import { DENSITIES } from '../theme/apply.ts';
import { useTheme } from '../theme/provider.tsx';
import { useRegionItems } from './MenuItems.tsx';
import { WorkspaceSwitcher } from './WorkspaceSwitcher.tsx';

const API_TOKENS_ROUTE = 'core.account.tokens';

/**
 * A `user` row with its action as a string: `@kn/sdk`'s generated enum does not name
 * `shell.switch-assignment` until kn-protocol's `ui-menu-items.v1` does (kn-dev spec p9/02 C16).
 */
type MenuRow = Omit<UiMenuItems[number], 'action'> & { readonly action?: string };

/** One of the caller's live assignments, as `GET /api/me/org-assignments` names it (R27). */
export interface AssignmentChoice {
  readonly id: string;
  readonly node: string;
  readonly profile: string;
}

interface Resource {
  readonly type?: unknown;
  readonly id?: unknown;
  readonly attributes?: Readonly<Record<string, unknown>>;
  readonly relationships?: Readonly<
    Record<string, { readonly data?: { readonly type?: unknown; readonly id?: unknown } | null }>
  >;
}

/** The list's rows with their node's and profile's names from `included`; a row without both is left out. */
export function assignmentChoices(document: {
  readonly data?: readonly Resource[];
  readonly included?: readonly Resource[];
}): AssignmentChoice[] {
  const included = document.included ?? [];
  const nameOf = (
    relationship: { readonly data?: { readonly type?: unknown; readonly id?: unknown } | null } | undefined,
  ) => {
    const target = relationship?.data;
    const found = included.find((resource) => resource.type === target?.type && resource.id === target?.id);
    const name = found?.attributes?.name;
    return typeof name === 'string' ? name : null;
  };
  return (document.data ?? []).flatMap((row): AssignmentChoice[] => {
    const node = nameOf(row.relationships?.orgNode);
    const profile = nameOf(row.relationships?.profile);
    return typeof row.id === 'string' && node !== null && profile !== null ? [{ id: row.id, node, profile }] : [];
  });
}

/** The caller's live assignments, read only when the menu has the switch row. */
function useAssignments(enabled: boolean): readonly AssignmentChoice[] {
  const api = useApi();
  const listed = useQuery({
    queryKey: ['org-assignments', 'me'],
    queryFn: async () => {
      const answer = await api.get<Parameters<typeof assignmentChoices>[0]>('/api/me/org-assignments', {
        query: { include: 'orgNode,profile' },
      });
      return assignmentChoices(answer.data);
    },
    enabled,
  });
  return listed.data ?? [];
}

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
  const who = shell.email ?? shell.workspace.name;
  const apiTokens = useApiTokensEntry();

  const rows: readonly MenuRow[] = useRegionItems('user', area);
  const assignments = useAssignments(rows.some((row) => row.action === 'shell.switch-assignment'));
  const chooseAssignment = (id: string): void => {
    if (id === shell.principal.orgAssignmentId) {
      return;
    }
    void shell.switchAssignment(id).then((outcome) => {
      if (outcome.kind === 'invalid-target') {
        toast(t('shell.assignment.invalid'), 'danger');
      } else if (outcome.kind === 'failed') {
        toast(t('shell.assignment.failed'), 'danger');
      }
    });
  };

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
    'shell.sign-out': { key: 'sign-out', label: t('auth.signOut'), icon: 'log-out', onSelect: shell.signOut },
  };

  const items = rows.flatMap((row): MenuItem[] => {
    const icon = row.icon === undefined ? {} : { icon: row.icon };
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
              value={shell.principal.orgAssignmentId ?? ''}
              values={assignments.map((assignment) => assignment.id)}
              onChoose={chooseAssignment}
              option={(id) => {
                const assignment = assignments.find((candidate) => candidate.id === id);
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

  return (
    <>
      <Menu
        testId="user-menu"
        items={items}
        trigger={
          // Named by its text, `who` (WCAG 2.5.3 Label in Name: an aria-label without the avatar's
          // visible initials fails axe's label-content-name-mismatch). The avatar repeats it, so
          // assistive technology skips it; on a narrow screen the name stays for them only.
          <Button variant="ghost" size="sm" testId="user-menu-button">
            <span aria-hidden className="contents">
              <Avatar name={who} className="size-7" />
            </span>
            <span className="sr-only">{who}</span>
          </Button>
        }
      >
        {groups}
      </Menu>
      <WorkspaceSwitcher open={switching} onOpenChange={setSwitching} />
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
