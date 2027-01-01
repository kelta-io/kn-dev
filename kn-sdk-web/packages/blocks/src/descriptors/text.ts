import type { ComponentDescriptor } from '@kn/sdk';

/** `kn.text`: words of the author's own (kn-dev spec p11/04 R33). */
export const textDescriptor: ComponentDescriptor = {
  key: 'kn.text',
  displayName: 'Text',
  description:
    "The author's own words, with no data in them: headings, paragraphs, lists, bold, italic and links. A page's or a report's explanation. Everyone who can open the page reads it.",
  category: 'display',
  icon: 'text',
  version: '1.0.0',
  placements: ['view'],
  surface: 'runtime',
  renderers: ['web', 'apple'],
  codeExport: { module: '@kn/blocks', name: 'Text' },
  propsSchema: {
    type: 'object',
    required: ['content'],
    additionalProperties: false,
    properties: {
      content: {
        type: 'object',
        title: 'Text',
        description:
          'A `rich-text.v1` document, as the rich text editor writes it: `{"type": "doc", "version": 1, "children": [...]}`.',
        'x-kn-order': 0,
      },
    },
  },
  events: [],
  slots: [],
  testIds: { root: 'kn-text', parts: [] },
  a11y: {
    pattern: 'none',
    keyboard: [],
    notes:
      "Native headings, paragraphs, lists and links. Its headings start at level 3, below the page's and a section's.",
  },
};
