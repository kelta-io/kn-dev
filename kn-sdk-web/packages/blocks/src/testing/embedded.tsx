/**
 * A page's embedded reports drawn from one recorded session (kn-dev spec p11/07): a runtime whose every
 * `open` answers the fixture's tree, over the story core's pure functions. `opened` lists the targets.
 */
import type { CoreRuntime, OpenTarget } from '@kn/ui-core';
import { type ReactNode, useContext, useMemo } from 'react';
import { CoreRuntimeContext } from '../view-runtime/runtime.ts';
import { fixtureTree } from './reportFixture.ts';
import { StoryCore } from './StoryCore.tsx';

interface EmbeddedProps {
  readonly fixture: unknown;
  readonly steps?: number;
  readonly opened?: OpenTarget[];
  readonly events?: unknown[];
  readonly children: ReactNode;
}

function FromFixture({ fixture, steps, opened, events, children }: EmbeddedProps): ReactNode {
  const core = useContext(CoreRuntimeContext);
  const runtime = useMemo(() => {
    if (core === null) return null;
    return Object.assign(Object.create(core) as CoreRuntime, {
      open: (target: OpenTarget) => {
        opened?.push(target);
        return { session: 's1', store: fixtureTree(fixture, steps) };
      },
      event: (_session: string, node: string, name: string, payload?: unknown) => events?.push([node, name, payload]),
      close: () => {},
      resize: () => {},
      onInert: () => () => {},
      onRouteQuery: () => () => {},
    });
  }, [core, fixture, steps, opened, events]);
  return <CoreRuntimeContext.Provider value={runtime}>{children}</CoreRuntimeContext.Provider>;
}

export function EmbeddedCore(props: EmbeddedProps): ReactNode {
  return (
    <StoryCore>
      <FromFixture {...props} />
    </StoryCore>
  );
}
