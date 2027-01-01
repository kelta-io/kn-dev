/** What the schedule screens' tests and stories stand on: one report, and a server that remembers. */
import { ApiError } from '@kn/sdk';
import { newBlock } from '../report-builder/layout.ts';
import type { Shape } from '../report-builder/types.ts';
import type { Paged, Preview, SchedulePort, Written } from '../report-schedule/port.ts';
import type {
  Delivery,
  Named,
  Options,
  Page,
  Registration,
  ReportInfo,
  Result,
  Run,
  Schedule,
  Subscription,
} from '../report-schedule/types.ts';
import { checkedOf, START } from './reportBuilder.ts';

export const ME = 'usr_1';
export const REPORT_ID = 'rpt_1';

const shape: Shape = {
  key: 'orders',
  kind: 'groups',
  rowKeys: [{ key: 'region', label: 'Region', type: 'picklist' }],
  columnKeys: [{ key: 'placedAt', label: 'Placed at', type: 'datetime' }],
  values: [{ key: 'amount', label: 'Amount', type: 'number' }],
} as unknown as Shape;
const words = { text: 'Write here', tab: (n: number) => `Tab ${n}` };
const taken = new Set<string>();
const nodes = (['kn.stat', 'kn.chart'] as const).map((type) =>
  newBlock({ type, shape, title: 'Orders by region', words }, taken),
);
const served = checkedOf({ ...START, layout: { nodes } } as never).page as unknown as Page;

export const PAGE: Page = {
  ...served,
  title: 'Orders by region',
  summary: true,
  actions: ['run', 'share', 'schedule'],
  parameters: [
    {
      key: 'period',
      type: 'dateRange',
      label: 'Period',
      required: false,
      multiple: false,
      default: { preset: 'this-month' },
    },
    {
      key: 'region',
      type: 'choice',
      label: 'Region',
      required: false,
      multiple: false,
      options: [
        { value: 'north', label: 'North' },
        { value: 'south', label: 'South' },
      ],
      default: null,
    },
  ],
};

export const REPORT: ReportInfo = { id: REPORT_ID, title: 'Orders by region', page: PAGE, keeps: true };

const MONTHS = ['2026-11', '2026-12'];
const member = (...labels: string[]) => ({
  kind: 'group',
  keys: labels.map((label) => ({ value: label.toLowerCase(), label })),
});

export const RESULT = {
  ranAt: '2027-01-01T10:00:00Z',
  timeZone: 'UTC',
  parameters: {},
  datasets: [
    {
      key: 'orders',
      kind: 'groups',
      status: 'ok',
      rowKeys: shape.rowKeys,
      columnKeys: shape.columnKeys,
      values: shape.values,
      rows: [member('North'), member('South'), { kind: 'total', keys: [] }],
      columns: [...MONTHS.map((month) => member(month)), { kind: 'total', keys: [] }],
      cells: [
        [100, 140, 240],
        [200, 210, 410],
        [300, 350, 650],
      ].map((row) => row.map((value) => [{ value: String(value), previous: String(value - 10) }])),
      hidden: { rows: 0, columns: 0, values: 0 },
      notes: [],
    },
  ],
} as unknown as Result;

export const DELIVERY: Options['delivery'] = {
  schedules: true,
  others: true,
  copies: true,
  domains: [],
  chat: [],
  minIntervalMinutes: 15,
  maxRecipients: 500,
};

export const optionsOf = (delivery: Partial<Options['delivery']> = {}): Options =>
  ({ ask: false, summaries: true, home: true, delivery: { ...DELIVERY, ...delivery } }) as unknown as Options;

const people: Readonly<Record<string, string>> = { [ME]: 'Ada Park', usr_2: 'Ben Ortiz', usr_3: 'Cleo Nkemelu' };

export function scheduleOf(change: Partial<Schedule['attributes']> = {}, id = 'rsc_1'): Schedule {
  return {
    type: 'report-schedules',
    id,
    attributes: {
      name: null,
      cron: '0 8 * * 1',
      timeZone: 'UTC',
      calendar: null,
      onNonWorkingDay: 'run',
      parameters: {},
      condition: null,
      channels: ['email', 'in-app'],
      attach: [],
      summary: true,
      data: 'own',
      recipients: [{ kind: 'user', id: ME, name: 'Ada Park' }],
      active: true,
      pausedReason: null,
      nextRunAt: '2027-01-04T08:00:00Z',
      lastRunAt: '2026-12-28T08:00:00Z',
      lastResult: 'done',
      reportTitle: 'Orders by region',
      createdAt: '2026-12-01T10:00:00Z',
      updatedAt: '2026-12-01T10:00:00Z',
      ...change,
    },
    relationships: { report: { data: { type: 'reports', id: REPORT_ID } } },
  } as unknown as Schedule;
}

export const runOf = (id: string, change: Partial<Run['attributes']> = {}): Run =>
  ({
    type: 'report-schedule-runs',
    id,
    attributes: {
      slot: '2026-12-28T08:00:00Z',
      test: false,
      status: 'done',
      reason: null,
      recipients: 2,
      createdAt: '2026-12-28T08:00:03Z',
      ...change,
    },
  }) as unknown as Run;

export const deliveryOf = (id: string, change: Partial<Delivery['attributes']> = {}): Delivery =>
  ({
    type: 'report-deliveries',
    id,
    attributes: {
      kind: 'user',
      name: 'Ben Ortiz',
      status: 'sent',
      reason: null,
      refused: false,
      channels: [
        { channel: 'email', status: 'sent' },
        { channel: 'in-app', status: 'sent' },
      ],
      ...change,
    },
  }) as unknown as Delivery;

export const subscriptionOf = (id: string, change: Partial<Subscription['attributes']> = {}): Subscription =>
  ({
    type: 'report-subscriptions',
    id,
    attributes: {
      reportTitle: 'Stock by venue',
      senderName: 'Ben Ortiz',
      flow: null,
      cron: '0 7 1 * *',
      timeZone: 'UTC',
      conditional: false,
      copy: false,
      mine: false,
      stopped: false,
      ...change,
    },
    relationships: { report: { data: { type: 'reports', id: 'rpt_2' } } },
  }) as unknown as Subscription;

export const registrationOf = (id: string, change: Partial<Registration['attributes']> = {}): Registration =>
  ({
    type: 'report-schedule-registrations',
    id,
    attributes: {
      reportTitle: 'Orders by region',
      ownerName: 'Ada Park',
      data: 'own',
      recipients: 3,
      domains: [],
      active: true,
      pausedReason: null,
      nextRunAt: '2027-01-04T08:00:00Z',
      ...change,
    },
  }) as unknown as Registration;

export const refusal = (status: number, code: string, constraint?: string): ApiError =>
  new ApiError({
    kind: 'http',
    status,
    errors: [
      { status: String(status), code, title: code, ...(constraint === undefined ? {} : { meta: { constraint } }) },
    ],
  });

const one = <T>(rows: readonly T[]): Paged<T> => ({ rows, more: false });
const all = async <T>(rows: readonly T[]): Promise<Paged<T>> => one(rows);

/** A server that says yes and remembers a stop, a pause and a send; a test replaces what it is about. */
export function fakeSchedulePort(change: Partial<SchedulePort> = {}, first = scheduleOf()): SchedulePort {
  let stored = first;
  let removed = false;
  const shared = new Set([ME, 'usr_2']);
  const stopped = new Map<string, boolean>();
  const ended = new Set<string>();
  const runs = [runOf('rsr_1'), runOf('rsr_0', { slot: '2026-12-21T08:00:00Z', status: 'skipped', reason: 'overlap' })];
  const write = (written: Written): Schedule => {
    const { recipients, condition, confirmed: _, ...rest } = written;
    const { attributes } = stored;
    const active = written.active ?? attributes.active;
    stored = scheduleOf({
      ...attributes,
      ...(rest as Partial<Schedule['attributes']>),
      ...(condition === undefined ? {} : { condition }),
      ...(recipients === undefined
        ? {}
        : {
            recipients: recipients.map(
              (named) => ({ ...named, name: named.kind === 'user' ? (people[named.id] ?? null) : null }) as Named,
            ),
          }),
      active,
      pausedReason: active ? null : 'byOwner',
    });
    return stored;
  };
  return {
    report: async () => REPORT,
    figures: async () => RESULT,
    options: async () => optionsOf(),
    calendars: async () => [],
    people: async (text) =>
      Object.entries(people)
        .filter(([, name]) => name.toLowerCase().includes(text.toLowerCase()))
        .map(([id, name]) => ({ id, kind: 'user' as const, name })),
    share: async (_, user) => void shared.add(user),
    schedules: async () => all(removed ? [] : [stored]),
    schedule: async () => stored,
    create: async (_, written) => write(written),
    update: async (_, written) => write(written),
    remove: async () => {
      removed = true;
    },
    preview: async (_, { recipients = [], data }): Promise<Preview> => ({
      next: ['2027-01-04T08:00:00Z', '2027-01-11T08:00:00Z', '2027-01-18T08:00:00Z'],
      people: recipients.length,
      cannotOpen:
        data === 'copy'
          ? []
          : recipients.flatMap((named) =>
              named.kind === 'user' && !shared.has(named.id)
                ? [{ id: named.id, name: people[named.id] ?? 'Somebody' }]
                : [],
            ),
    }),
    runs: () => all(runs),
    deliveries: () => all([deliveryOf('rdl_1', { name: 'Ada Park' }), deliveryOf('rdl_2')]),
    sendNow: async () => {
      const run = runOf(`rsr_${runs.length + 1}`, { slot: null });
      runs.unshift(run);
      return run;
    },
    test: async () => runOf('rsr_t', { slot: null, test: true }),
    subscriptions: () =>
      all(
        [subscriptionOf('rsc_2'), subscriptionOf('rsc_1', { mine: true, reportTitle: 'Orders by region' })].map((row) =>
          subscriptionOf(row.id, { ...row.attributes, stopped: stopped.get(row.id) ?? false }),
        ),
      ),
    stop: async (id, stop) => void stopped.set(id, stop),
    registrations: () =>
      all(
        [
          registrationOf('rsc_1'),
          registrationOf('rsc_3', {
            reportTitle: 'Stock by venue',
            ownerName: 'Ben Ortiz',
            data: 'copy',
            domains: ['partner.example'],
          }),
        ].map((row) =>
          ended.has(row.id)
            ? registrationOf(row.id, { ...row.attributes, active: false, pausedReason: 'stoppedByAdmin' })
            : row,
        ),
      ),
    stopForAll: async (id) => void ended.add(id),
    ...change,
  };
}
