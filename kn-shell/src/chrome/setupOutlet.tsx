// The setup chrome's outlet (kn-dev spec p2/41 → The setup chrome): the router's page in the `main`
// landmark, then the `shell.overlay` rows of area `setup`. The `kn.outlet` block renders it through
// `@kn/shell-api`. Inside the setup host it registers, so the host can mount the fallback frame
// when a chrome view committed with no outlet, or with more than one (a SQL edit the validator
// never saw, or a hidden outlet).
//
// A tenant whose configuration comes from git (kn-dev spec p2/37 R18) gets a banner above the page,
// and under `block` the page is read-only: its form controls sit in a disabled fieldset. That is
// presentation; the server's managed-by-git hook refuses the writes.
import { useT } from '@kn/ui';
import { createContext, type ReactNode, useContext, useLayoutEffect } from 'react';
import { Outlet } from 'react-router';
import type { ManagedByGit } from '../boot/loads.ts';
import { useShell } from '../shell/context.tsx';
import { ChromeSlots } from '../slots/slots.tsx';

export interface OutletRegistry {
  /** Counts one mounted outlet; the returned function uncounts it. */
  register(): () => void;
  count(): number;
}

export function createOutletRegistry(): OutletRegistry {
  let mounted = 0;
  return {
    register: () => {
      mounted += 1;
      return () => {
        mounted -= 1;
      };
    },
    count: () => mounted,
  };
}

export const OutletRegistryContext = createContext<OutletRegistry | null>(null);

/** The managed-by-git banner: `role="status"`, nothing when the mode is `off`. */
export function ManagedByGitBanner({ mode }: { readonly mode: ManagedByGit }): ReactNode {
  const t = useT();
  if (mode === 'off') {
    return null;
  }
  return (
    <div
      data-testid="managed-by-git-banner"
      data-mode={mode}
      role="status"
      className="border-border border-b bg-muted px-4 py-2 text-fg text-sm"
    >
      {t(mode === 'block' ? 'shell.managedByGit.block' : 'shell.managedByGit.warn')}
    </div>
  );
}

export const PreviewOutletContext = createContext(false);

export function ChromeOutlet(): ReactNode {
  const preview = useContext(PreviewOutletContext);
  return preview ? <main /> : <RouterOutlet />;
}

function RouterOutlet(): ReactNode {
  const registry = useContext(OutletRegistryContext);
  const { managedByGit } = useShell();
  useLayoutEffect(() => registry?.register(), [registry]);
  return (
    <>
      <main id="main" tabIndex={-1} className="min-w-0 flex-1 outline-none">
        <ManagedByGitBanner mode={managedByGit} />
        <fieldset data-testid="setup-page" disabled={managedByGit === 'block'} className="m-0 min-w-0 border-0 p-6">
          <Outlet />
        </fieldset>
      </main>
      <ChromeSlots slot="shell.overlay" area="setup" />
    </>
  );
}
