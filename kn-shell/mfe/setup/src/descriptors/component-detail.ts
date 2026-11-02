import type { ComponentDescriptor } from '@kn/sdk';

/** `core.component-detail`: One component's descriptor as a reference: summary, import line, props, events, slots, test ids, accessibility and what uses it. */
export const componentDetailDescriptor: ComponentDescriptor = {
  key: 'core.component-detail',
  displayName: 'Component detail',
  description:
    "One component's descriptor as a reference: summary, import line, props, events, slots, test ids, accessibility and what uses it.",
  category: 'pages',
  icon: 'blocks',
  version: '1.0.0',
  placements: ['route'],
  codeExport: null,
  propsSchema: {
    type: 'object',
    properties: {
      id: {
        type: 'string',
        title: 'Component id',
        description: "The record's id; a route binds it to a path parameter.",
        'x-kn-bindable': true,
        'x-kn-order': 0,
      },
    },
    additionalProperties: false,
    required: ['id'],
  },
  events: [],
  slots: [],
  testIds: {
    root: 'component-detail-page',
    parts: [
      {
        id: 'component-a11y',
        description: 'The ARIA pattern, keyboard table and notes.',
      },
      {
        id: 'component-events',
        description: 'The events table.',
      },
      {
        id: 'component-props',
        description: 'The props table.',
      },
      {
        id: 'component-slots',
        description: 'The slots table.',
      },
      {
        id: 'component-summary',
        description: 'Key, version, category, placements, description and import line.',
      },
      {
        id: 'component-test-ids',
        description: 'The root and part test ids.',
      },
      {
        id: 'component-used-by',
        description: 'The config items that depend on the component.',
      },
      {
        id: 'event-{name}',
        description: "An event's row.",
      },
      {
        id: 'prop-{name}',
        description: "A prop's row; a nested prop's name is its dotted path.",
      },
      {
        id: 'slot-{name}',
        description: "A slot's row.",
      },
    ],
  },
  a11y: {
    pattern: 'none',
    keyboard: [],
    notes:
      'One h1, the page title; focus moves to it after navigation. Each section is a section with an h2; each table has header cells.',
  },
};
