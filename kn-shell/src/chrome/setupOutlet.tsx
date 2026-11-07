// The setup chrome's outlet (kn-dev spec p2/41 → The setup chrome): the router's page in the `main`
// landmark, then the `shell.overlay` rows of area `setup`. The `kn.outlet` block renders it through
// `@kn/shell-api`. Inside the setup host it registers, so the host can mount the fallback frame
// when a chrome view committed with no outlet, or with more than one (a SQL edit the validator
// never saw, or a hidden outlet).
import { createContext, type ReactNode, useContext, useLayoutEffect } from 'react';
import { Outlet } from 'react-router';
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

export function ChromeOutlet(): ReactNode {
  const registry = useContext(OutletRegistryContext);
  useLayoutEffect(() => registry?.register(), [registry]);
  return (
    <>
      <main id="main" tabIndex={-1} className="min-w-0 flex-1 outline-none">
        <Outlet />
      </main>
      <ChromeSlots slot="shell.overlay" area="setup" />
    </>
  );
}
