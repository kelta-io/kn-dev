import { type BlocksContextValue, BlocksProvider, NO_FILES, type RecordAction, useBlocks } from '@kn/blocks';
import { render } from '@testing-library/react';
import { expect, it } from 'vitest';
import { MemoryStorage, SLUG } from '../testing/fakes.ts';
import { shellEditing } from './editing.tsx';
import { WithRecordActions } from './recordActions.tsx';

// Every view renders under this wrapper, so what it dropped no view had: kept drafts, the list
// density and the filters by the person's own node.
const seen: BlocksContextValue[] = [];

function Probe(): null {
  seen.push(useBlocks());
  return null;
}

it("adds a page's actions and hands on everything else the host gives", () => {
  const own = {} as RecordAction;
  const added = {} as RecordAction;
  const host = {
    navigation: { href: () => '/', navigate: () => undefined } as unknown as BlocksContextValue['navigation'],
    permissions: {} as BlocksContextValue['permissions'],
    fallbacks: {} as BlocksContextValue['fallbacks'],
    settings: { 'ui.test': 1 },
    userId: 'u1',
    orgNodeId: 'n1',
    realtime: { hold: () => () => undefined } as unknown as NonNullable<BlocksContextValue['realtime']>,
    moduleRoutes: [],
    files: NO_FILES,
    density: { current: 'compact', choose: () => undefined } as unknown as NonNullable<BlocksContextValue['density']>,
    editing: shellEditing(SLUG, new MemoryStorage()),
  };
  render(
    <BlocksProvider {...host} recordActions={{ own }}>
      <Probe />
      <WithRecordActions actions={{ added }}>
        <Probe />
      </WithRecordActions>
    </BlocksProvider>,
  );
  const [outside, inside] = seen;
  expect(outside).toMatchObject(host);
  expect(inside).toEqual({ ...outside, recordActions: { own, added } });
});
