// The setup bundle's `setup` chrome (kn-dev spec p2/41 → The setup chrome): a host. The shell's
// setup host reads the copy catalog and the view `core.chrome.setup`, whose blocks (`src/chrome/`)
// arrange the header, sidebar and outlet, and falls back to a compiled frame. This expose keeps
// what is the bundle's own: the hub's recent list (spec p2/09a R3) and its default messages, which
// the data catalog overwrites.
import { useRouteTable } from '@kn/shell-api';
import { SetupHost, useLocalStorage, useMessages } from '@kn/shell-api/setup';
import { type ReactNode, useEffect } from 'react';
import { SETUP_MESSAGES } from './i18n.ts';
import { recordSetupVisit } from './shortcuts.ts';

/** Moves the current setup entry (a row with a `setupCategory`) to the front of the recent list. */
function useRecordVisit(): void {
  const storage = useLocalStorage();
  const row = useRouteTable().current;
  const name = row !== undefined && row.setupCategory !== null ? row.name : null;
  useEffect(() => {
    if (name !== null) {
      recordSetupVisit(storage, name);
    }
  }, [name, storage]);
}

export function SetupChrome(): ReactNode {
  useMessages(SETUP_MESSAGES);
  useRecordVisit();
  return <SetupHost />;
}
