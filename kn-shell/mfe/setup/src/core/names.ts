// The API names the setup screens suggest from a display name.

/** Spec 07: a collection's API name. */
export const COLLECTION_NAME_PATTERN = /^[a-z][a-z0-9_-]*$/;
export const COLLECTION_NAME_MAX = 63;

/** The name a display name suggests: lower case, spaces to `_`, other characters dropped. */
export function deriveName(displayName: string): string {
  return displayName
    .trim()
    .toLowerCase()
    .replace(/\s+/g, '_')
    .replace(/[^a-z0-9_-]/g, '')
    .replace(/^[^a-z]+/, '')
    .slice(0, COLLECTION_NAME_MAX);
}

/** A field's suggested name (kn-dev spec p8/43 R24): a collection's, without the `-` a field may not hold. */
export function deriveFieldName(displayName: string): string {
  return deriveName(displayName).replaceAll('-', '_');
}
