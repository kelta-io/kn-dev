// `kn.documents` (kn-dev spec p6/12 C30): a record's generated PDF documents, as a shell view
// block an admin places on a record page (bind `collection` and `record` to the page's route). It
// lists the record's documents, newest first; shows Generate PDF only when
// `GET /api/document-template-options` answers a template (one generates directly, several open a
// picker), with one idempotency key per click, so a retried request after a lost answer returns
// the same document; opens a document in a viewer of its page images; downloads the PDF through
// the shell's API client (`download`: a plain link would send no token) and saves it; and deletes
// with a confirm when the caller holds `DELETE_DOCUMENTS`. Every call is the member's own: no
// flow, no adapter.
import { ConfirmDialog, useBlocks } from '@kn/blocks';
import type { ViewComponentProps } from '@kn/blocks/view-runtime';
import { type ApiClient, isApiError } from '@kn/sdk';
import { useApi } from '@kn/sdk/react';
import { Button, Dialog, ErrorMessage, Icon, toast, useT } from '@kn/ui';
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query';
import { type ReactNode, useState } from 'react';

export const GENERATE_DOCUMENTS = 'GENERATE_DOCUMENTS';
export const DELETE_DOCUMENTS = 'DELETE_DOCUMENTS';

/** A `documents` resource, as the list and the create answer it. */
export interface DocumentRow {
  readonly id: string;
  readonly name: string;
  readonly template: string;
  readonly pageCount: number;
  readonly viewerPages: number;
  readonly generatedBy: string | null;
  readonly createdAt: string;
}

/** A `document-template-options` resource. */
export interface TemplateOption {
  readonly key: string;
  readonly label: string;
  readonly description: string | null;
}

interface Resource {
  readonly id: string;
  readonly attributes?: Readonly<Record<string, unknown>>;
}

const text = (value: unknown): string => (typeof value === 'string' ? value : '');
const count = (value: unknown): number => (typeof value === 'number' && Number.isInteger(value) ? value : 0);

export function documentOf(resource: Resource): DocumentRow {
  const a = resource.attributes ?? {};
  const by = a.generatedBy;
  return {
    id: resource.id,
    name: text(a.name),
    template: text(a.template),
    pageCount: count(a.pageCount),
    viewerPages: count(a.viewerPages),
    generatedBy:
      typeof by === 'object' && by !== null && typeof (by as { id?: unknown }).id === 'string'
        ? (by as { id: string }).id
        : null,
    createdAt: text(a.createdAt),
  };
}

function optionOf(resource: Resource): TemplateOption {
  const a = resource.attributes ?? {};
  return {
    key: text(a.key) || resource.id,
    label: text(a.label) || resource.id,
    description: typeof a.description === 'string' ? a.description : null,
  };
}

/** A page image is shown only as an inline PNG: never a URL the browser would fetch. */
export function pageImage(value: unknown): string | null {
  return typeof value === 'string' && value.startsWith('data:image/png;base64,') ? value : null;
}

/** A fresh idempotency key: one per click, never reused (C30). */
export function newIdempotencyKey(): string {
  return crypto.randomUUID();
}

/** Hands `blob` to the browser's save as `name` (a short-lived object URL, revoked at once). */
export function saveFile(blob: Blob, name: string): void {
  const url = URL.createObjectURL(blob);
  const link = document.createElement('a');
  link.href = url;
  link.download = name;
  link.rel = 'noopener';
  document.body.append(link);
  try {
    link.click();
  } finally {
    link.remove();
    URL.revokeObjectURL(url);
  }
}

const keys = {
  list: (slug: string, collection: string, record: string) => ['kn', slug, 'documents', collection, record] as const,
  options: (slug: string, collection: string) => ['kn', slug, 'document-template-options', collection] as const,
  page: (slug: string, id: string, number: number) => ['kn', slug, 'document-pages', id, number] as const,
  users: (slug: string, ids: readonly string[]) => ['kn', slug, 'documents', 'users', ...ids] as const,
};

async function readDocuments(client: ApiClient, collection: string, record: string): Promise<DocumentRow[]> {
  const answer = await client.get<{ data: Resource[] }>('/api/documents', {
    query: [
      ['filter[collection]', collection],
      ['filter[record]', record],
      ['page[size]', '100'],
    ],
  });
  return answer.data.data.map(documentOf);
}

async function readOptions(client: ApiClient, collection: string): Promise<TemplateOption[]> {
  const answer = await client.get<{ data: Resource[] }>('/api/document-template-options', {
    query: [['filter[collection]', collection]],
  });
  return answer.data.data.map(optionOf);
}

/** The authors' emails the caller may read; an unreadable `users` leaves them out. */
async function readAuthors(client: ApiClient, ids: readonly string[]): Promise<ReadonlyMap<string, string>> {
  if (ids.length === 0) return new Map();
  try {
    const answer = await client.get<{ data: Resource[] }>('/api/users', {
      query: [
        ['filter[id][in]', ids.join(',')],
        ['fields[users]', 'email'],
        ['page[size]', String(ids.length)],
      ],
    });
    return new Map(answer.data.data.map((user) => [user.id, text(user.attributes?.email)]));
  } catch {
    return new Map();
  }
}

function when(createdAt: string): string {
  const date = new Date(createdAt);
  return Number.isNaN(date.getTime())
    ? createdAt
    : new Intl.DateTimeFormat(undefined, { dateStyle: 'medium', timeStyle: 'short' }).format(date);
}

export function DocumentsBlock({ props, testId }: ViewComponentProps): ReactNode {
  const t = useT();
  const client = useApi();
  const queries = useQueryClient();
  const { permissions } = useBlocks();
  const collection = typeof props.collection === 'string' ? props.collection : '';
  const record = typeof props.record === 'string' ? props.record : '';
  const ready = collection !== '' && record !== '';
  const mayGenerate = permissions.systemPermissions[GENERATE_DOCUMENTS] === true;
  const mayDelete = permissions.systemPermissions[DELETE_DOCUMENTS] === true;
  const [picking, setPicking] = useState(false);
  const [open, setOpen] = useState<DocumentRow | null>(null);
  const [deleting, setDeleting] = useState<DocumentRow | null>(null);

  const documents = useQuery({
    queryKey: keys.list(client.slug, collection, record),
    queryFn: () => readDocuments(client, collection, record),
    enabled: ready,
  });
  const options = useQuery({
    queryKey: keys.options(client.slug, collection),
    queryFn: () => readOptions(client, collection),
    enabled: ready && mayGenerate,
  });
  const authorIds = [
    ...new Set((documents.data ?? []).map((row) => row.generatedBy).filter((id): id is string => id !== null)),
  ].sort();
  const authors = useQuery({
    queryKey: keys.users(client.slug, authorIds),
    queryFn: () => readAuthors(client, authorIds),
    enabled: authorIds.length > 0,
  });

  const generate = useMutation({
    mutationFn: async (template: string) => {
      const answer = await client.post<{ data: Resource }>('/api/documents', {
        data: {
          type: 'documents',
          attributes: { template, collection, record, idempotencyKey: newIdempotencyKey() },
        },
      });
      return documentOf(answer.data.data);
    },
    onSuccess: async (row) => {
      setPicking(false);
      toast(t('shell.documents.generated'), 'success');
      await queries.invalidateQueries({ queryKey: keys.list(client.slug, collection, record) });
      setOpen(row);
    },
    onError: () => toast(t('shell.documents.generateFailed'), 'danger'),
  });

  if (!ready) {
    return null;
  }
  const usable = options.data ?? [];
  const onGenerate = (): void => {
    const [only] = usable;
    if (usable.length === 1 && only !== undefined) {
      generate.mutate(only.key);
    } else {
      setPicking(true);
    }
  };

  return (
    <section data-testid={testId ?? 'documents-block'} className="flex flex-col gap-3">
      <div className="flex items-center justify-between gap-2">
        <h2 className="font-semibold text-base">{t('shell.documents.title')}</h2>
        {usable.length === 0 ? null : (
          <Button size="sm" onClick={onGenerate} disabled={generate.isPending} testId="documents-generate">
            <Icon name="file-plus" />
            {generate.isPending ? t('shell.documents.generating') : t('shell.documents.generate')}
          </Button>
        )}
      </div>
      {documents.isError ? (
        <ErrorMessage
          testId="documents-error"
          title={t('shell.documents.failed')}
          requestId={isApiError(documents.error) ? documents.error.requestId : null}
          onRetry={() => void documents.refetch()}
        />
      ) : documents.data === undefined ? null : documents.data.length === 0 ? (
        <p data-testid="documents-empty" className="text-muted-fg text-sm">
          {t('shell.documents.empty')}
        </p>
      ) : (
        <ul data-testid="documents-list" className="flex flex-col divide-y divide-border">
          {documents.data.map((row) => {
            const author = row.generatedBy === null ? undefined : authors.data?.get(row.generatedBy);
            return (
              <li key={row.id} data-testid="documents-row" className="flex items-center justify-between gap-2 py-2">
                <div className="flex min-w-0 flex-col">
                  <Button variant="link" className="justify-start px-0" onClick={() => setOpen(row)}>
                    <span className="sr-only">{t('shell.documents.open', { name: row.name })}</span>
                    <span aria-hidden="true" className="truncate">
                      {row.name}
                    </span>
                  </Button>
                  <span className="text-muted-fg text-xs">
                    {t('shell.documents.meta', {
                      template: row.template,
                      pages: t('shell.documents.pages', { count: row.pageCount }),
                      when: when(row.createdAt),
                    })}
                    {author === undefined || author === '' ? null : ` · ${t('shell.documents.by', { user: author })}`}
                  </span>
                </div>
                {mayDelete ? (
                  <Button
                    variant="ghost"
                    size="sm"
                    onClick={() => setDeleting(row)}
                    testId="documents-delete"
                    aria-label={`${t('shell.documents.delete')} ${row.name}`}
                  >
                    <Icon name="trash-2" />
                  </Button>
                ) : null}
              </li>
            );
          })}
        </ul>
      )}
      <Dialog open={picking} onOpenChange={setPicking} title={t('shell.documents.pick')} testId="documents-picker">
        <ul className="flex flex-col gap-2">
          {usable.map((option) => (
            <li key={option.key}>
              <Button
                variant="secondary"
                className="w-full flex-col items-start"
                disabled={generate.isPending}
                onClick={() => generate.mutate(option.key)}
              >
                <span>{option.label}</span>
                {option.description === null ? null : (
                  <span className="text-muted-fg text-xs">{option.description}</span>
                )}
              </Button>
            </li>
          ))}
        </ul>
      </Dialog>
      {open === null ? null : <Viewer document={open} onClose={() => setOpen(null)} />}
      {deleting === null ? null : (
        <ConfirmDialog
          open
          onOpenChange={(next) => {
            if (!next) setDeleting(null);
          }}
          title={t('shell.documents.deleteTitle', { name: deleting.name })}
          description={t('shell.documents.deleteDescription')}
          onConfirm={async () => {
            await client.delete(`/api/documents/${encodeURIComponent(deleting.id)}`);
          }}
          onDone={() => {
            toast(t('shell.documents.deleted'), 'success');
            setDeleting(null);
            void queries.invalidateQueries({ queryKey: keys.list(client.slug, collection, record) });
          }}
        />
      )}
    </section>
  );
}

/** The viewer dialog: one page image at a time, paging, and Download. */
function Viewer({ document: row, onClose }: { readonly document: DocumentRow; readonly onClose: () => void }) {
  const t = useT();
  const client = useApi();
  const [number, setNumber] = useState(1);
  const [downloading, setDownloading] = useState(false);
  const id = encodeURIComponent(row.id);
  const page = useQuery({
    queryKey: keys.page(client.slug, row.id, number),
    queryFn: async () => {
      const answer = await client.get<{ data: Resource }>(`/api/documents/${id}/pages/${number}`);
      return pageImage(answer.data.data.attributes?.image);
    },
    enabled: row.viewerPages > 0,
    staleTime: Number.POSITIVE_INFINITY,
  });

  async function download(): Promise<void> {
    setDownloading(true);
    try {
      const file = await client.download(`/api/documents/${id}/file`, { accept: 'application/pdf' });
      saveFile(file.blob, file.fileName ?? `${row.name}.pdf`);
    } catch {
      toast(t('shell.documents.downloadFailed'), 'danger');
    } finally {
      setDownloading(false);
    }
  }

  return (
    <Dialog
      open
      onOpenChange={(next) => {
        if (!next) onClose();
      }}
      title={row.name}
      testId="documents-viewer"
      className="w-[min(56rem,calc(100vw-2rem))]"
      footer={
        <Button onClick={() => void download()} disabled={downloading} testId="documents-download">
          <Icon name="download" />
          {t('shell.documents.download')}
        </Button>
      }
    >
      {row.viewerPages === 0 ? (
        <p className="text-muted-fg text-sm">{t('shell.documents.noPages')}</p>
      ) : (
        <div className="flex flex-col items-center gap-2">
          {page.isError ? (
            <ErrorMessage title={t('shell.documents.pageFailed')} onRetry={() => void page.refetch()} />
          ) : page.data === undefined || page.data === null ? null : (
            <img
              src={page.data}
              alt={t('shell.documents.pageAlt', { number })}
              data-testid="documents-page"
              className="max-h-[70vh] w-auto border border-border"
            />
          )}
          <div className="flex items-center gap-2">
            <Button
              variant="ghost"
              size="icon"
              aria-label={t('shell.documents.previous')}
              disabled={number <= 1}
              onClick={() => setNumber((n) => n - 1)}
            >
              <Icon name="chevron-left" />
            </Button>
            <span className="text-sm">{t('shell.documents.page', { number, count: row.viewerPages })}</span>
            <Button
              variant="ghost"
              size="icon"
              aria-label={t('shell.documents.next')}
              disabled={number >= row.viewerPages}
              onClick={() => setNumber((n) => n + 1)}
            >
              <Icon name="chevron-right" />
            </Button>
          </div>
        </div>
      )}
    </Dialog>
  );
}
