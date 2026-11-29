import type { ComponentDescriptor, ComponentDescriptorProp } from '@kn/sdk';
import presets from '../date-range/presets.json' with { type: 'json' };
import { STATE_NAME } from './format-prop.ts';

const KEYS = (presets.presets as readonly { key: string }[]).map((preset) => preset.key);

const entry = (title: string, description: string, order: number): ComponentDescriptorProp => ({
  type: 'string',
  title,
  description,
  pattern: STATE_NAME,
  maxLength: 64,
  'x-kn-state': 'string',
  'x-kn-order': order,
});

/** `kn.date-range-input`: presets and a custom range over view state (kn-dev spec p2/43 R27–R32). */
export const dateRangeInputDescriptor: ComponentDescriptor = {
  key: 'kn.date-range-input',
  displayName: 'Date range',
  description:
    'Presets (the last 24 hours, this month, …) and a custom range that write the range, and optionally the previous range, into view state entries in one commit. Sources bind them in filters; to is exclusive.',
  category: 'data',
  icon: 'calendar-range',
  version: '1.1.0',
  placements: ['view'],
  surface: 'runtime',
  renderers: ['web', 'apple'],
  stateInit: 'date-range',
  codeExport: { module: '@kn/blocks', name: 'DateRangeInput' },
  propsSchema: {
    type: 'object',
    required: ['fromState', 'toState'],
    additionalProperties: false,
    properties: {
      fromState: entry('From entry', 'The state entry of the start, inclusive.', 0),
      toState: entry('To entry', 'The state entry of the end, exclusive.', 1),
      previousFromState: entry('Previous from entry', "The previous range's start.", 2),
      previousToState: entry('Previous to entry', "The previous range's end.", 3),
      presetState: entry('Preset entry', "The chosen preset's key; null for a custom range.", 4),
      presets: {
        type: 'array',
        title: 'Presets',
        description: 'The preset keys offered, in order.',
        maxItems: KEYS.length,
        uniqueItems: true,
        items: { type: 'string', enum: KEYS },
        default: ['24h', '7d', '30d', '90d'],
        'x-kn-order': 5,
      },
      defaultPreset: {
        type: 'string',
        title: 'Default preset',
        enum: KEYS,
        default: '24h',
        'x-kn-order': 6,
      },
      custom: { type: 'boolean', title: 'Custom range', default: true, 'x-kn-order': 7 },
      granularity: {
        type: 'string',
        title: 'Granularity',
        enum: ['datetime', 'date'],
        default: 'datetime',
        description: 'datetime: RFC 3339 UTC instants; date: YYYY-MM-DD in the view time zone.',
        'x-kn-order': 8,
      },
      inlinePresets: {
        type: 'integer',
        title: 'Inline presets',
        description: 'Presets shown as buttons; the rest are in a menu.',
        minimum: 0,
        maximum: 16,
        default: 5,
        'x-kn-order': 9,
      },
      label: { type: 'string', title: 'Accessible name', maxLength: 200, 'x-kn-bindable': true, 'x-kn-order': 10 },
    },
  },
  events: [],
  slots: [],
  testIds: {
    root: 'kn-date-range',
    parts: [
      { id: 'kn-date-range-apply', description: 'Applies the custom range.' },
      { id: 'kn-date-range-custom', description: 'Opens the custom range.' },
      { id: 'kn-date-range-custom-range', description: 'The two fields of the custom range.' },
      { id: 'kn-date-range-from', description: 'The custom range start.' },
      { id: 'kn-date-range-more', description: 'The menu of presets past inlinePresets.' },
      { id: 'kn-date-range-preset-{key}', description: 'A preset; aria-pressed when chosen.' },
      { id: 'kn-date-range-problem', description: 'A custom range whose start is not before its end.' },
      { id: 'kn-date-range-refresh', description: 'Resolves the range again with the current time and rereads.' },
      { id: 'kn-date-range-to', description: 'The custom range end.' },
    ],
  },
  a11y: {
    pattern: 'group',
    keyboard: [
      { keys: 'Tab', action: 'Moves through the presets, the menu, Custom range and Refresh.' },
      { keys: 'Enter, Space', action: 'Chooses a preset, opens the custom range or refreshes.' },
    ],
    notes:
      'A labelled group. Presets are toggle buttons with aria-pressed; a refused custom range is announced with role="alert".',
  },
};
