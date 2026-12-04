/**
 * The default record page as a view (spec p2/34, kn-dev spec ops/ui-ledger R23): what a collection
 * gets without a record page of its own, and the page builder's start.
 */
import type { CollectionSchema, ViewDefinition, ViewDefinitionComponentNode } from '@kn/sdk';
import { describe, expect, it } from 'vitest';
import { defaultRecordView, highlightFieldsOf, MAX_HIGHLIGHTS, stageFieldOf } from './record-view.ts';
import { DEALS, TASKS } from './testing/fixtures.ts';
import { catalogProblems, structureProblems } from './view-runtime/check.ts';
import { createViewRegistry, VIEW_COMPONENT_KEYS } from './view-runtime/registry.tsx';

const registry = createViewRegistry();
const contractOf = (key: string) => registry.get(key);

const STAGED: CollectionSchema = {
  ...DEALS,
  fields: DEALS.fields.map((field) =>
    field.name === 'stage' ? { ...field, picklist: { ...field.picklist, values: [], stage: true } } : field,
  ),
  relatedLists: [
    { collection: 'tasks', displayName: 'Tasks', field: 'deal' },
    { collection: 'notes', field: 'deal' },
  ],
};

type Node = ViewDefinitionComponentNode;

function root(definition: ViewDefinition): Node {
  return definition.nodes[0] as Node;
}

function slot(node: Node, name: string): Node[] {
  return (node.slots[name] ?? []) as Node[];
}

function walk(nodes: ViewDefinition['nodes']): string[] {
  return nodes.flatMap((item) => {
    const component = item as Node;
    return [component.type, ...Object.values(component.slots).flatMap(walk)];
  });
}

describe('defaultRecordView', () => {
  it('default view has stage path, tabs with counts and the side column', () => {
    const definition = defaultRecordView(STAGED);
    expect(structureProblems(definition)).toEqual([]);
    expect(catalogProblems(definition, contractOf)).toEqual([]);
    expect(walk(definition.nodes).every((key) => VIEW_COMPONENT_KEYS.includes(key))).toBe(true);
    const detail = root(definition);
    expect(detail.type).toBe('kn.record-detail');
    expect(detail.props).toEqual({ collection: 'deals', id: { $route: 'id' } });

    // The header: the stage field's badge and the key fields, then the stage path.
    const [header, stage] = slot(detail, 'header');
    expect(header?.type).toBe('kn.record-header');
    expect(header?.props).toEqual({ statusField: 'stage', highlightFields: ['amount', 'dueAt', 'coverUrl'] });
    expect(stage?.type).toBe('kn.stage-path');
    expect(stage?.props).toEqual({ field: 'stage' });

    // Details is the body (the detail's first tab); every other tab is a related list with its count.
    const fields = slot(slot(detail, 'body')[0] as Node, 'children').map((field) => field.props.field);
    expect(fields).toEqual(['title', 'amount', 'stage', 'dueAt', 'coverUrl']);
    const tabs = slot(detail, 'tabs');
    expect(tabs.map((tab) => [tab.type, tab.props.title])).toEqual([
      ['kn.record-section', 'Tasks'],
      ['kn.record-section', 'notes'],
    ]);
    expect(tabs[0]?.props.count).toEqual({ $source: 'related0', path: ['data', 'attributes', 'total'] });
    expect(slot(tabs[1] as Node, 'children')[0]?.props).toEqual({ collection: 'notes', field: 'deal' });
    expect(definition.sources).toEqual({
      related0: { kind: 'aggregate', collection: 'tasks', filter: { deal: { eq: { $route: 'id' } } } },
      related1: { kind: 'aggregate', collection: 'notes', filter: { deal: { eq: { $route: 'id' } } } },
    });

    // The side column: the related counts, the record's activity and its record info.
    const rail = slot(detail, 'rail');
    expect(rail.map((item) => item.type)).toEqual(['kn.stat', 'kn.stat', 'kn.accordion', 'kn.card']);
    expect(rail[0]?.props).toEqual({
      label: 'Tasks',
      value: { $source: 'related0', path: ['data', 'attributes', 'total'] },
      format: { kind: 'integer' },
    });
    // The activity is collapsed: its timeline reads only once opened.
    const activity = slot(rail[2] as Node, 'items')[0] as Node;
    expect(activity.props.defaultOpen).toBeUndefined();
    expect(slot(activity, 'children')[0]?.props).toEqual({ activity: true });
    const info = slot(slot(rail[3] as Node, 'children')[0] as Node, 'children').map((field) => field.props.field);
    expect(info).toEqual(['createdAt', 'createdBy', 'updatedAt', 'updatedBy']);
  });

  it('a collection without a stage field has no status badge and no stage path', () => {
    const definition = defaultRecordView(TASKS);
    expect(catalogProblems(definition, contractOf)).toEqual([]);
    const header = slot(root(definition), 'header');
    expect(header.map((node) => node.type)).toEqual(['kn.record-header']);
    expect(header[0]?.props.statusField).toBeUndefined();
    // Long text and JSON stay in Details; the title is the h1, never a key field.
    expect(header[0]?.props.highlightFields).toEqual(['estimate', 'budget', 'done', 'dueOn', 'remindAt', 'owner']);
    expect(slot(root(definition), 'tabs')).toEqual([]);
    expect(definition.sources).toEqual({});
  });

  it("a generated body leaves Details to the detail's own field list", () => {
    const definition = defaultRecordView(STAGED, { body: 'generated' });
    expect(catalogProblems(definition, contractOf)).toEqual([]);
    const detail = root(definition);
    expect(detail.slots.body).toBeUndefined();
    // The rest of the page is the same.
    const placed = defaultRecordView(STAGED);
    for (const name of ['header', 'tabs', 'rail']) {
      expect(detail.slots[name]).toEqual(root(placed).slots[name]);
    }
    expect(definition.sources).toEqual(placed.sources);
  });

  it('places every field once', () => {
    const definition = defaultRecordView(STAGED);
    const placed =
      JSON.stringify(definition).match(
        /"type":"kn.record-field","componentVersion":"[^"]+","props":\{"field":"[^"]+"/g,
      ) ?? [];
    expect(placed.length).toBe(STAGED.fields.length);
  });

  it('a picklist is the stage only when marked', () => {
    expect(stageFieldOf(DEALS)).toBeUndefined();
    expect(stageFieldOf(STAGED)?.name).toBe('stage');
    expect(highlightFieldsOf(TASKS).length).toBeLessThanOrEqual(MAX_HIGHLIGHTS);
  });
});
