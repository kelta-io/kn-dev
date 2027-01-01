// Everything the builder asks the server (kn-dev spec p11/04), over `@kn/sdk`'s client.
import { type ApiClient, ApiError } from '@kn/sdk';
import type { Written } from './draft.ts';
import type { NewMetric } from './metric-from-value.ts';
import type { PaperPages, PaperPort } from './paper.ts';
import type { RunPort } from './run.ts';
import type { Card, Checked, Report, Result } from './types.ts';

/** A saved report, as its builder opens it. */
export interface Loaded {
  readonly id: string;
  readonly etag: string | null;
  readonly written: Written;
  /** Who may: `edit` is missing for one who may only open it. */
  readonly actions: readonly string[];
  /** Others may open it: a save changes what they see (R3). */
  readonly shared: boolean;
}

/** A report that cannot be edited here: not there, or its definition is kept from this person (R1). */
export class NotEditable extends Error {
  constructor(readonly reason: 'withheld' | 'readOnly') {
    super(reason);
  }
}

export interface SourceChoice {
  readonly name: string;
  readonly label: string;
  readonly description?: string | undefined;
  readonly metrics: readonly { readonly name: string; readonly label: string; readonly description?: string }[];
}

export interface Version {
  readonly id: string;
  readonly number: number;
  readonly savedByName: string | null;
  readonly savedAt: string;
  readonly present: boolean;
}

export interface Draft {
  readonly id: string;
  readonly status: 'queued' | 'running' | 'completed' | 'needsAnswer' | 'failed' | 'cancelled';
  readonly question: string;
  readonly reason?: string | undefined;
  readonly title?: string | undefined;
  readonly definition?: Report | undefined;
  /** What the model asks back. */
  readonly questions?: readonly { readonly question: string; readonly answers: readonly string[] }[] | undefined;
}

export interface BuilderPort extends RunPort, PaperPort {
  sources(signal: AbortSignal): Promise<readonly SourceChoice[]>;
  card(collection: string): Promise<Card>;
  load(report: string): Promise<Loaded>;
  create(written: Written): Promise<Loaded>;
  update(id: string, etag: string | null, written: Written): Promise<Pick<Loaded, 'id' | 'etag' | 'written'>>;
  versions(report: string, signal: AbortSignal): Promise<readonly Version[]>;
  version(id: string): Promise<Written>;
  /** Whether this person may ask for changes now. */
  mayAsk(signal: AbortSignal): Promise<boolean>;
  ask(question: string, about: { readonly definition: Report } | { readonly previous: string }): Promise<Draft>;
  draft(id: string, signal?: AbortSignal): Promise<Draft>;
  /** The person wants no answer any more. */
  stop(id: string): Promise<void>;
  /** Adds a metric to the workspace (kn-dev spec p11/07 R14). */
  createMetric(metric: NewMetric): Promise<void>;
}

interface Resource<A> {
  readonly data: {
    readonly id: string;
    readonly attributes: A;
    readonly meta?: { readonly definitionWithheld?: boolean };
  };
}

interface ReportAttributes {
  readonly displayName: string;
  readonly description?: string | null;
  readonly definition?: Report | null;
  readonly visibility?: 'private' | 'shared' | 'workspace';
  readonly page?: { readonly actions?: readonly string[]; readonly editWithheld?: boolean };
}

const REPORTS = '/api/reports' as const;

function loadedOf(answer: { readonly data: Resource<ReportAttributes>; readonly etag: string | null }): Loaded {
  const { id, attributes, meta } = answer.data.data;
  const definition = attributes.definition;
  if (definition === null || definition === undefined) {
    throw new NotEditable(
      attributes.page?.editWithheld === true || meta?.definitionWithheld === true ? 'withheld' : 'readOnly',
    );
  }
  return {
    id,
    etag: answer.etag,
    written: { title: attributes.displayName, description: attributes.description ?? null, definition },
    actions: attributes.page?.actions ?? [],
    shared: attributes.visibility !== undefined && attributes.visibility !== 'private',
  };
}

const attributesOf = ({ title, description, definition }: Written) => ({
  displayName: title,
  description,
  definition,
});

const segment = (id: string): string => encodeURIComponent(id);

export function builderPort(api: ApiClient, timeZone?: string): BuilderPort {
  const zone = timeZone === undefined ? {} : { timeZone };
  const post = async <A>(
    type: string,
    attributes: object,
    signal?: AbortSignal,
    relationships?: object,
  ): Promise<A> => {
    const body = { data: { type, attributes, ...(relationships === undefined ? {} : { relationships }) } };
    const answer = await api.post<Resource<A>>(`/api/${type}`, body, signal === undefined ? {} : { signal });
    return { ...answer.data.data.attributes, id: answer.data.data.id };
  };
  const load = async (report: string): Promise<Loaded> =>
    loadedOf(await api.get<Resource<ReportAttributes>>(`${REPORTS}/${segment(report)}`));
  return {
    check: (definition, signal) => post<Checked>('report-checks', { definition, forBuilder: true }, signal),
    preview: (definition, dataset, signal) =>
      post<Result>('report-previews', { definition, datasets: [dataset], ...zone }, signal),
    paper: ({ title, definition }, pages, signal) =>
      post<PaperPages>(
        'report-paper-previews',
        { ...(title === '' ? {} : { title }), definition, pages, ...zone },
        signal,
      ),
    async sources(signal) {
      const answer = await api.get<{ data: readonly { id: string; attributes: Omit<SourceChoice, 'name'> }[] }>(
        '/api/report-sources',
        { signal },
      );
      return answer.data.data.map(({ id, attributes }) => ({ ...attributes, name: id }));
    },
    async card(collection) {
      return (await api.get<Resource<Card>>(`/api/report-sources/${segment(collection)}`)).data.data.attributes;
    },
    load,
    async create(written) {
      const answer = await api.post<Resource<ReportAttributes>>(REPORTS, {
        data: { type: 'reports', attributes: attributesOf(written) },
      });
      return load(answer.data.data.id);
    },
    async update(id, etag, written) {
      const answer = await api.patch<Resource<ReportAttributes>>(
        `${REPORTS}/${segment(id)}`,
        { data: { type: 'reports', id, attributes: attributesOf(written) } },
        etag === null ? {} : { ifMatch: etag },
      );
      return { id, etag: answer.etag, written };
    },
    async versions(report, signal) {
      const answer = await api.get<{ data: readonly { id: string; attributes: Omit<Version, 'id'> }[] }>(
        '/api/report-versions',
        { query: { 'filter[report]': report }, signal },
      );
      return answer.data.data.map(({ id, attributes }) => ({ ...attributes, id }));
    },
    async version(id) {
      const { title, description, definition } = (
        await api.get<Resource<{ title: string; description: string | null; definition: Report }>>(
          `/api/report-versions/${segment(id)}`,
        )
      ).data.data.attributes;
      return { title, description, definition };
    },
    async mayAsk(signal) {
      const answer = await api.get<Resource<{ ask: boolean }>>('/api/report-options', { signal });
      return answer.data.data.attributes.ask;
    },
    ask: (question, about) =>
      'definition' in about
        ? post<Draft>('report-drafts', { question, definition: about.definition, ...zone })
        : post<Draft>('report-drafts', { question, ...zone }, undefined, {
            previous: { data: { type: 'report-drafts', id: about.previous } },
          }),
    async draft(id, signal) {
      const answer = await api.get<Resource<Omit<Draft, 'id'>>>(
        `/api/report-drafts/${segment(id)}`,
        signal === undefined ? {} : { signal },
      );
      return { ...answer.data.data.attributes, id };
    },
    async stop(id) {
      const data = { type: 'report-drafts', id, attributes: { status: 'cancelled' } };
      await api.patch(`/api/report-drafts/${segment(id)}`, { data });
    },
    async createMetric(metric) {
      await api.post('/api/metrics', { data: { type: 'metrics', attributes: metric } });
    },
  };
}

export const isStale = (error: unknown): boolean =>
  error instanceof ApiError && (error.code === 'STALE_WRITE' || error.status === 412);
export const isGone = (error: unknown): boolean => error instanceof ApiError && error.status === 404;
