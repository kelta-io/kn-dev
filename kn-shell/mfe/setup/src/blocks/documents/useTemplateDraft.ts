// One config item edited in place, for the document and form template editors (kn-dev specs p6/12
// C32, p6/17 R37): the draft over the loaded version, a save of the changed members with
// `If-Match`, and the reload or overwrite a `409` offers.
import { useApi } from '@kn/sdk/react';
import { useCallback, useMemo, useState } from 'react';
import { detailOf, statusOf } from '../flows/model.ts';
import { changedMembers, type Json, type JsonObject, type Path, setAt } from './model.ts';
import { type Problem, problemsOfError } from './Preview.tsx';

export interface Loaded {
  readonly id: string;
  readonly attributes: JsonObject;
  readonly etag: string | null;
}

export async function loadTemplate(
  api: ReturnType<typeof useApi>,
  type: string,
  id: string,
  signal?: AbortSignal,
): Promise<Loaded> {
  const answer = await api.get<{ readonly data: { readonly id: string; readonly attributes: JsonObject } }>(
    `/api/${type}/${encodeURIComponent(id)}`,
    signal === undefined ? {} : { signal },
  );
  return { id: answer.data.data.id, attributes: answer.data.data.attributes, etag: answer.etag };
}

/**
 * `onReplaced` runs when the saved version replaces the draft: after a reload or a save. `explain`
 * says a refused save's problems in the admin's words, over the draft that was sent.
 */
export function useTemplateDraft(
  type: string,
  initial: Loaded,
  onReplaced?: (by: 'reload' | 'save') => void,
  explain: (problems: readonly Problem[], sent: JsonObject) => readonly Problem[] = (problems) => problems,
) {
  const api = useApi();
  const [saved, setSaved] = useState<Loaded>(initial);
  const [draft, setDraft] = useState<JsonObject>(initial.attributes);
  const [saveProblems, setSaveProblems] = useState<readonly Problem[]>([]);
  const [conflict, setConflict] = useState(false);
  const [busy, setBusy] = useState(false);
  const [refusal, setRefusal] = useState<string | null>(null);
  const changed = useMemo(() => changedMembers(draft, saved.attributes), [draft, saved]);
  const dirty = Object.keys(changed).length > 0;

  const update = useCallback(
    (path: Path, value: Json | undefined) => setDraft((current) => setAt(current, path, value) as JsonObject),
    [],
  );
  const save = async (etag: string | null = saved.etag) => {
    if (busy || !dirty) return;
    setBusy(true);
    setSaveProblems([]);
    setRefusal(null);
    try {
      const answer = await api.patch<{ readonly data: { readonly id: string; readonly attributes: JsonObject } }>(
        `/api/${type}/${encodeURIComponent(saved.id)}`,
        { data: { type, id: saved.id, attributes: changed } },
        etag === null ? {} : { ifMatch: etag },
      );
      const next = { id: saved.id, attributes: answer.data.data.attributes, etag: answer.etag };
      setSaved(next);
      setDraft(next.attributes);
      setConflict(false);
      onReplaced?.('save');
    } catch (error) {
      if (statusOf(error) === 409) setConflict(true);
      else {
        const found = explain(problemsOfError(error), draft);
        setSaveProblems(found);
        if (found.length === 0) setRefusal(detailOf(error));
      }
    } finally {
      setBusy(false);
    }
  };
  const reload = async () => {
    setConflict(false);
    try {
      const next = await loadTemplate(api, type, saved.id);
      setSaved(next);
      setDraft(next.attributes);
      setSaveProblems([]);
      onReplaced?.('reload');
    } catch (error) {
      setRefusal(detailOf(error));
    }
  };
  const overwrite = async () => {
    try {
      const current = await loadTemplate(api, type, saved.id);
      setSaved((before) => ({ ...before, etag: current.etag }));
      await save(current.etag);
    } catch (error) {
      setRefusal(detailOf(error));
    }
  };
  return { saved, draft, setDraft, update, dirty, busy, conflict, refusal, saveProblems, save, reload, overwrite };
}
