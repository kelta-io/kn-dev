/** The providers around the button in `module-route-button.test.ts` (test only). */
import type { ApiClient } from '@kn/sdk';
import { I18nProvider, type Messages } from '@kn/ui';
import type { ReactNode } from 'react';
import type { BlocksNavigation } from '../context.tsx';
import type { FakeServer } from '../testing/fakeServer.ts';
import { FakeBlocks } from '../testing/harness.tsx';
import { ModuleRouteButton, type ModuleRouteButtonProps } from './ModuleRouteButton.tsx';
import type { ModuleRouteRef } from './redirect.ts';

export interface MountedProps {
  readonly server: FakeServer;
  readonly client: ApiClient;
  readonly messages: Messages;
  readonly routes: readonly ModuleRouteRef[];
  readonly openExternal: BlocksNavigation['openExternal'];
  readonly props: ModuleRouteButtonProps;
}

export function Mounted({ server, client, messages, routes, openExternal, props }: MountedProps): ReactNode {
  return (
    <I18nProvider messages={messages}>
      <FakeBlocks
        server={{ ...server, client }}
        navigation={{ href: () => '#', navigate: () => {}, openExternal }}
        moduleRoutes={routes}
      >
        <ModuleRouteButton {...props} />
      </FakeBlocks>
    </I18nProvider>
  );
}
