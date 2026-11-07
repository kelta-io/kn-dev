import type { ComponentDescriptor, ComponentDescriptorProp } from '@kn/sdk';

/**
 * A setup descriptor: component.v1 with `authorPermission` (spec p2/41 R16; kn-protocol #133), the
 * permission an author must hold to place the entry. Narrow to `ComponentDescriptor` once @kn/sdk's
 * generated type has it.
 */
export type SetupDescriptor = ComponentDescriptor & { readonly authorPermission?: string };

/** A prop the SDK's type cannot spell yet: kn-protocol #133's `x-kn-writes` (R16). */
export type SetupProp = ComponentDescriptorProp & { readonly 'x-kn-writes'?: 'collection' | 'configType' };

/** `prop` as the SDK's prop type; its `x-kn-writes` reaches the catalog unchanged. */
export const prop = (value: SetupProp): ComponentDescriptorProp => value;
