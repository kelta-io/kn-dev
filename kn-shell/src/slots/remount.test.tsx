// A view under a host wrapper mounts once while its tree or its actions change: a remount reopens
// the view's core session, whose first answer has no nodes, which flips the wrapper back (the
// setup list views' "Loading the view" loop).

import type { RecordAction } from '@kn/blocks';
import { act, screen } from '@testing-library/react';
import { type ReactNode, useEffect, useState } from 'react';
import { beforeEach, describe, expect, it } from 'vitest';
import { WithRecordActions } from '../router/recordActions.tsx';
import { renderWithShell } from '../testing/shell.tsx';
import { ViewRouteSlots } from './slots.tsx';

const mounts = { count: 0 };
let change = (): void => undefined;

function Probe(): ReactNode {
  useEffect(() => {
    mounts.count += 1;
  }, []);
  return <p>view</p>;
}

function NoDialog(): ReactNode {
  return null;
}

const ACTION: RecordAction = { key: 'test.archive', labelKey: 'test.archive', Dialog: NoDialog };

function SlotsHost(): ReactNode {
  const [nodes, setNodes] = useState<readonly unknown[]>([]);
  change = () => setNodes([{ type: 'kn.record-list', props: { collection: 'accounts' } }]);
  return (
    <ViewRouteSlots nodes={nodes}>
      <Probe />
    </ViewRouteSlots>
  );
}

function ActionsHost(): ReactNode {
  const [actions, setActions] = useState<Readonly<Record<string, RecordAction>>>({});
  change = () => setActions({ [ACTION.key]: ACTION });
  return (
    <WithRecordActions actions={actions}>
      <Probe />
    </WithRecordActions>
  );
}

describe('host wrappers keep the view mounted', () => {
  beforeEach(() => {
    mounts.count = 0;
  });

  it('ViewRouteSlots: a tree that gains a record block', async () => {
    renderWithShell(<SlotsHost />);
    await screen.findByText('view');
    await act(async () => change());
    await screen.findByText('view');
    expect(mounts.count).toBe(1);
  });

  it('WithRecordActions: actions that load after the view renders', async () => {
    renderWithShell(<ActionsHost />);
    await screen.findByText('view');
    await act(async () => change());
    await screen.findByText('view');
    expect(mounts.count).toBe(1);
  });
});
