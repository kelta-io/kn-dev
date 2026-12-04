import type { ComponentDescriptor } from '@kn/sdk';

/** `kn.favorites` (kn-dev spec p2/22 → Favorites): the caller's favorites, in any app view. */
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
  renderers: ['web'],
  codeExport: null,
  propsSchema: { type: 'object', properties: {}, additionalProperties: false },
  events: [],
  slots: [],
  testIds: {
    root: 'favorites-block',
    parts: [{ id: 'favorites-empty', description: 'The caller has no favorite yet.' }],
  },
  a11y: {
    pattern: 'list',
    keyboard: [{ keys: 'Tab', action: 'Moves between the favorite links.' }],
    notes: 'A labelled section with an h2 heading; each favorite is a link named by its title.',
  },
};
