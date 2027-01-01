// The view registry and the compiled table agree (kn-sdk-web CLAUDE.md: a new `view` component
// needs its descriptor placement, an implementation in `registry.tsx` and `pnpm run catalog`).
import { render, screen } from '@testing-library/react';
import { createElement } from 'react';
import { describe, expect, it } from 'vitest';
import { createViewRegistry, VIEW_COMPONENT_KEYS, type ViewComponentProps } from './registry.tsx';

function node(props: Readonly<Record<string, unknown>>, testId: string): ViewComponentProps {
  return { testId, nodeId: testId, props, slots: {}, slotIds: {}, on: {}, dispatch: () => {}, pending: false };
}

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
        'kn.dashboard',
        'kn.dashboard-tile',
        'kn.data-table',
        'kn.date-range-input',
        'kn.defined-values',
        'kn.drawer',
        'kn.empty-state',
        'kn.favorite-toggle',
        'kn.favorites',
        'kn.grid',
        'kn.home-reports',
        'kn.html-document',
        'kn.image',
        'kn.inbox',
        'kn.interval-tree',
        'kn.map',
        'kn.media-review',
        'kn.menu-tree',
        'kn.module-route-button',
        'kn.org-node-usage',
        'kn.page',
        'kn.page-header',
        'kn.pivot',
        'kn.property-list',
        'kn.recent-items',
        'kn.record-composer',
        'kn.record-control',
        'kn.record-detail',
        'kn.record-field',
        'kn.record-form',
        'kn.record-header',
        'kn.record-input',
        'kn.record-list',
        'kn.record-pager',
        'kn.record-reports',
        'kn.record-section',
        'kn.related-list',
        'kn.related-record',
        'kn.report',
        'kn.report-ask',
        'kn.report-builder',
        'kn.report-schedule',
        'kn.report-schedule-list',
        'kn.report-schedule-runs',
        'kn.report-page',
        'kn.scan-input',
        'kn.slider-input',
        'kn.section',
        'kn.signature-input',
        'kn.split-view',
        'kn.stack',
        'kn.stat',
        'kn.table',
        'kn.table-body',
        'kn.table-cell',
        'kn.table-head',
        'kn.table-header-cell',
        'kn.table-row',
        'kn.tag-input',
        'kn.text',
        'kn.text-input',
        'kn.toggle-input',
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
        'kn.wizard',
        'kn.wizard-step',
        'kn.icon',
        'kn.badge',
      ].sort(),
    );
  });

  // Kn-dev spec p8/14 R12: both are placeable.
  it('kn.icon and kn.badge draw their props', () => {
    const registry = createViewRegistry();
    const icon = registry.get('kn.icon')?.Component;
    const badge = registry.get('kn.badge')?.Component;
    if (icon === undefined || badge === undefined) throw new Error('not registered');
    render(
      <>
        {createElement(icon, node({ name: 'lock', label: 'Locked', tone: 'danger', size: 'lg' }, 'icon'))}
        {createElement(badge, node({ label: 'Paid', tone: 'success', icon: 'check' }, 'badge'))}
      </>,
    );
    const drawn = screen.getByRole('img', { name: 'Locked' });
    expect(drawn).toHaveAttribute('data-icon', 'lock');
    expect(drawn.getAttribute('class')).toContain('text-danger');
    expect(drawn.getAttribute('class')).toContain('size-6');
    const pill = screen.getByTestId('badge');
    expect(pill).toHaveAttribute('data-tone', 'success');
    expect(pill).toHaveTextContent('Paid');
    expect(pill.querySelector('[data-icon="check"]')).not.toBeNull();
  });
});
