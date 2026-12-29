import type { ComponentDescriptor } from '@kn/sdk';
import { valueObject } from './value-object.ts';
import { TEXT } from './layout-shared.ts';

/** `kn.related-record`: the referenced record's card, or a chip that opens it on hover or focus (kn-dev spec p8/29 R1). 1.1.0: `fields` take a path of one relationship, or a calculated value (kn-dev spec p8/40 R24). */
export const relatedRecordDescriptor: ComponentDescriptor = {
  key: 'kn.related-record',
  displayName: 'Related record',
  description:
    "The record that one of the page's reference fields points at, as a card with its key fields, or as a chip that opens that card on hover or focus. Read as the caller: a record the caller cannot read shows as unavailable. Must be inside a record detail.",
  category: 'data',
  icon: 'link',
  version: '1.1.0',
  placements: ['view'],
  surface: 'runtime',
  renderers: ['web', 'apple'],
  codeExport: { module: '@kn/blocks', name: 'RelatedRecord' },
  propsSchema: {
    type: 'object',
    required: ['field'],
    additionalProperties: false,
    properties: {
      field: {
        type: 'string',
        title: 'Field',
        description: "A to-one reference field (a lookup or master-detail) of the enclosing record's collection.",
        'x-kn-order': 0,
        'x-kn-field': { of: 'record', reference: true },
      },
      fields: {
        type: 'array',
        title: 'Fields',
        description:
          "Up to six fields of the referenced collection to show. Default: that collection's key fields; with none, the display value and the link only.",
        items: valueObject({ target: 'field' }, 1),
        maxItems: 6,
        uniqueItems: true,
        'x-kn-order': 1,
      },
      title: {
        ...TEXT,
        maxLength: 200,
        title: 'Title',
        description: "The card's heading. Default: the field's label.",
        'x-kn-order': 2,
      },
      variant: {
        type: 'string',
        title: 'Variant',
        description: 'A card shows its fields in place; a chip shows the link and opens the card on hover or focus.',
        enum: ['card', 'chip'],
        default: 'card',
        'x-kn-order': 3,
      },
    },
  },
  events: [],
  slots: [],
  testIds: {
    root: 'related-record',
    parts: [
      { id: 'related-record-card', description: 'The card: title, display value, fields and Open.' },
      { id: 'related-record-card-loading', description: "The card's skeleton while the target is read." },
      { id: 'related-record-card-open', description: "The card's Open link to the record." },
      { id: 'related-record-card-rows', description: "The card's chosen fields, as label and value pairs." },
      { id: 'related-record-card-value', description: "The card's display value with its icon." },
      { id: 'related-record-chip', description: 'The chip that opens the card on hover or focus.' },
      { id: 'related-record-chip-state', description: "A chip with no record to show: the card's state." },
      { id: 'related-record-link', description: "The chip's link to the record." },
      { id: 'related-record-loading', description: 'The placeholder while the record is read.' },
      { id: 'related-record-peek', description: "The popover that holds the chip's card." },
      { id: 'related-record-unknown', description: 'The placeholder of a field the collection does not have.' },
    ],
  },
  a11y: {
    pattern: 'none',
    keyboard: [
      { keys: 'Tab', action: 'Focusing the chip opens the card; Tab again moves into it, to Open.' },
      { keys: 'Escape', action: 'Closes the card without moving focus, before any panel under it.' },
      { keys: 'Enter', action: 'On the chip, follows the link.' },
    ],
    notes:
      'A card is a named region. A chip opens a non-modal `dialog` named by the display value; the chip is described by it while it is open. Hover opens it after 400 ms and it stays while the pointer is over the chip or the card or focus is inside; touch has no peek.',
  },
};
