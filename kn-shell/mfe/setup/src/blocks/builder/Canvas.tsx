// The stage and its Outline (spec p2/35 R4, R25, R36). The stage is the runtime's own page, drawn
// by the shared core over the draft (`Preview`): the builder holds no renderer of its own. The
// Outline is `@kn/blocks/design`'s, as the report builder's is (kn-dev spec p8/45 R14); what this
// builder adds to a row is the mark of a problem and the upgrade of a node the catalog has outgrown.
import { type BuilderNode, Outline as DesignOutline, type OutlineExtras, type OutlineTestIds } from '@kn/blocks/design';
import { Badge, useT } from '@kn/ui';
import { type ReactNode, useMemo } from 'react';
import { useBuilder, useBuilderStore } from './context.tsx';
import { isKnown, stageHost } from './edits.ts';
import { nodesOf } from './model.ts';
import { Preview } from './Preview.tsx';
import type { BuilderState } from './store.ts';
import { UpgradeButton } from './Upgrade.tsx';

/** The nodes an error points at, found once for a check's answer and not once for each row. */
const wrongNodes = (() => {
  let last: { readonly of: BuilderState; readonly found: ReadonlySet<string> } | null = null;
  return (state: BuilderState): ReadonlySet<string> => {
    if (last?.of.diagnostics !== state.diagnostics || last.of.view.definition !== state.view.definition) {
      const errors = state.diagnostics.filter((item) => item.severity === 'error');
      const pointers = errors.map((item) => item.pointer);
      last = { of: state, found: nodesOf(state.view.definition, pointers) };
    }
    return last.found;
  };
})();

function Problem({ node }: { readonly node: BuilderNode }): ReactNode {
  const t = useT();
  const wrong = useBuilder((state) => wrongNodes(state).has(node.id));
  return wrong ? <Badge tone="danger">{t('core.builder.hasError')}</Badge> : null;
}

function Upgrade({ node }: { readonly node: BuilderNode }): ReactNode {
  const store = useBuilderStore();
  return node.kind === 'component' && !isKnown(store, node) ? <UpgradeButton node={node} /> : null;
}

const EXTRAS: OutlineExtras = { Mark: Problem, Beside: Upgrade };
const TEST_IDS: OutlineTestIds = {
  list: 'builder-outline',
  row: (id) => `builder-node-${id}`,
  menu: 'builder-outline-menu',
};

/** The node tree by name, the author's other way to select and drop (R4). */
export function Outline(): ReactNode {
  const t = useT();
  const store = useBuilderStore();
  const host = useMemo(() => stageHost(store, t), [store, t]);
  return (
    <DesignOutline
      host={host}
      label={t('core.flows.outlineToggle')}
      empty={t('core.builder.outlineEmpty')}
      testIds={TEST_IDS}
      extras={EXTRAS}
      className="layout-outline"
    />
  );
}

export function Canvas(): ReactNode {
  const previewing = useBuilder((state) => state.previewing);
  return (
    <>
      <Preview designing={!previewing} />
      {!previewing && <Outline />}
    </>
  );
}
