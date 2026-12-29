// What a form template's paths reach (kn-dev spec p6/17 R4, R5, R9): the signer's choices, the
// fields on the signer's path, and whether a prefill reaches an encrypted field. The server checks
// every path at save.
import type { CollectionSchema, CollectionSchemaField } from '@kn/sdk';
import { USERS } from '../../api.ts';
import type { PathOption } from '../documents/fields.tsx';

type Schemas = ReadonlyMap<string, CollectionSchema>;

const labelOf = (field: CollectionSchemaField): string => field.displayName ?? field.name;

/** The to-one paths that end in a user: a reference of the root, or one hop further. */
export function signerPaths(root: CollectionSchema, targets: Schemas): readonly PathOption[] {
  return root.fields
    .filter((field) => field.systemMaintained !== true)
    .flatMap((field): PathOption[] => {
      if (field.reference === undefined) return [];
      if (field.reference.target === USERS) return [{ path: field.name, label: labelOf(field) }];
      return (targets.get(field.reference.target)?.fields ?? [])
        .filter((child) => child.reference?.target === USERS && child.systemMaintained !== true)
        .map((child) => ({ path: `${field.name}.${child.name}`, label: `${labelOf(field)} › ${labelOf(child)}` }));
    });
}

/** One field of a path with the collection that holds it, as far as the schemas are known. */
interface Step {
  readonly name: string;
  readonly field: CollectionSchemaField | undefined;
  readonly collection: CollectionSchema | undefined;
}

export function stepsOf(path: string, root: CollectionSchema | undefined, targets: Schemas): readonly Step[] {
  let collection = root;
  return path
    .split('.')
    .filter((name) => name !== '')
    .map((name) => {
      const field = collection?.fields.find((candidate) => candidate.name === name);
      const step = { name, field, collection };
      collection = field?.reference === undefined ? undefined : targets.get(field.reference.target);
      return step;
    });
}

/** The fields whose writers choose who signs (R9): `Person (Employment)`. */
export const signerFields = (path: string, root: CollectionSchema | undefined, targets: Schemas): readonly string[] =>
  stepsOf(path, root, targets).map(({ name, field, collection }) => {
    const label = field === undefined ? name : labelOf(field);
    return collection === undefined ? label : `${label} (${collection.displayName ?? collection.name})`;
  });

/** Whether `path` ends in an encrypted field: such a value is protected without `sensitive`. */
export const reachesEncrypted = (path: string, root: CollectionSchema | undefined, targets: Schemas): boolean =>
  stepsOf(path, root, targets).at(-1)?.field?.encrypted === true;
