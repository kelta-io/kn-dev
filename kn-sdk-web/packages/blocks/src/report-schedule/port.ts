// Everything the schedule screens ask the server (kn-dev spec p11/06), over `@kn/sdk`'s client.
import { type ApiClient, ApiError } from '@kn/sdk';
import type {
  Attributes,
  Condition,
  Delivery,
  Options,
  Page,
  Recipient,
  Registration,
  ReportInfo,
  Result,
  Run,
  Schedule,
  Subscription,
} from './types.ts';

/** What a save sends. */
export type Written = Partial<
  Pick<
    Attributes,
    | 'name'
    | 'cron'
    | 'timeZone'
    | 'calendar'
    | 'onNonWorkingDay'
    | 'parameters'
    | 'channels'
    | 'attach'
    | 'summary'
    | 'data'
    | 'active'
  >
> & {
  readonly condition?: Condition | null;
  readonly recipients?: readonly Recipient[];
  /** They saw whose records a copy shows, and to how many (R22). */
  readonly confirmed?: true;
};

export type Times = Pick<Written, 'cron' | 'timeZone' | 'calendar' | 'onNonWorkingDay' | 'data' | 'recipients'>;
export type Tested = Pick<Written, 'timeZone' | 'parameters' | 'condition' | 'channels' | 'attach' | 'summary'>;

export interface Preview {
  readonly next: readonly string[];
  readonly people: number;
  readonly cannotOpen?: readonly { readonly id: string; readonly name: string }[];
}

export interface Grantee {
  readonly id: string;
  readonly kind: 'user' | 'profile' | 'orgNode';
  readonly name: string;
  readonly email?: string;
}

export interface Calendar {
  readonly key: string;
  readonly name: string;
}

export interface Paged<T> {
  readonly rows: readonly T[];
  readonly more: boolean;
}

export interface SchedulePort {
  report(id: string, signal?: AbortSignal): Promise<ReportInfo>;
  /** The report's figures as this person sees them now, for the picture of the message. */
  figures(report: string, parameters: Attributes['parameters'], signal?: AbortSignal): Promise<Result | null>;
  options(signal?: AbortSignal): Promise<Options>;
  calendars(signal?: AbortSignal): Promise<readonly Calendar[]>;
  people(text: string, signal?: AbortSignal): Promise<readonly Grantee[]>;
  /** Lets a person open the report. */
  share(report: string, user: string): Promise<void>;
  schedules(page: number, signal?: AbortSignal): Promise<Paged<Schedule>>;
  schedule(id: string, signal?: AbortSignal): Promise<Schedule>;
  create(report: string, written: Written): Promise<Schedule>;
  update(id: string, written: Written): Promise<Schedule>;
  remove(id: string): Promise<void>;
  preview(report: string, times: Times, signal?: AbortSignal): Promise<Preview>;
  runs(schedule: string, page: number, signal?: AbortSignal): Promise<Paged<Run>>;
  deliveries(run: string, page: number, signal?: AbortSignal): Promise<Paged<Delivery>>;
  sendNow(schedule: string): Promise<Run>;
  test(report: string, tested: Tested): Promise<Run>;
  subscriptions(page: number, signal?: AbortSignal): Promise<Paged<Subscription>>;
  /** Stops a schedule's messages to this person, or starts them again. */
  stop(schedule: string, stopped: boolean): Promise<void>;
  registrations(page: number, signal?: AbortSignal): Promise<Paged<Registration>>;
  stopForAll(registration: string): Promise<void>;
}

interface Document<T> {
  readonly data: T;
}
interface ListDocument<T> {
  readonly data: readonly T[];
  readonly links?: { readonly next?: unknown };
}
interface Row<A> {
  readonly id: string;
  readonly attributes: A;
}

const SCHEDULES = '/api/report-schedules';
const SIZE = 50;
const segment = (id: string): string => encodeURIComponent(id);
const to = (type: string, id: string): object => ({ data: { type, id } });
const aborting = (signal: AbortSignal | undefined): { signal?: AbortSignal } =>
  signal === undefined ? {} : { signal };

export function schedulePort(api: ApiClient, timeZone: string): SchedulePort {
  const read = async <T>(path: `/api/${string}`, signal?: AbortSignal): Promise<T> =>
    (await api.get<Document<T>>(path, aborting(signal))).data.data;
  const list = async <T>(
    path: `/api/${string}`,
    page: number,
    signal: AbortSignal | undefined,
    filter: Readonly<Record<string, string>> = {},
  ): Promise<Paged<T>> => {
    const query = { ...filter, 'page[number]': String(page), 'page[size]': String(SIZE) };
    const { data } = await api.get<ListDocument<T>>(path, { query, ...aborting(signal) });
    return { rows: data.data, more: (data.links?.next ?? null) !== null };
  };
  const make = async <T>(type: string, attributes: object, relationships: object, signal?: AbortSignal): Promise<T> =>
    (await api.post<Document<T>>(`/api/${type}`, { data: { type, attributes, relationships } }, aborting(signal))).data
      .data;
  const change = async <T>(type: string, path: `/api/${string}`, id: string, attributes: object): Promise<T> =>
    (await api.patch<Document<T>>(`${path}/${segment(id)}`, { data: { type, id, attributes } })).data.data;
  return {
    async report(id, signal) {
      const row = await read<Row<{ displayName: string; page: Page }>>(`/api/reports/${segment(id)}`, signal);
      const { displayName, page } = row.attributes;
      return { id: row.id, title: displayName, page, keeps: page.actions.includes('share') };
    },
    async figures(report, parameters, signal) {
      const { data } = await api.post<{ included?: readonly { type: string; attributes: Result }[] }>(
        '/api/report-runs',
        {
          data: {
            type: 'report-runs',
            attributes: { parameters, timeZone, mode: 'live' },
            relationships: { report: to('reports', report) },
          },
        },
        aborting(signal),
      );
      return data.included?.find(({ type }) => type === 'report-results')?.attributes ?? null;
    },
    options: async (signal) => (await read<Row<Options>>('/api/report-options', signal)).attributes,
    async calendars(signal) {
      const { data } = await api.get<ListDocument<Row<{ key: string; displayName: string }>>>('/api/calendars', {
        query: { 'filter[active]': 'true', 'page[size]': '200', sort: 'displayName' },
        ...aborting(signal),
      });
      return data.data.map(({ attributes }) => ({ key: attributes.key, name: attributes.displayName }));
    },
    async people(text, signal) {
      const { data } = await api.get<ListDocument<Row<Omit<Grantee, 'id'>>>>('/api/report-grantees', {
        query: { 'filter[q]': text },
        ...aborting(signal),
      });
      return data.data.map(({ id, attributes }) => ({ ...attributes, id }));
    },
    async share(report, user) {
      await make('report-shares', { access: 'open' }, { report: to('reports', report), user: to('users', user) });
    },
    schedules: (page, signal) => list(SCHEDULES, page, signal),
    schedule: (id, signal) => read(`${SCHEDULES}/${segment(id)}`, signal),
    create: (report, written) => make('report-schedules', written, { report: to('reports', report) }),
    update: (id, written) => change('report-schedules', SCHEDULES, id, written),
    async remove(id) {
      await api.delete(`${SCHEDULES}/${segment(id)}`);
    },
    preview: async (report, times, signal) =>
      (await make<Row<Preview>>('report-schedule-previews', times, { report: to('reports', report) }, signal))
        .attributes,
    runs: (schedule, page, signal) => list('/api/report-schedule-runs', page, signal, { 'filter[schedule]': schedule }),
    deliveries: (run, page, signal) => list('/api/report-deliveries', page, signal, { 'filter[run]': run }),
    sendNow: (schedule) => make('report-schedule-runs', {}, { schedule: to('report-schedules', schedule) }),
    test: (report, tested) => make('report-schedule-runs', tested, { report: to('reports', report) }),
    subscriptions: (page, signal) => list('/api/report-subscriptions', page, signal),
    async stop(schedule, stopped) {
      await change('report-subscriptions', '/api/report-subscriptions', schedule, { stopped });
    },
    registrations: (page, signal) => list('/api/admin/report-schedule-registrations', page, signal),
    async stopForAll(registration) {
      await change('report-schedule-registrations', '/api/admin/report-schedule-registrations', registration, {
        active: false,
      });
    },
  };
}

/** The server's refusal by its code, or its constraint for a field that is wrong. */
export function codesOf(error: unknown): readonly string[] {
  if (!(error instanceof ApiError)) return [];
  const constraints = error.errors.map(({ meta }) => meta?.['constraint']).filter((one) => typeof one === 'string');
  return [error.code, ...error.errors.map(({ code }) => code), ...constraints].filter(
    (code): code is string => typeof code === 'string',
  );
}

export const isGone = (error: unknown): boolean => error instanceof ApiError && error.status === 404;
