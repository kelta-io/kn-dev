import type { ComponentDescriptor } from '@kn/sdk';

/** `kn.image`: one image from an https URL or a kn-files attachment (kn-dev spec p2/45 R20–R22). */
export const imageDescriptor: ComponentDescriptor = {
  key: 'kn.image',
  displayName: 'Image',
  description:
    'One image from exactly one of an https URL or a kn-files attachment id, with its alt text, fit, aspect and size. An unsafe URL, a type that is not an image or a failed load shows a fallback of the same size.',
  category: 'display',
  icon: 'image',
  version: '1.0.0',
  placements: ['view'],
  surface: 'runtime',
  renderers: ['web'],
  codeExport: { module: '@kn/blocks', name: 'Image' },
  propsSchema: {
    type: 'object',
    required: [],
    additionalProperties: false,
    properties: {
      url: {
        type: 'string',
        title: 'URL',
        description: 'An https URL (no user info, at most 2048 characters). Exactly one of url or attachment.',
        maxLength: 2048,
        'x-kn-bindable': true,
        'x-kn-order': 0,
      },
      attachment: {
        type: ['string', 'null'],
        title: 'Attachment',
        description:
          "A kn-files attachment id, such as a signature's or an attachment field's: shown through its download link when it is a PNG, JPEG, GIF, WebP or HEIC image.",
        maxLength: 64,
        'x-kn-bindable': true,
        'x-kn-order': 1,
      },
      alt: {
        type: 'string',
        title: 'Alt text',
        description: 'What the image shows. Required unless decorative.',
        maxLength: 500,
        'x-kn-bindable': true,
        'x-kn-order': 2,
      },
      decorative: {
        type: 'boolean',
        title: 'Decorative',
        description: 'The image adds nothing a reader needs: it gets alt="" and no role.',
        default: false,
        'x-kn-order': 3,
      },
      fit: { type: 'string', title: 'Fit', enum: ['cover', 'contain'], default: 'cover', 'x-kn-order': 4 },
      aspect: {
        type: 'string',
        title: 'Aspect',
        enum: ['1:1', '4:3', '3:2', '16:9', 'auto'],
        default: 'auto',
        'x-kn-order': 5,
      },
      size: {
        type: 'string',
        title: 'Size',
        description: 'The largest width; at compact, md and lg take the full width.',
        enum: ['sm', 'md', 'lg', 'full'],
        default: 'md',
        'x-kn-order': 6,
      },
      radius: {
        type: 'string',
        title: 'Corner radius',
        description: "A step of the theme's radius scale (ops/ui-portability R35).",
        enum: ['none', 'sm', 'md', 'lg'],
        default: 'none',
        'x-kn-order': 7,
      },
      zoom: {
        type: 'boolean',
        title: 'Zoom',
        description: 'Choosing the image opens it at full size in a dialog.',
        default: false,
        'x-kn-order': 8,
      },
    },
  },
  events: [],
  slots: [],
  testIds: {
    root: 'kn-image',
    parts: [
      { id: 'kn-image-fallback', description: 'The icon and alt text shown instead of the image, at its size.' },
      { id: 'kn-image-zoom', description: 'The full-size dialog.' },
    ],
  },
  a11y: {
    pattern: 'img',
    keyboard: [{ keys: 'Enter, Space', action: 'With zoom: opens the image full size; Escape closes it.' }],
    notes:
      'An img with its alt text; decorative gives alt="" and no role. data-state is loading, loaded or fallback. With zoom the image is a button named "View <alt> full size" that opens a dialog.',
  },
};
