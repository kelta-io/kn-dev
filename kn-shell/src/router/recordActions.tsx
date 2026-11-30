// The record actions a page adds to the blocks provider: a bundled row's own (`build.tsx`) and the
// ones a setup view's props name (`pages/viewBlocks.ts`, kn-dev spec p2/41), so `kn.record-detail`
// finds each by its key in `useBlocks().recordActions`. Every action is first-party: module code
// UI is retired (kn-dev spec p4/16 C15), so a key no first-party source holds is left out.
import { type BlocksContextValue, BlocksProvider, type RecordAction, useBlocks } from '@kn/blocks';
import { type ReactNode, useMemo } from 'react';

/** `children` with `actions` added to the provider's record actions, under the same provider with or without them. */
export function WithRecordActions({
  actions,
  children,
}: {
  readonly actions: Readonly<Record<string, RecordAction>>;
  readonly children: ReactNode;
}): ReactNode {
  const blocks: BlocksContextValue = useBlocks();
  const held = useMemo(
    () => (Object.keys(actions).length === 0 ? blocks.recordActions : { ...blocks.recordActions, ...actions }),
    [blocks.recordActions, actions],
  );
  // Always the provider: a setup view's actions load after it renders, and a changed wrapper
  // would remount the view under it, reopening its session.
  return (
    <BlocksProvider
      navigation={blocks.navigation}
      permissions={blocks.permissions}
      recordActions={held}
      fallbacks={blocks.fallbacks}
      settings={blocks.settings}
      userId={blocks.userId}
      realtime={blocks.realtime}
      moduleRoutes={blocks.moduleRoutes}
      files={blocks.files}
    >
      {children}
    </BlocksProvider>
  );
}
