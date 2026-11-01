// `/api/me/permissions` as the blocks read it (`@kn/sdk` `MePermissions`; spec p1/06 R27): boot
// keeps the object and field maps unchecked, so each entry is checked here. A missing collection
// is all-allowed and a missing field `VISIBLE`, so a malformed entry is dropped, never guessed.
import type { MePermissions } from '@kn/sdk';
import type { MePermissions as LoadedPermissions } from '../boot/loads.ts';

type ObjectPermission = MePermissions['objectPermissions'][string];
type FieldVisibility = MePermissions['fieldPermissions'][string][string];

const isObject = (value: unknown): value is Readonly<Record<string, unknown>> =>
  typeof value === 'object' && value !== null && !Array.isArray(value);

const VISIBILITIES: readonly FieldVisibility[] = ['VISIBLE', 'READ_ONLY', 'HIDDEN'];

function objectPermission(value: unknown): ObjectPermission | null {
  if (!isObject(value)) {
    return null;
  }
  // A flag that is not `false` allows, as a missing collection does.
  return {
    canCreate: value.canCreate !== false,
    canRead: value.canRead !== false,
    canEdit: value.canEdit !== false,
    canDelete: value.canDelete !== false,
  };
}

export function toSdkPermissions(loaded: LoadedPermissions): MePermissions {
  const objectPermissions: Record<string, ObjectPermission> = {};
  for (const [collection, value] of Object.entries(loaded.objectPermissions)) {
    const permission = objectPermission(value);
    if (permission !== null) {
      objectPermissions[collection] = permission;
    }
  }
  const fieldPermissions: Record<string, Record<string, FieldVisibility>> = {};
  for (const [collection, fields] of Object.entries(loaded.fieldPermissions)) {
    if (!isObject(fields)) {
      continue;
    }
    const visible: Record<string, FieldVisibility> = {};
    for (const [field, value] of Object.entries(fields)) {
      const match = VISIBILITIES.find((candidate) => candidate === value);
      if (match !== undefined) {
        visible[field] = match;
      }
    }
    fieldPermissions[collection] = visible;
  }
  return { systemPermissions: { ...loaded.systemPermissions }, objectPermissions, fieldPermissions };
}
