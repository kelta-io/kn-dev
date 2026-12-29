import type { ComponentDescriptorProp } from '@kn/sdk';
import { STATE_NAME } from './format-prop.ts';

/**
 * The props every value input of kn-dev spec p2/45 R5 shares: exactly one of `state` (a view
 * state entry of type `writes`) and `field` (a field of the enclosing `kn.record-form`), `label`,
 * `description`, `required` and `disabled`. Both or neither, or a `field` outside a form, is
 * `VIEW_PROP_INVALID` at the prop (core-views and `check.ts`); a field of a type the input does not
 * take is too, once the collection resolves.
 */
export function valueInputProps(
  writes: 'boolean' | 'integer' | 'string-array' | 'string',
  fieldTypes: string,
  types: string[],
): Record<string, ComponentDescriptorProp> {
  return {
    state: {
      type: 'string',
      title: 'State entry',
      description: `The view state entry the value is written to (${writes}). Give this or a field.`,
      pattern: STATE_NAME,
      maxLength: 64,
      'x-kn-state': writes,
      'x-kn-order': 0,
    },
    field: {
      type: 'string',
      title: 'Field',
      description: `Inside a record form: the field the value is written to (${fieldTypes}). Give this or a state entry.`,
      maxLength: 128,
      'x-kn-field': { of: 'record', types },
      'x-kn-order': 1,
    },
    label: {
      type: 'string',
      title: 'Label',
      description: 'The visible label and accessible name.',
      maxLength: 200,
      'x-kn-bindable': true,
      'x-kn-order': 2,
    },
    description: {
      type: 'string',
      title: 'Description',
      description: "Help text under the input: the input's accessible description.",
      maxLength: 500,
      'x-kn-bindable': true,
      'x-kn-order': 3,
    },
    required: {
      type: 'boolean',
      title: 'Required',
      description: "Marks the input required, in text; in a form, the field's save check takes it too.",
      default: false,
      'x-kn-order': 4,
    },
    disabled: {
      type: 'boolean',
      title: 'Disabled',
      default: false,
      'x-kn-bindable': true,
      'x-kn-order': 5,
    },
  };
}
