import type { ComponentDescriptor } from '@kn/sdk';

/** Native Files moderation page (P6/15 B9). */
export const mediaReviewDescriptor: ComponentDescriptor = {
  key: 'kn.media-review',
  displayName: 'Public media review',
  description:
    'Review private visitor and member images, approve or reject individually or in bounded batches, and withdraw published images.',
  category: 'data',
  icon: 'image',
  version: '1.0.0',
  placements: ['view'],
  surface: 'runtime',
  renderers: ['web'],
  codeExport: { module: '@kn/blocks', name: 'MediaReview' },
  propsSchema: { type: 'object', additionalProperties: false, properties: {} },
  events: [],
  slots: [],
  testIds: {
    root: 'kn-media-review',
    parts: [
      { id: 'kn-media-review-approve', description: 'Approve one image.' },
      { id: 'kn-media-review-approve-selected', description: 'Approve ticked images.' },
      { id: 'kn-media-review-caption', description: 'Caption of an image.' },
      { id: 'kn-media-review-collection', description: 'Configured collection choice.' },
      { id: 'kn-media-review-empty', description: 'No pending or published images.' },
      { id: 'kn-media-review-failures', description: 'Individual decision failures.' },
      { id: 'kn-media-review-image', description: 'Authorized image preview.' },
      { id: 'kn-media-review-item', description: 'One private or published image.' },
      { id: 'kn-media-review-origin', description: 'Image origin.' },
      { id: 'kn-media-review-pending', description: 'Pending tab.' },
      { id: 'kn-media-review-published', description: 'Published tab.' },
      { id: 'kn-media-review-reject', description: 'Reject one image.' },
      { id: 'kn-media-review-reject-selected', description: 'Reject ticked images.' },
      { id: 'kn-media-review-revoke', description: 'Take down a publication.' },
      { id: 'kn-media-review-select', description: 'Select one pending image.' },
    ],
  },
  a11y: {
    pattern: 'region',
    keyboard: [
      { keys: 'Tab', action: 'Move through collection, statuses, image selections, decisions and pagination.' },
    ],
    notes: 'Decisions and access failures remain visible as text; images are labeled and selection uses checkboxes.',
  },
};
