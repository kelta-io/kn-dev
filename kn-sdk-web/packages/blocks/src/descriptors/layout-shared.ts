import type { ComponentDescriptorProp } from '@kn/sdk';
import { STATE_NAME } from './format-prop.ts';

/** A text prop: a literal, a `$message` or a binding (kn-dev spec p2/44 R5: always text). */
export const TEXT: ComponentDescriptorProp = { type: 'string', maxLength: 500, 'x-kn-bindable': true };

/** A child's key among its siblings (spec p2/44 R10, R15). */
export const CHILD_KEY: ComponentDescriptorProp = {
  type: 'string',
  title: 'Key',
  description: 'Unique among its siblings.',
  pattern: '^[a-z][a-z0-9-]{0,39}$',
};

/** A heading level of 2–6 (spec p2/44 R15, R19). */
export const HEADING_LEVEL: ComponentDescriptorProp = {
  type: 'integer',
  title: 'Heading level',
  minimum: 2,
  maximum: 6,
  default: 3,
};

/** A state entry a control writes (spec p2/44 R4). */
export const stateEntry = (kind: 'string' | 'boolean', description: string): ComponentDescriptorProp => ({
  type: 'string',
  title: 'State entry',
  description,
  pattern: STATE_NAME,
  maxLength: 64,
  'x-kn-state': kind,
});

/** A route by key, as `kn.action-button` names one. */
export const ROUTE: ComponentDescriptorProp = {
  type: 'string',
  title: 'Route',
  'x-kn-ref': { type: 'ui-routes', by: 'key', scope: 'tenant', onDelete: 'restrict' },
};

export const ROUTE_PARAMS: ComponentDescriptorProp = {
  type: 'object',
  title: 'Route parameters',
  additionalProperties: { type: 'string', 'x-kn-bindable': true },
};

export const TONES = ['info', 'success', 'warning', 'danger'] as const;
