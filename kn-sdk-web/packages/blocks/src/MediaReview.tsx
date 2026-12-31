import type { ApiClient, JsonApiResource } from '@kn/sdk';
import { collectionSchemaQuery, useApi, useRecord } from '@kn/sdk/react';
import { Button, createTranslate, type Translate, useLocale, useMessages, useT } from '@kn/ui';
import { useQuery } from '@tanstack/react-query';
import { useEffect, useMemo, useRef, useState } from 'react';
import { displayValue } from './fields.ts';
import { mediaReviewMessages } from './MediaReview.messages.ts';

type ReviewTab = 'pending' | 'published';
type Decision = 'approve' | 'reject' | 'revoke';
interface ReviewItem {
  readonly id: string;
  readonly attributes: {
    readonly status: 'AWAITING_APPROVAL' | 'PUBLISHED';
    readonly origin: 'guest' | 'member' | 'import';
    readonly caption: string | null;
    readonly catalogCollection: string;
    readonly catalogRecord: string;
    readonly createdAt: string;
    readonly expiresAt: string | null;
    readonly publicId?: string;
  };
}
interface ReviewPage {
  readonly data: readonly ReviewItem[];
  readonly meta?: { readonly nextCursor?: string };
}
interface CollectionChoice {
  readonly name: string;
  readonly label: string;
}
const IMAGE_LIMIT = 25 * 1024 * 1024;
// biome-ignore lint/plugin: P6/15 admission and publication IDs are opaque UUIDv4 capabilities, not record wire IDs.
const PUBLIC_ID = /^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/;
const IMAGE_TYPES = ['image/png', 'image/jpeg', 'image/gif', 'image/webp'];
const uploadPath = (api: ApiClient) => `/${api.slug}/modules/kn-files/public-media-uploads`;

async function configuredCollections(api: ApiClient, signal: AbortSignal): Promise<CollectionChoice[]> {
  const settings = await api.get<{ readonly data: readonly JsonApiResource[] }>('/api/admin/settings', {
    query: { 'filter[key][in]': 'files.public-media-policies' },
    signal,
  });
  const policies = settings.data.data.find((row) => row.attributes?.key === 'files.public-media-policies')?.attributes
    ?.value;
  if (!Array.isArray(policies)) return [];
  const ids = [
    ...new Set(
      policies.flatMap((policy: { collectionId?: unknown }) =>
        typeof policy?.collectionId === 'string' ? [policy.collectionId] : [],
      ),
    ),
  ];
  if (ids.length === 0) return [];
  const response = await api.get<{ readonly data: readonly JsonApiResource[] }>('/api/collections', {
    query: { 'filter[id][in]': ids.join(','), 'page[size]': 100 },
    signal,
  });
  return response.data.data
    .flatMap((row) => {
      const name = row.attributes?.name;
      if (typeof name !== 'string' || !ids.includes(row.id)) return [];
      const label = row.attributes?.displayName;
      return [{ name, label: typeof label === 'string' && label ? label : name }];
    })
    .sort((left, right) => left.label.localeCompare(right.label));
}

async function reviewPage(
  api: ApiClient,
  collection: string,
  tab: ReviewTab,
  cursor: string | undefined,
  signal: AbortSignal,
): Promise<ReviewPage> {
  const query: [string, string][] = [
    ['collection', collection],
    ['status', tab],
  ];
  if (cursor) query.push(['cursor', cursor]);
  const answer = await api.moduleRoute({
    method: 'GET',
    path: uploadPath(api),
    query,
    signal,
    headers: { accept: 'application/vnd.api+json' },
  });
  if (answer.status !== 200) throw new Error(String(answer.status));
  const page = JSON.parse(new TextDecoder().decode(answer.body)) as ReviewPage;
  if (!Array.isArray(page.data) || page.data.length > 50 || page.data.some((item) => !PUBLIC_ID.test(item.id)))
    throw new Error('Invalid page');
  return page;
}

function asDataImage(bytes: ArrayBuffer, type: string): Promise<string> {
  return new Promise((resolve, reject) => {
    const reader = new FileReader();
    reader.onload = () =>
      typeof reader.result === 'string' ? resolve(reader.result) : reject(new Error('Image unavailable'));
    reader.onerror = () => reject(new Error('Image unavailable'));
    reader.readAsDataURL(new Blob([bytes], { type }));
  });
}

function useMediaReviewT(): Translate {
  const translate = useT();
  const messages = useMessages();
  const locale = useLocale();
  const fallback = useMemo(() => createTranslate(mediaReviewMessages, locale), [locale]);
  return (key, vars) => (Object.hasOwn(messages, key) ? translate(key, vars) : fallback(key, vars));
}

/** The preview is requested only while its card is visible and is released when it leaves the viewport. */
function ReviewImage({ id }: { readonly id: string }) {
  const t = useMediaReviewT();
  const api = useApi();
  const frame = useRef<HTMLDivElement>(null);
  const [visible, setVisible] = useState(false);
  const [src, setSrc] = useState<string>();
  const [failed, setFailed] = useState(false);
  useEffect(() => {
    const element = frame.current;
    if (!element || typeof IntersectionObserver === 'undefined') {
      setVisible(true);
      return;
    }
    const observer = new IntersectionObserver(([entry]) => setVisible(entry?.isIntersecting ?? false));
    observer.observe(element);
    return () => observer.disconnect();
  }, []);
  useEffect(() => {
    setSrc(undefined);
    setFailed(false);
    if (!visible) return;
    const controller = new AbortController();
    void (async () => {
      const answer = await api.moduleRoute({
        method: 'GET',
        path: `${uploadPath(api)}/${id}/content`,
        maxBodyBytes: IMAGE_LIMIT,
        signal: controller.signal,
      });
      const type = answer.headers.get('content-type')?.split(';')[0] ?? '';
      if (
        answer.status !== 200 ||
        !IMAGE_TYPES.includes(type) ||
        answer.body.byteLength === 0 ||
        answer.body.byteLength > IMAGE_LIMIT
      )
        throw new Error('Image unavailable');
      const image = await asDataImage(answer.body, type);
      if (!controller.signal.aborted) setSrc(image);
    })().catch(() => {
      if (!controller.signal.aborted) setFailed(true);
    });
    return () => controller.abort();
  }, [api, id, visible]);
  return (
    <div
      ref={frame}
      className="flex aspect-[4/3] items-center justify-center overflow-hidden rounded-md bg-muted"
      data-testid="kn-media-review-image"
    >
      {src ? (
        <img className="h-full w-full object-contain" src={src} alt={t('blocks.mediaReview.image')} />
      ) : (
        <span className="text-sm text-muted-fg">
          {t(failed ? 'blocks.mediaReview.imageUnavailable' : 'blocks.mediaReview.imageLoading')}
        </span>
      )}
    </div>
  );
}

function CatalogLabel({ item }: { readonly item: ReviewItem }) {
  const api = useApi();
  const { catalogCollection, catalogRecord } = item.attributes;
  const schema = useQuery(collectionSchemaQuery(api, catalogCollection));
  const record = useRecord(catalogCollection, catalogRecord);
  const resource = record.data?.record as JsonApiResource | undefined;
  return <span>{resource ? (resource.meta?.displayLabel ?? displayValue(resource, schema.data)) : catalogRecord}</span>;
}

async function decide(api: ApiClient, item: ReviewItem, decision: Decision): Promise<number> {
  if (decision === 'revoke') {
    const id = item.attributes.publicId;
    if (!id || !PUBLIC_ID.test(id)) return 404;
    const answer = await api.moduleRoute({
      method: 'DELETE',
      path: `/${api.slug}/modules/kn-files/public-media-publications/${id}`,
    });
    return answer.status;
  }
  const answer = await api.moduleRoute({
    method: 'POST',
    path: `${uploadPath(api)}/${item.id}/approvals`,
    headers: { 'content-type': 'application/vnd.api+json', accept: 'application/vnd.api+json' },
    body: JSON.stringify({ data: { type: 'public-media-approvals', attributes: { decision } } }),
  });
  return answer.status;
}

/** Setup-only native Files moderation. The API retains each decision's independent authority. */
export function MediaReview() {
  const api = useApi();
  const t = useMediaReviewT();
  const locale = useLocale();
  const choices = useQuery({
    queryKey: ['media-review', api.slug, 'collections'],
    queryFn: ({ signal }) => configuredCollections(api, signal),
    retry: false,
  });
  const [collection, setCollection] = useState('');
  const [tab, setTab] = useState<ReviewTab>('pending');
  const [cursors, setCursors] = useState<(string | undefined)[]>([undefined]);
  const [selected, setSelected] = useState<ReadonlySet<string>>(new Set());
  const [failures, setFailures] = useState<ReadonlyMap<string, number>>(new Map());
  const [busy, setBusy] = useState(false);
  const current = choices.data?.some((choice) => choice.name === collection)
    ? collection
    : (choices.data?.[0]?.name ?? '');
  const cursor = cursors[cursors.length - 1];
  const page = useQuery({
    queryKey: ['media-review', api.slug, current, tab, cursor],
    queryFn: ({ signal }) => reviewPage(api, current, tab, cursor, signal),
    enabled: !!current,
    retry: false,
  });
  const items = page.data?.data ?? [];
  const reset = () => {
    setCursors([undefined]);
    setSelected(new Set());
    setFailures(new Map());
  };
  const date = (value: string) =>
    new Intl.DateTimeFormat(locale, { dateStyle: 'medium', timeStyle: 'short' }).format(new Date(value));
  const toggle = (id: string) =>
    setSelected((previous) => {
      const next = new Set(previous);
      if (next.has(id)) next.delete(id);
      else next.add(id);
      return next;
    });
  const run = async (rows: readonly ReviewItem[], decision: Decision) => {
    if (busy || rows.length === 0) return;
    setBusy(true);
    const unsuccessful = new Map<string, number>();
    try {
      for (let index = 0; index < rows.length; index += 4) {
        await Promise.all(
          rows.slice(index, index + 4).map(async (item) => {
            try {
              const status = await decide(api, item, decision);
              if (status < 200 || status >= 300) unsuccessful.set(item.id, status);
            } catch {
              unsuccessful.set(item.id, 0);
            }
          }),
        );
      }
      setFailures(unsuccessful);
      setSelected(new Set(unsuccessful.keys()));
      // A decision may invalidate the current page cursor. Return to its first page.
      setCursors([undefined]);
      await page.refetch();
    } finally {
      setBusy(false);
    }
  };
  return (
    <section data-testid="kn-media-review" className="flex flex-col gap-4" aria-label={t('blocks.mediaReview.title')}>
      <div className="flex flex-wrap items-end gap-3">
        <label className="flex flex-col gap-1 text-sm font-medium">
          {t('blocks.mediaReview.collection')}
          <select
            data-testid="kn-media-review-collection"
            className="rounded-md border border-border bg-surface px-3 py-2"
            value={current}
            disabled={busy || choices.isPending || !current}
            onChange={(event) => {
              setCollection(event.target.value);
              reset();
            }}
          >
            {!current && <option value="">{t('blocks.mediaReview.noCollections')}</option>}
            {choices.data?.map((choice) => (
              <option key={choice.name} value={choice.name}>
                {choice.label}
              </option>
            ))}
          </select>
        </label>
        <fieldset className="flex gap-2">
          <legend className="sr-only">{t('blocks.mediaReview.status')}</legend>
          {(['pending', 'published'] as const).map((value) => (
            <Button
              key={value}
              variant={tab === value ? 'primary' : 'secondary'}
              aria-pressed={tab === value}
              disabled={busy}
              data-testid={`kn-media-review-${value}`}
              onClick={() => {
                setTab(value);
                reset();
              }}
            >
              {t(`blocks.mediaReview.${value}`)}
            </Button>
          ))}
        </fieldset>
      </div>
      {choices.isError || page.isError ? (
        <div role="alert" className="flex items-center gap-2">
          <span>{t('blocks.mediaReview.loadFailed')}</span>
          <Button
            variant="secondary"
            onClick={() => {
              void choices.refetch();
              if (current) void page.refetch();
            }}
          >
            {t('blocks.mediaReview.retry')}
          </Button>
        </div>
      ) : null}
      {tab === 'pending' && items.length > 0 && (
        <div className="flex flex-wrap items-center gap-2">
          <Button
            disabled={busy || selected.size === 0}
            data-testid="kn-media-review-approve-selected"
            onClick={() =>
              void run(
                items.filter((row) => selected.has(row.id)),
                'approve',
              )
            }
          >
            {t('blocks.mediaReview.approveSelected', { count: selected.size })}
          </Button>
          <Button
            disabled={busy || selected.size === 0}
            variant="secondary"
            data-testid="kn-media-review-reject-selected"
            onClick={() =>
              void run(
                items.filter((row) => selected.has(row.id)),
                'reject',
              )
            }
          >
            {t('blocks.mediaReview.rejectSelected', { count: selected.size })}
          </Button>
        </div>
      )}
      {failures.size > 0 && (
        <div
          role="alert"
          data-testid="kn-media-review-failures"
          className="rounded-md border border-border p-3 text-sm"
        >
          <p>{t('blocks.mediaReview.decisionFailed', { count: failures.size })}</p>
          <ul className="list-disc pl-5">
            {[...failures].map(([id, status]) => (
              <li key={id}>
                {t('blocks.mediaReview.failedItem', {
                  id,
                  reason: t(
                    status === 404 || status === 409 ? 'blocks.mediaReview.changed' : 'blocks.mediaReview.refused',
                    { status },
                  ),
                })}
              </li>
            ))}
          </ul>
        </div>
      )}
      {(choices.isPending || (current && page.isPending)) && <p role="status">{t('blocks.mediaReview.loading')}</p>}
      {page.isSuccess && items.length === 0 && (
        <p data-testid="kn-media-review-empty">{t('blocks.mediaReview.empty')}</p>
      )}
      <div className="grid gap-4 sm:grid-cols-2 xl:grid-cols-3">
        {items.map((item) => (
          <article
            data-testid="kn-media-review-item"
            data-id={item.id}
            key={item.id}
            className="flex flex-col gap-3 rounded-lg border border-border p-3"
          >
            <ReviewImage id={item.id} />
            <div className="flex items-start gap-2">
              {tab === 'pending' && (
                <input
                  type="checkbox"
                  aria-label={t('blocks.mediaReview.select')}
                  data-testid="kn-media-review-select"
                  checked={selected.has(item.id)}
                  disabled={busy}
                  onChange={() => toggle(item.id)}
                />
              )}
              <div className="min-w-0 flex-1">
                <h3 className="font-medium">
                  <CatalogLabel item={item} />
                </h3>
                {item.attributes.caption && (
                  <p className="break-words text-sm" data-testid="kn-media-review-caption">
                    {item.attributes.caption}
                  </p>
                )}
              </div>
            </div>
            <dl className="grid grid-cols-[auto_1fr] gap-x-3 gap-y-1 text-xs">
              <dt>{t('blocks.mediaReview.origin')}</dt>
              <dd data-testid="kn-media-review-origin">{t(`blocks.mediaReview.origin.${item.attributes.origin}`)}</dd>
              <dt>{t('blocks.mediaReview.sent')}</dt>
              <dd>{date(item.attributes.createdAt)}</dd>
              {tab === 'pending' && item.attributes.expiresAt && (
                <>
                  <dt>{t('blocks.mediaReview.expires')}</dt>
                  <dd>{date(item.attributes.expiresAt)}</dd>
                </>
              )}
            </dl>
            <div className="mt-auto flex gap-2">
              {tab === 'pending' ? (
                <>
                  <Button
                    size="sm"
                    disabled={busy}
                    data-testid="kn-media-review-approve"
                    onClick={() => void run([item], 'approve')}
                  >
                    {t('blocks.mediaReview.approve')}
                  </Button>
                  <Button
                    size="sm"
                    variant="secondary"
                    disabled={busy}
                    data-testid="kn-media-review-reject"
                    onClick={() => void run([item], 'reject')}
                  >
                    {t('blocks.mediaReview.reject')}
                  </Button>
                </>
              ) : (
                <Button
                  variant="secondary"
                  size="sm"
                  disabled={busy}
                  data-testid="kn-media-review-revoke"
                  onClick={() => void run([item], 'revoke')}
                >
                  {t('blocks.mediaReview.revoke')}
                </Button>
              )}
            </div>
          </article>
        ))}
      </div>
      <div className="flex gap-2">
        <Button
          variant="secondary"
          disabled={busy || cursors.length < 2}
          onClick={() => {
            setCursors((before) => before.slice(0, -1));
            setSelected(new Set());
          }}
        >
          {t('blocks.mediaReview.previous')}
        </Button>
        <Button
          variant="secondary"
          disabled={busy || !page.data?.meta?.nextCursor}
          onClick={() => {
            const next = page.data?.meta?.nextCursor;
            if (next) {
              setCursors((before) => [...before, next]);
              setSelected(new Set());
            }
          }}
        >
          {t('blocks.mediaReview.next')}
        </Button>
      </div>
    </section>
  );
}
