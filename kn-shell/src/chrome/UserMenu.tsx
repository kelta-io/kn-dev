// The user menu (spec p1/11 → Workspaces; R14, R15, R31): switch workspace, change password
// (when its route exists), API tokens (kn-dev spec p2/01: when its route exists and
// `pat.self-service-enabled` is on, or the caller holds a token), Setup (when the caller's table has `core.setup`) or Back to app, Sign out, and the theme.

import { useApi } from '@kn/sdk/react';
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
import { useShellNavigation } from '../router/navigation.ts';
import { useShell } from '../shell/context.tsx';
import { useThemeMode } from '../theme/mode.ts';
import { WorkspaceSwitcher } from './WorkspaceSwitcher.tsx';

const API_TOKENS_ROUTE = 'core.account.tokens';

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

export function UserMenu({ area }: { readonly area: 'app' | 'setup' }): ReactNode {
  const t = useT();
  const shell = useShell();
  const navigation = useShellNavigation();
  const [mode, setMode] = useThemeMode();
  const [switching, setSwitching] = useState(false);
  const who = shell.email ?? shell.workspace.name;
  const apiTokens = useApiTokensEntry();

  const items: MenuItem[] = [
    {
      key: 'switch',
      label: t('shell.menu.switchWorkspace'),
      icon: 'building',
      testId: 'switch-workspace-trigger',
      // Open after the menu has closed and handed focus back, so the dialog keeps it.
      onSelect: () => window.setTimeout(() => setSwitching(true), 0),
    },
  ];
  if (navigation.has('core.account.password')) {
    items.push({
      key: 'password',
      label: t('shell.menu.changePassword'),
      icon: 'key',
      testId: 'change-password-menu-item',
      onSelect: () => navigation.navigate('core.account.password'),
    });
  }
  // The server sends `core.setup` only to a caller who may open it (spec p2/09a R4).
  if (apiTokens) {
    items.push({
      key: 'api-tokens',
      label: t('shell.menu.apiTokens'),
      icon: 'key',
      testId: 'api-tokens-menu-item',
      onSelect: () => navigation.navigate(API_TOKENS_ROUTE),
    });
  }
  if (area === 'app' && navigation.has('core.setup')) {
    items.push({
      key: 'setup',
      label: t('shell.menu.setup'),
      icon: 'settings',
      testId: 'switch-to-setup',
      onSelect: () => navigation.navigate('core.setup'),
    });
  }
  if (area === 'setup' && navigation.has('core.app.home')) {
    items.push({
      key: 'app',
      label: t('shell.menu.backToApp'),
      icon: 'home',
      testId: 'back-to-app-menu',
      onSelect: () => navigation.navigate('core.app.home'),
    });
  }
  items.push({
    key: 'logout',
    label: t('auth.signOut'),
    icon: 'log-out',
    testId: 'logout-button',
    onSelect: shell.signOut,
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
            <span className="sr-only max-w-48 truncate sm:not-sr-only">{who}</span>
          </Button>
        }
      >
        <MenuSeparator />
        <MenuLabel>{t('shell.menu.theme')}</MenuLabel>
        <MenuRadioGroup
          value={mode}
          onValueChange={(value) => {
            const chosen = THEME_MODES.find((candidate) => candidate === value);
            if (chosen !== undefined) {
              setMode(chosen);
            }
          }}
          options={THEME_MODES.map((value) => ({ value, label: t(`shell.theme.${value}`), testId: `theme-${value}` }))}
        />
      </Menu>
      <WorkspaceSwitcher open={switching} onOpenChange={setSwitching} />
    </>
  );
}
