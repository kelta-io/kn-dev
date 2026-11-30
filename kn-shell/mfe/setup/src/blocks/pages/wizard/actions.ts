// The record action `core.collections.create` (spec p2/41; spec p1/11 → Collection wizard, R18, C9;
// kn-dev spec p2/04 R15): the last step of a collection's `kn.collection-wizard`. One `POST
// /api/collection-definitions`, then one object grant per profile given access; a failed grant
// keeps the collection and is reported by profile. A refused definition's errors go back to their
// inputs and field rows. `kn.collection-wizard` names the action in its `submit` prop and finds it here, in the
// same bundle; the expose of the same key gives it a catalog entry, so an author's limits apply.
import { type ApiClient, isApiError, type JsonApiResource, recordPath } from '@kn/sdk';
import type { FieldTypes } from '../../../core/fields.ts';
import { anyFlag, type Flags, OBJECT_GRANTS, refOf, wizardGrantWrites } from '../../../core/profiles/grants.ts';
import type { CollectionDraft } from './context.tsx';
import { type DefineErrors, defineBody, defineErrors, displayFieldOf, NO_DEFINE_ERRORS } from './steps.ts';

export type SubmitOutcome =
  /** Created, every grant written: open the record. */
  | { readonly kind: 'done'; readonly id: string }
  /** Created, but these profiles' grants failed. */
  | {
      readonly kind: 'partial';
      readonly id: string;
      readonly failed: readonly { readonly id: string; readonly name: string }[];
    }
  /** Refused: nothing was created. */
  | { readonly kind: 'refused'; readonly errors: DefineErrors };

export interface SubmitContext {
  readonly client: ApiClient;
  readonly types: FieldTypes | undefined;
  /** The message a refusal without detail shows. */
  readonly fallback: string;
}

export interface WizardSubmitAction {
  readonly key: string;
  run(draft: CollectionDraft, context: SubmitContext): Promise<SubmitOutcome>;
}

export const collectionCreateAction: WizardSubmitAction = {
  key: 'core.collections.create',
  async run(draft, { client, types, fallback }) {
    let id: string;
    try {
      const response = await client.post<{ data: JsonApiResource }>(
        '/api/collection-definitions',
        defineBody(draft.basics, draft.fields, displayFieldOf(draft.displayField, draft.fields, types), types),
      );
      // Spec p2/40: the definition resource links its `collections` record.
      id = refOf(response.data.data, 'collection') || response.data.data.id;
    } catch (error) {
      return {
        kind: 'refused',
        errors: isApiError(error) ? defineErrors(error, fallback) : { ...NO_DEFINE_ERRORS, summary: [fallback] },
      };
    }
    const chosen = new Map<string, Flags>(
      Object.entries(draft.grants ?? {})
        .filter(([, grant]) => anyFlag(grant.flags))
        .map(([profile, grant]) => [profile, grant.flags]),
    );
    const failed: { id: string; name: string }[] = [];
    for (const { profile, body } of wizardGrantWrites(id, chosen)) {
      try {
        await client.post(recordPath(OBJECT_GRANTS), body);
      } catch {
        failed.push({ id: profile, name: draft.grants?.[profile]?.name ?? profile });
      }
    }
    return failed.length === 0 ? { kind: 'done', id } : { kind: 'partial', id, failed };
  },
};

/** The submit actions a wizard of this bundle may name. */
export const SUBMIT_ACTIONS: Readonly<Record<string, WizardSubmitAction>> = {
  [collectionCreateAction.key]: collectionCreateAction,
};
