// One config item edited in place, for the document and form template editors (kn-dev specs p6/12
// C32, p6/17 R37): its edit session (p8/45 R1), whose save is one `PATCH` of the changed members
// with `If-Match`, and a refusal's problems by pointer.
import { useBlocks } from '@kn/blocks';
import { changedMembers, draftKey, EditSession, type Loaded, useEditSession } from '@kn/blocks/design';
import { useApi } from '@kn/sdk/react';
import { useCallback, useMemo, useState } from 'react';
import { detailOf } from '../flows/model.ts';
import { type Json, type JsonObject, type Path, setAt } from './model.ts';
import { type Problem, problemsOfError } from './Preview.tsx';

/** What the server writes itself, or never changes after the first save: no edit, and no conflict. */
const NOT_EDITED = ['key', 'createdAt', 'createdBy', 'updatedAt', 'updatedBy'] as const;

/** What a save of `now` sends; null for nothing. */
export const templateChanges = (now: JsonObject, base: JsonObject): Partial<JsonObject> | null =>
  changedMembers(now, base, NOT_EDITED);

export type LoadedTemplate = Loaded<JsonObject>;

interface Answer {
  readonly data: { readonly attributes: JsonObject };
}

export async function loadTemplate(
  api: ReturnType<typeof useApi>,
  type: string,
  id: string,
  signal?: AbortSignal,
): Promise<LoadedTemplate> {
  const answer = await api.get<Answer>(
    `/api/${type}/${encodeURIComponent(id)}`,
    signal === undefined ? {} : { signal },
  );
  return { value: answer.data.data.attributes, etag: answer.etag };
}

const asSent: (problems: readonly Problem[]) => readonly Problem[] = (problems) => problems;

/** `explain` says a refused save's problems in the admin's words, over the draft that was sent. */
export function useTemplateDraft(
  type: string,
  id: string,
  initial: LoadedTemplate,
  explain: (problems: readonly Problem[], sent: JsonObject) => readonly Problem[] = asSent,
) {
  const api = useApi();
  const { editing, userId } = useBlocks();
  const [session] = useState(
    () =>
      new EditSession<JsonObject>(
        {
          port: {
            load: () => loadTemplate(api, type, id),
            save: async ({ changes, etag }) => {
              const answer = await api.patch<Answer>(
                `/api/${type}/${encodeURIComponent(id)}`,
                { data: { type, id, attributes: changes } },
                etag === null ? {} : { ifMatch: etag },
              );
              return { value: answer.data.data.attributes, etag: answer.etag };
            },
            changed: templateChanges,
          },
          storage: editing?.drafts ?? null,
          now: () => Date.now(),
        },
        initial,
        { key: draftKey(type, id, userId ?? '') },
      ),
  );
  const state = useEditSession(session);
  const { refusal, saving } = state;
  const draft = state.history.present;
  const saveProblems = useMemo(
    () => (refusal === null ? [] : explain(problemsOfError(refusal.error), refusal.sent)),
    [explain, refusal],
  );
  /** Something added, moved, copied or removed: a step of its own. */
  const change = useCallback(
    (next: JsonObject | ((now: JsonObject) => JsonObject)) => session.edit(next, true),
    [session],
  );
  const update = useCallback(
    (path: Path, value: Json | undefined) => session.edit((now) => setAt(now, path, value) as JsonObject),
    [session],
  );
  return {
    session,
    state,
    /** The item as it is saved. */
    saved: state.base ?? draft,
    draft,
    change,
    update,
    dirty: session.dirty,
    busy: saving,
    saveProblems,
    refusal: refusal === null || saveProblems.length > 0 ? null : detailOf(refusal.error),
  };
}
