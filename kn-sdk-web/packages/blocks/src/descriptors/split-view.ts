import type { ComponentDescriptor } from '@kn/sdk';
import { STATE_NAME } from './format-prop.ts';

/** `kn.split-view`: a primary pane and a detail pane for the chosen item (kn-dev spec p2/45 R37–R40). */
export const splitViewDescriptor: ComponentDescriptor = {
  key: 'kn.split-view',
  displayName: 'Split view',
  description:
    'A list or tree beside the chosen item. The panes talk only through one state entry: the primary writes it, the detail binds it. Narrow, one pane at a time with Back; wide, both, with a divider the user drags.',
  category: 'layout',
  icon: 'list',
  version: '1.1.0',
  placements: ['view'],
  surface: 'runtime',
  renderers: ['web', 'apple'],
  codeExport: { module: '@kn/blocks', name: 'SplitView' },
  propsSchema: {
    type: 'object',
    required: ['selectionState'],
    additionalProperties: false,
    properties: {
      selectionState: {
        type: 'string',
        title: 'Selection entry',
        description:
          "The string state entry of the chosen item, null when none: a kn.record-list's selectState or a kn.tree's select writes it.",
        pattern: STATE_NAME,
        maxLength: 64,
        'x-kn-state': 'string',
        'x-kn-order': 0,
      },
      primaryLabel: {
        type: 'string',
        title: 'Primary label',
        description: "The primary pane's accessible name.",
        maxLength: 200,
        'x-kn-bindable': true,
        'x-kn-order': 1,
      },
      detailLabel: {
        type: 'string',
        title: 'Detail label',
        description: "The detail pane's accessible name.",
        maxLength: 200,
        'x-kn-bindable': true,
        'x-kn-order': 2,
      },
      ratio: {
        type: 'number',
        title: 'Primary share',
        description: "The primary pane's share of a wide split view, before the user moves the divider.",
        minimum: 0.2,
        maximum: 0.6,
        default: 0.35,
        'x-kn-order': 3,
      },
      resizable: {
        type: 'boolean',
        title: 'Resizable',
        description: 'A wide split view has a divider; each user keeps their own ratio.',
        default: true,
        'x-kn-order': 4,
      },
      emptyTitle: {
        type: 'string',
        title: 'Empty title',
        description: 'Shown in the detail pane with nothing chosen.',
        maxLength: 200,
        'x-kn-bindable': true,
        'x-kn-order': 5,
      },
    },
  },
  events: [],
  slots: [
    {
      name: 'detail',
      description: 'The chosen item, bound to the selection entry; not mounted with nothing chosen.',
      multiple: true,
    },
    { name: 'primary', description: 'The list or tree that chooses.', multiple: true },
  ],
  testIds: {
    root: 'kn-split-view',
    parts: [
      { id: 'kn-split-view-back', description: 'Compact: back to the primary pane; clears the selection.' },
      { id: 'kn-split-view-detail', description: 'The detail pane, a region named by detailLabel.' },
      { id: 'kn-split-view-divider', description: 'The window splitter between the panes.' },
      { id: 'kn-split-view-empty', description: 'Nothing chosen.' },
      { id: 'kn-split-view-primary', description: 'The primary pane, a region named by primaryLabel.' },
    ],
  },
  a11y: {
    pattern: 'none',
    keyboard: [
      { keys: 'ArrowLeft / ArrowRight', action: 'On the divider: moves it by 5 points of percent.' },
      { keys: 'Home / End', action: 'On the divider: 20 % or 60 %.' },
      { keys: 'Enter', action: 'On the divider: collapses or restores the primary pane.' },
    ],
    notes:
      'Each pane is a region named by its label. The divider is the WAI-ARIA window splitter (role separator, aria-valuenow the primary percent, 20 to 60). Compact: choosing moves focus to the detail, and Back (or the browser Back) returns it.',
  },
};
