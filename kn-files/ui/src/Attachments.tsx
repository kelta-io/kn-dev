// `kn-files.attachments` (kn-dev spec p6/04 C15): one record's attachments. It lists them, uploads
// (hash in the browser, create, `PUT` to the store, complete), downloads (a link, then a
// navigation) and deletes after a confirm. The upload and delete controls show until a create or
// delete answers `403 ATTACHMENT_PARENT_NOT_EDITABLE`: no cheaper source tells a component whether
// the caller may update one record, and the server decides either way. Every value is text.
import { useApi } from '@kn/sdk/react';
import type { ModuleComponentProps } from '@kn/shell-api';
import { useT } from '@kn/ui';
import { type ChangeEvent, useEffect, useId, useState } from 'react';
import {
  type Answer,
  type AttachmentRow,
  completeAttachment,
  createAttachment,
  declaredType,
  deleteAttachment,
  downloadLink,
  formatSize,
  listAttachments,
  MAX_BROWSER_BYTES,
  notEditable,
  putFile,
  sha256Hex,
} from './api.ts';

type ListState = { readonly kind: 'loading' } | Answer<readonly AttachmentRow[]>;

const prop = (value: unknown): string => (typeof value === 'string' ? value : '');

export function Attachments({ testId, props }: ModuleComponentProps) {
  const t = useT();
  const api = useApi();
  const inputId = useId();
  const collection = prop(props.collection);
  const recordId = prop(props.record);
  const [list, setList] = useState<ListState>({ kind: 'loading' });
  const [reload, setReload] = useState(0);
  const [editable, setEditable] = useState(true);
  const [busy, setBusy] = useState<string | undefined>(undefined);
  const [error, setError] = useState<string | undefined>(undefined);
  const [confirming, setConfirming] = useState<string | undefined>(undefined);

  // biome-ignore lint/correctness/useExhaustiveDependencies: `reload` asks for the list again
  useEffect(() => {
    if (collection === '' || recordId === '') {
      setList({ kind: 'ok', value: [] });
      return undefined;
    }
    const controller = new AbortController();
    setList({ kind: 'loading' });
    listAttachments(api, collection, recordId, controller.signal).then(
      (answer) => {
        if (!controller.signal.aborted) {
          setList(answer);
        }
      },
      () => {
        if (!controller.signal.aborted) {
          setList({ kind: 'failed', status: 0, code: undefined, detail: undefined });
        }
      },
    );
    return () => controller.abort();
  }, [api, collection, recordId, reload]);

  /** The error text of a failed answer: its detail, else its code, else the generic message. */
  const problem = (answer: Answer<unknown>): string =>
    answer.kind === 'failed' ? (answer.detail ?? answer.code ?? t('module.kn-files.error')) : '';

  /** A failed write: a `403` of a parent that cannot be edited hides the controls, quietly. */
  const refused = (answer: Answer<unknown>): void => {
    if (notEditable(answer)) {
      setEditable(false);
      return;
    }
    setError(problem(answer));
  };

  async function upload(file: File): Promise<void> {
    setError(undefined);
    if (file.size > MAX_BROWSER_BYTES) {
      setError(t('module.kn-files.too-large'));
      return;
    }
    setBusy(t('module.kn-files.uploading', { name: file.name }));
    try {
      const created = await createAttachment(api, {
        collection,
        record: recordId,
        name: file.name,
        size: file.size,
        declaredType: declaredType(file),
        sha256: await sha256Hex(file),
      });
      if (created.kind !== 'ok') {
        refused(created);
        return;
      }
      if (!(await putFile(created.value.upload, file))) {
        setError(t('module.kn-files.upload-failed'));
        return;
      }
      const completed = await completeAttachment(api, created.value.id);
      if (completed.kind !== 'ok') {
        refused(completed);
        return;
      }
      setReload((n) => n + 1);
    } catch {
      setError(t('module.kn-files.error'));
    } finally {
      setBusy(undefined);
    }
  }

  function chosen(event: ChangeEvent<HTMLInputElement>): void {
    const file = event.target.files?.[0];
    event.target.value = '';
    if (file !== undefined) {
      void upload(file);
    }
  }

  async function download(row: AttachmentRow): Promise<void> {
    setError(undefined);
    const answer = await downloadLink(api, row.id);
    if (answer.kind === 'ok') {
      window.location.assign(answer.value);
    } else {
      setError(problem(answer));
    }
  }

  async function remove(row: AttachmentRow): Promise<void> {
    setError(undefined);
    setConfirming(undefined);
    const answer = await deleteAttachment(api, row.id);
    if (answer.kind === 'ok') {
      setReload((n) => n + 1);
    } else {
      refused(answer);
    }
  }

  return (
    <section data-testid={testId} aria-label={t('module.kn-files.title')}>
      <div aria-live="polite">
        {busy !== undefined && <p data-testid="kn-files-status">{busy}</p>}
        {error !== undefined && (
          <p data-testid="kn-files-error" role="alert">
            {error}
          </p>
        )}
      </div>
      {editable && (
        <p>
          <label htmlFor={inputId}>{t('module.kn-files.upload')}</label>{' '}
          <input
            id={inputId}
            type="file"
            data-testid="kn-files-upload"
            disabled={busy !== undefined}
            onChange={chosen}
          />
        </p>
      )}
      {list.kind === 'loading' && <p>{t('module.kn-files.loading')}</p>}
      {list.kind === 'failed' && <p data-testid="kn-files-error">{problem(list)}</p>}
      {list.kind === 'ok' && list.value.length === 0 && (
        <p data-testid="kn-files-empty">{t('module.kn-files.empty')}</p>
      )}
      {list.kind === 'ok' && list.value.length > 0 && (
        <table>
          <thead>
            <tr>
              <th scope="col">{t('module.kn-files.column.name')}</th>
              <th scope="col">{t('module.kn-files.column.size')}</th>
              <th scope="col">{t('module.kn-files.column.added')}</th>
              <th scope="col">
                <span hidden>{t('module.kn-files.column.actions')}</span>
              </th>
            </tr>
          </thead>
          <tbody>
            {list.value.map((row) => (
              <tr key={row.id} data-testid="kn-files-attachment-row">
                <td>{row.name}</td>
                <td>{formatSize(row.size)}</td>
                <td>{row.storedAt ?? row.createdAt}</td>
                <td>
                  <button type="button" data-testid="kn-files-download" onClick={() => void download(row)}>
                    {t('module.kn-files.download')}
                  </button>
                  {editable && confirming !== row.id && (
                    <button type="button" data-testid="kn-files-delete" onClick={() => setConfirming(row.id)}>
                      {t('module.kn-files.delete')}
                    </button>
                  )}
                  {editable && confirming === row.id && (
                    <>
                      <button type="button" data-testid="kn-files-confirm-delete" onClick={() => void remove(row)}>
                        {t('module.kn-files.delete.confirm', { name: row.name })}
                      </button>
                      <button type="button" onClick={() => setConfirming(undefined)}>
                        {t('module.kn-files.delete.cancel')}
                      </button>
                    </>
                  )}
                </td>
              </tr>
            ))}
          </tbody>
        </table>
      )}
    </section>
  );
}
