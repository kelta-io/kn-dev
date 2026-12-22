import type { ComponentDescriptor } from '@kn/sdk';

/** `kn.recent-items`: the records the caller opened last, on every device (kn-dev spec p8/27 R5, R6). */
export const recentItemsDescriptor: ComponentDescriptor = {
  key: 'kn.recent-items',
  displayName: 'Recent items',
  description:
    "The records the caller opened last, newest first, each a link: the caller's own `ui.recent` setting, so they follow the caller to every device. A record that is gone or no longer readable is hidden and stays stored.",
  category: 'data',
  icon: 'clock',
  version: '1.0.0',
  placements: ['view'],
  surface: 'runtime',
  renderers: ['web', 'apple'],
  codeExport: { module: '@kn/blocks', name: 'RecentItems' },
  propsSchema: { type: 'object', properties: {}, additionalProperties: false },
  events: [],
  slots: [],
  testIds: {
    root: 'recent-items-block',
    parts: [
      { id: 'recent-empty', description: 'No record was opened yet.' },
      { id: 'recent-items-block-link', description: "A record's link." },
    ],
  },
  a11y: {
    pattern: 'list',
    keyboard: [{ keys: 'Tab', action: 'Moves between the record links.' }],
    notes: 'A labelled section with an h2 heading; each record is a link named by its display value.',
  },
};

/** `kn.favorites`: the caller's favorite pages and records (kn-dev spec p2/22 → Favorites; p8/27 R5). */
export const favoritesDescriptor: ComponentDescriptor = {
  key: 'kn.favorites',
  displayName: 'Favorites',
  description:
    "The caller's favorite pages and records, in the order they were added, each a link. A record the caller can no longer read is hidden.",
  category: 'data',
  icon: 'star',
  version: '1.0.0',
  placements: ['view'],
  surface: 'runtime',
  renderers: ['web', 'apple'],
  codeExport: { module: '@kn/blocks', name: 'Favorites' },
  propsSchema: { type: 'object', properties: {}, additionalProperties: false },
  events: [],
  slots: [],
  testIds: {
    root: 'favorites-block',
    parts: [
      { id: 'favorites-block-link', description: "A favorite's link." },
      { id: 'favorites-empty', description: 'The caller has no favorite yet.' },
    ],
  },
  a11y: {
    pattern: 'list',
    keyboard: [{ keys: 'Tab', action: 'Moves between the favorite links.' }],
    notes: 'A labelled section with an h2 heading; each favorite is a link named by its title.',
  },
};
