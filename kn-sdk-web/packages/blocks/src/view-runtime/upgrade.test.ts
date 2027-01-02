// Spec p2/29 → Upgrades: a component upgrade is previewed purely; the builder applies it.
import type { ViewDefinition, ViewDefinitionComponentNode, ViewDefinitionNode } from '@kn/sdk';
import { describe, expect, it } from 'vitest';
import { PACKAGED_UPGRADERS, previewViewUpgrade, type ViewUpgrader } from './upgrade.ts';
import { deepFreeze } from './values.ts';

const upgrader: ViewUpgrader = {
  from: { key: 'kn.section', major: 1 },
  to: { key: 'kn.section.v2', version: '2.0.0' },
  upgrade: (node) => ({ heading: node.props.title }),
};

function section(
  id: string,
  children: readonly ViewDefinitionNode[],
  extra: Partial<ViewDefinitionComponentNode> = {},
): ViewDefinitionComponentNode {
  return {
    kind: 'component',
    id,
    type: 'kn.section',
    componentVersion: '1.0.0',
    props: {},
    slots: { children: [...children] },
    events: {},
    ...extra,
  };
}

const text = (id: string, value: string): ViewDefinitionNode => ({ kind: 'text', id, value }) as ViewDefinitionNode;

describe('upgrades', () => {
  it('view_upgrader_is_pure', () => {
    const definition: ViewDefinition = deepFreeze({
      schemaVersion: 1,
      state: {},
      sources: {},
      actions: {},
      nodes: [
        section('outer', [section('inner', [text('t', 'x')], { props: { title: 'Inner' } })], {
          props: { title: 'Outer' },
        }),
      ],
    });
    const snapshot = JSON.stringify(definition);
    const first = previewViewUpgrade(definition, [upgrader]);
    const second = previewViewUpgrade(definition, [upgrader]);
    // Pure: the input is untouched, and the same input gives the same output.
    expect(JSON.stringify(definition)).toBe(snapshot);
    expect(second).toEqual(first);
    expect(first.upgraded).toEqual(['inner', 'outer']);
    const outer = first.definition.nodes[0] as ViewDefinitionComponentNode;
    expect(outer).toMatchObject({ type: 'kn.section.v2', componentVersion: '2.0.0', props: { heading: 'Outer' } });
  });

  it('an unrelated major is left alone', () => {
    const definition: ViewDefinition = {
      schemaVersion: 1,
      state: {},
      sources: {},
      actions: {},
      nodes: [section('a', [], { componentVersion: '2.0.0' })],
    };
    expect(previewViewUpgrade(definition, [upgrader]).upgraded).toEqual([]);
  });

  // Kn-dev spec p2/45 C5: the setup collection wizard's 1.x nodes take their new keys, props kept.
  it('kn.wizard@1 becomes kn.collection-wizard@1', () => {
    const step = section('basics', [text('t', 'x')], {
      type: 'kn.wizard-step',
      props: { title: 'Basics', requiresCreate: 'collections' },
    });
    const definition: ViewDefinition = {
      schemaVersion: 1,
      state: {},
      sources: {},
      actions: {},
      nodes: [
        {
          ...section('wizard', [], { type: 'kn.wizard', props: { submit: 'core.collections.create' } }),
          slots: { steps: [step] },
        },
        section('runtime', [], { type: 'kn.wizard', componentVersion: '2.0.0', props: { label: 'New' } }),
      ],
    };
    const { definition: next, upgraded } = previewViewUpgrade(definition, PACKAGED_UPGRADERS);
    expect(upgraded).toEqual(['basics', 'wizard']);
    const [wizard, runtime] = next.nodes as ViewDefinitionComponentNode[];
    expect(wizard).toMatchObject({
      type: 'kn.collection-wizard',
      componentVersion: '1.0.0',
      props: { submit: 'core.collections.create' },
    });
    expect(wizard?.slots.steps?.[0]).toMatchObject({
      type: 'kn.collection-wizard-step',
      componentVersion: '1.0.0',
      props: { title: 'Basics', requiresCreate: 'collections' },
    });
    // A runtime wizard (2.x) is not an old major.
    expect(runtime).toMatchObject({ type: 'kn.wizard', componentVersion: '2.0.0' });
  });
});
