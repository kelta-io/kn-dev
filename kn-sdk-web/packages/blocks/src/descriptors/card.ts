import type { ComponentDescriptor } from '@kn/sdk';
import { HEADING_LEVEL, ROUTE, ROUTE_PARAMS, TEXT } from './layout-shared.ts';

/** `kn.card`: a titled surface; with a route its title is the one link (kn-dev spec p2/44 R19, R20). */
export const cardDescriptor: ComponentDescriptor = {
  key: 'kn.card',
  displayName: 'Card',
  description: 'A titled surface for a block of content. With a route, its title is its one link.',
  category: 'layout',
  icon: 'square',
  version: '2.2.0',
  placements: ['view'],
  surface: 'runtime',
  renderers: ['web', 'apple'],
  codeExport: { module: '@kn/blocks', name: 'Card' },
  propsSchema: {
    type: 'object',
    additionalProperties: false,
    properties: {
      title: { ...TEXT, title: 'Title', 'x-kn-inline': true, 'x-kn-order': 0 },
      description: { ...TEXT, title: 'Description', 'x-kn-order': 1 },
      headingLevel: { ...HEADING_LEVEL, 'x-kn-order': 2 },
      route: { ...ROUTE, description: 'The title links to this route.', 'x-kn-order': 3 },
      params: { ...ROUTE_PARAMS, 'x-kn-order': 4 },
      emphasis: { type: 'string', title: 'Emphasis', enum: ['outline', 'filled'], default: 'outline', 'x-kn-order': 5 },
    },
  },
  events: [],
  slots: [
    { name: 'actions', description: 'Buttons in the header.', multiple: true },
    { name: 'children', description: "The card's content.", multiple: true },
    { name: 'footer', description: 'Below the content.', multiple: true },
  ],
  testIds: {
    root: 'kn-card',
    parts: [
      { id: 'kn-card-actions', description: "The header's actions." },
      { id: 'kn-card-title', description: 'The title; a link with a route.' },
    ],
  },
  a11y: {
    pattern: 'region',
    keyboard: [],
    notes: 'A section labelled by its title, else a plain group. Only the title links; nested buttons stay their own.',
  },
};
