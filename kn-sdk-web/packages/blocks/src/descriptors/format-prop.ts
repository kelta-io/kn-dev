import type { ComponentDescriptorProp } from '@kn/sdk';

/** The `format` object of kn-dev spec p2/43 R33, shared by `kn.chart` and `kn.stat`. */
export const VALUE_FORMAT: ComponentDescriptorProp = {
  type: 'object',
  title: 'Format',
  required: ['kind'],
  additionalProperties: false,
  properties: {
    kind: {
      type: 'string',
      enum: ['number', 'integer', 'percent', 'duration', 'bytes', 'currency', 'datetime', 'text'],
      description: 'percent reads a fraction; duration reads the unit; bytes shows decimal units.',
    },
    unit: { type: 'string', enum: ['ms', 's', 'min', 'h'], description: 'duration only: the unit of the value.' },
    currency: {
      type: 'string',
      pattern: '^[A-Z]{3}$',
      description: 'currency only: an ISO 4217 code.',
      'x-kn-bindable': true,
    },
    digits: { type: 'integer', minimum: 0, maximum: 6, description: 'At most this many fractional digits.' },
  },
};

/** A path into a source's result or a row, as a source binding's. */
export const RESULT_PATH: ComponentDescriptorProp = {
  type: 'array',
  minItems: 1,
  maxItems: 16,
  items: { type: ['string', 'integer'] },
};

export const STATE_NAME = '^[a-z][A-Za-z0-9]*$';
