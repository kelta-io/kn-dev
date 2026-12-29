import type { ComponentDescriptorProp } from '@kn/sdk';
import { VALUE_FORMAT } from './format-prop.ts';

const PATH: ComponentDescriptorProp = { type: 'string', minLength: 1, maxLength: 400 };
const LABEL: ComponentDescriptorProp = { type: 'string', title: 'Label', minLength: 1, maxLength: 200 };

/**
 * One entry of a prop that takes a field, a path through to-one relationships or a calculated value
 * (kn-dev spec p8/40 R16): kn-protocol `schemas/ui/field-value.v1`, annotations aside.
 */
export function valueObject(
  of: NonNullable<ComponentDescriptorProp['x-kn-field']>['of'],
  hops: number,
): ComponentDescriptorProp {
  return {
    'x-kn-field': { of, hops, value: true },
    anyOf: [
      PATH,
      {
        type: 'object',
        required: ['path'],
        additionalProperties: false,
        properties: { path: PATH, label: LABEL, format: VALUE_FORMAT },
      },
      {
        type: 'object',
        required: ['formula', 'label'],
        additionalProperties: false,
        properties: {
          formula: { type: 'string', title: 'Formula', minLength: 1, maxLength: 4096 },
          label: LABEL,
          format: VALUE_FORMAT,
        },
      },
    ],
  };
}
