// The app chrome's New button (kn-dev spec p8/27 R11, R12): collections that opted in with
// `inNewMenu`, that the caller may create in (`objectPermissions.canCreate`, a missing entry
// allows as everywhere), by display name; a choice opens `core.app.record-new`. The list is the
// shell's cached `/api/collections` read, live on `collections` frames: no other request. No entry,
// no button.
import { Button, Icon, Menu, type MenuItem, useT } from '@kn/ui';
import type { ReactNode } from 'react';
import { useShellNavigation } from '../router/navigation.ts';
import { useCollections } from '../shell/collections.ts';
import { useShell } from '../shell/context.tsx';

const NEW_ROUTE = 'core.app.record-new';

/** The collections the New menu offers, in display-name order. */
export function useNewMenuEntries(): readonly { readonly name: string; readonly label: string }[] {
  const { permissions } = useShell();
  const navigation = useShellNavigation();
  const collections = useCollections('app');
  if (!navigation.has(NEW_ROUTE)) {
    return [];
  }
  return (collections.data ?? [])
    .filter((collection) => collection.inNewMenu && permissions.objectPermissions[collection.name]?.canCreate !== false)
    .map((collection) => ({ name: collection.name, label: collection.displayName }));
}

export function NewMenu(): ReactNode {
  const t = useT();
  const navigation = useShellNavigation();
  const entries = useNewMenuEntries();
  if (entries.length === 0) {
    return null;
  }
  const items: MenuItem[] = entries.map((entry) => ({
    key: entry.name,
    label: entry.label,
    testId: `new-menu-${entry.name}`,
    onSelect: () => navigation.navigate(NEW_ROUTE, { collection: entry.name }),
  }));
  return (
    <Menu
      testId="new-menu"
      items={items}
      trigger={
        <Button variant="secondary" size="sm" testId="new-menu-button" aria-label={t('shell.new.menu')}>
          <Icon name="plus" />
          <span className="max-sm:sr-only">{t('shell.new.label')}</span>
        </Button>
      }
    />
  );
}
