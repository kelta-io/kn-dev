// The view registry and the compiled table agree (kn-sdk-web CLAUDE.md: a new `view` component
// needs its descriptor placement, an implementation in `registry.tsx` and `pnpm run catalog`).
import { describe, expect, it } from 'vitest';
import { createViewRegistry, VIEW_COMPONENT_KEYS } from './registry.tsx';

describe('the view registry', () => {
  it('every compiled key has an implementation, and no other key resolves', () => {
    const registry = createViewRegistry();
    expect([...registry.keys()].sort()).toEqual([...VIEW_COMPONENT_KEYS].sort());
    expect([...registry.keys()].sort()).toEqual(
      [
        'kn.action-button',
        'kn.button',
        'kn.chart',
        'kn.choice-input',
        'kn.data-table',
        'kn.date-range-input',
        'kn.empty-state',
        'kn.favorite-toggle',
        'kn.grid',
        'kn.html-document',
        'kn.interval-tree',
        'kn.menu-tree',
        'kn.module-route-button',
        'kn.page',
        'kn.page-header',
        'kn.property-list',
        'kn.record-control',
        'kn.record-detail',
        'kn.record-field',
        'kn.record-form',
        'kn.record-header',
        'kn.record-input',
        'kn.record-list',
        'kn.record-section',
        'kn.related-list',
        'kn.section',
        'kn.stack',
        'kn.stat',
        'kn.table',
        'kn.table-body',
        'kn.table-cell',
        'kn.table-head',
        'kn.table-header-cell',
        'kn.table-row',
        'kn.text-input',
        'kn.tree',
        'kn.upload-button',
        'kn.accordion',
        'kn.accordion-item',
        'kn.alert',
        'kn.card',
        'kn.progress',
        'kn.stage-path',
        'kn.tab',
        'kn.tabs',
        'kn.timeline',
      ].sort(),
    );
  });
});
