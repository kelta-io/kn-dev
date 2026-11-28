/**
 * Whether a record section shows (kn-dev spec ops/ui-portability R18, spec p2/34 R5): decided
 * from data, never from the rendered tree, so every renderer answers the same. A section shows
 * when at least one child is visible:
 *
 * - a field child (`kn.record-field`, `kn.record-control`) when the caller is served the field;
 * - a related list when the caller may read the related collection and its reference field (an
 *   empty list shows its empty state, which counts);
 * - a nested section when it shows itself;
 * - any other block always.
 *
 * A child whose own `visible` rule is false never reaches here: the view runtime leaves it out of
 * the section's children (`SectionChild[]`), as it leaves it out of the page.
 */
import type { PrincipalPermissions } from '@kn/sdk';
import { fieldVisibility, objectPermission } from './fields.ts';

/** One child of a section, as data: what decides whether it shows. */
export type SectionChild =
  | { readonly kind: 'field'; readonly field: string }
  | { readonly kind: 'control'; readonly field: string; readonly readOnly: boolean }
  | { readonly kind: 'related-list'; readonly collection: string; readonly field: string }
  | { readonly kind: 'section'; readonly children: readonly SectionChild[] }
  | { readonly kind: 'block' };

/** The fields one record block serves the caller: `kn.record-detail`'s read or `kn.record-form`'s. */
export interface SectionFields {
  readonly collection: string;
  /** Every field the collection defines. */
  readonly defined: readonly string[];
  /** The fields the caller may see. */
  readonly served: readonly string[];
}

/** `kn.record-form`'s fields: also those the caller may change, and whether the record is new. */
export interface SectionFormFields extends SectionFields {
  readonly editable: readonly string[];
  readonly creating: boolean;
}

export interface SectionContext {
  readonly permissions: PrincipalPermissions;
  /** The enclosing `kn.record-detail`'s record; null outside one. */
  readonly detail: SectionFields | null;
  /** The enclosing `kn.record-form`; null outside one. */
  readonly form: SectionFormFields | null;
}

export interface SectionLike {
  readonly children: readonly SectionChild[];
}

/** A field of the record page: a field the collection lacks shows its error, so it counts. */
function fieldShown(fields: SectionFields | null, permissions: PrincipalPermissions, name: string): boolean {
  if (fields === null) {
    return true;
  }
  if (fieldVisibility(permissions, fields.collection, name) === 'HIDDEN') {
    return false;
  }
  return fields.served.includes(name) || !fields.defined.includes(name);
}

function controlShown(
  form: SectionFormFields | null,
  permissions: PrincipalPermissions,
  name: string,
  readOnly: boolean,
): boolean {
  if (form === null || !fieldShown(form, permissions, name)) {
    return form === null;
  }
  if (!form.defined.includes(name)) {
    return true;
  }
  // A control the caller may not change shows the value of an existing record, nothing on a new one.
  return (!readOnly && form.editable.includes(name)) || !form.creating;
}

function childShown(child: SectionChild, context: SectionContext): boolean {
  switch (child.kind) {
    case 'field':
      return fieldShown(context.detail, context.permissions, child.field);
    case 'control':
      return controlShown(context.form, context.permissions, child.field, child.readOnly);
    case 'related-list':
      return (
        context.detail !== null &&
        objectPermission(context.permissions, child.collection).canRead &&
        fieldVisibility(context.permissions, child.collection, child.field) !== 'HIDDEN'
      );
    case 'section':
      return sectionContent(child, context);
    case 'block':
      return true;
  }
}

/** True when at least one child of `section` shows. */
export function sectionContent(section: SectionLike, context: SectionContext): boolean {
  return section.children.some((child) => childShown(child, context));
}
