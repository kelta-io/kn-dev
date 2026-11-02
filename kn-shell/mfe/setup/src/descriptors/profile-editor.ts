import type { ComponentDescriptor } from '@kn/sdk';

/** `core.profile-editor`: One profile's system, object and field grants, each tab saved as records. */
export const profileEditorDescriptor: ComponentDescriptor = {
  key: 'core.profile-editor',
  displayName: 'Profile editor',
  description: "One profile's system, object and field grants, each tab saved as records.",
  category: 'pages',
  icon: 'user-cog',
  version: '1.0.0',
  placements: ['route'],
  codeExport: null,
  propsSchema: {
    type: 'object',
    properties: {
      id: {
        type: 'string',
        title: 'Profile id',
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
    root: 'profile-editor-page',
    parts: [],
  },
  a11y: {
    pattern: 'none',
    keyboard: [
      {
        keys: 'Left Arrow, Right Arrow',
        action: 'Moves between the tabs.',
      },
    ],
    notes: 'One h1, the page title; focus moves to it after navigation. The grant tabs are a WAI-ARIA tablist.',
  },
};
