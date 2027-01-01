// The stage's editing layer (spec p2/35 R29–R33) over this builder's store. The layer itself is
// `@kn/blocks/design`'s, which the report builder draws too (kn-dev spec p11/04 R24).
import { StageOverlay as Stage } from '@kn/blocks/design';
import { useT } from '@kn/ui';
import { type ReactNode, type RefObject, useMemo } from 'react';
import { useBuilderStore } from './context.tsx';
import { stageHost } from './edits.ts';

export function StageOverlay({ surface }: { readonly surface: RefObject<HTMLDivElement | null> }): ReactNode {
  const t = useT();
  const store = useBuilderStore();
  const host = useMemo(() => stageHost(store, t), [store, t]);
  return <Stage surface={surface} host={host} />;
}
