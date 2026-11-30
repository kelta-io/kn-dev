import type { ComponentDescriptor } from '@kn/sdk';

/** `kn.html-document`: Server-sanitized HTML in a frame that can do nothing (kn-dev spec p4/16 G8). */
export const htmlDocumentDescriptor: ComponentDescriptor = {
  key: 'kn.html-document',
  displayName: 'HTML document',
  description:
    'Server-sanitized HTML, such as a mail body or an imported page, in a frame that runs no script and makes no request. Remote images stay blocked until the reader loads them. On a native host it is a content-only web view with scripts and network off.',
  category: 'display',
  icon: 'file-text',
  version: '1.1.0',
  placements: ['view'],
  surface: 'runtime',
  renderers: ['web', 'apple'],
  codeExport: { module: '@kn/blocks', name: 'HtmlDocument' },
  propsSchema: {
    type: 'object',
    additionalProperties: false,
    properties: {
      content: {
        type: 'string',
        title: 'Content',
        description: "The server's sanitized HTML document, shown in the frame; bind it from the record.",
        'x-kn-bindable': true,
        'x-kn-order': 0,
      },
      blockedImages: {
        type: 'integer',
        minimum: 0,
        default: 0,
        title: 'Blocked images',
        description: 'How many remote images the sanitizer parked; bind it from the record.',
        'x-kn-bindable': true,
        'x-kn-order': 1,
      },
      height: {
        type: 'integer',
        minimum: 120,
        maximum: 2000,
        default: 480,
        title: 'Height',
        description: "The frame's fixed height in pixels.",
        'x-kn-order': 2,
      },
      title: {
        type: 'string',
        title: 'Frame title',
        maxLength: 200,
        'x-kn-bindable': true,
        'x-kn-order': 3,
      },
    },
  },
  events: [],
  slots: [],
  testIds: {
    root: 'html-document',
    parts: [
      { id: 'html-document-frame', description: 'The frame: an empty sandbox, no referrer, a fixed height.' },
      { id: 'html-document-load-images', description: 'Loads the remote images; shown while some are blocked.' },
      {
        id: 'html-document-remote-images',
        description: 'How many remote images are blocked, with the warning that loading them tells the sender.',
      },
    ],
  },
  a11y: {
    pattern: 'none',
    keyboard: [{ keys: 'Enter, Space', action: 'On Load images, loads the blocked remote images.' }],
    notes:
      "The frame has a title. Its content is the document's markup, shown as given; nothing in it can run or take focus beyond its links. Native hosts: a content-only web view, scripts and network off (kn-dev spec p4/16 Q1).",
  },
};
