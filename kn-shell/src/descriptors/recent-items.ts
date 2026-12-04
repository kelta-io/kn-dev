import type { ComponentDescriptor } from '@kn/sdk';

/** `kn.recent-items` (kn-dev spec p1/11 → Home): the records this browser opened last. */
export const recentItemsDescriptor: ComponentDescriptor = {
  key: 'kn.recent-items',
  displayName: 'Recent items',
  description:
    'The last records the caller opened in this browser, newest first, each a link. A record that is gone or no longer readable is dropped.',
  category: 'data',
  icon: 'clock',
  version: '1.0.0',
  placements: ['view'],
  surface: 'runtime',
  renderers: ['web'],
  codeExport: null,
  propsSchema: { type: 'object', properties: {}, additionalProperties: false },
  events: [],
  slots: [],
  testIds: {
    root: 'recent-items-block',
    parts: [{ id: 'recent-empty', description: 'No record was opened yet.' }],
  },
  a11y: {
    pattern: 'list',
    keyboard: [{ keys: 'Tab', action: 'Moves between the record links.' }],
    notes: 'A labelled section with an h2 heading; each record is a link named by its display value.',
  },
};
