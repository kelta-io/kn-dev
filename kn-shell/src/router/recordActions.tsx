// The record actions a page adds to the blocks provider: a bundled row's own (`build.tsx`), or the
// ones a setup view's props name (`pages/viewBlocks.ts`, kn-dev spec p2/41), so `kn.record-detail`
// finds each by its key in `useBlocks().recordActions`.
import { type BlocksContextValue, BlocksProvider, type RecordAction, useBlocks } from '@kn/blocks';
import type { ReactNode } from 'react';

/** `children` with `actions` added to the provider's record actions; none adds no provider. */
export function WithRecordActions({
  actions,
  children,
}: {
  readonly actions: Readonly<Record<string, RecordAction>>;
  readonly children: ReactNode;
}): ReactNode {
  const blocks: BlocksContextValue = useBlocks();
  if (Object.keys(actions).length === 0) {
    return children;
  }
  return (
    <BlocksProvider
      navigation={blocks.navigation}
      permissions={blocks.permissions}
      recordActions={{ ...blocks.recordActions, ...actions }}
      fallbacks={blocks.fallbacks}
      settings={blocks.settings}
      userId={blocks.userId}
      realtime={blocks.realtime}
    >
      {children}
    </BlocksProvider>
  );
}
