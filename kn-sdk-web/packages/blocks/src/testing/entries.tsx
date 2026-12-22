/**
 * A record page with the composer and the timeline in its `footer` slot, over a fake server that
 * keeps `record-entries` (kn-dev spec p8/25), for the two renderers' tests.
 */
import { blocksMessages } from '../messages.ts';
import { component, renderCoreView } from './coreView.tsx';
import { type FakeRequest, jsonResponse } from './fakeServer.ts';
import { FIELD_TYPES, id, PEOPLE, PEOPLE_RECORDS, TASK_RECORDS, TASKS } from './fixtures.ts';
import { FakeBlocks, sampleServer } from './harness.tsx';

export const USER = 'u1';
export const RECORD = id(1);

const MANIFEST = {
  messages: blocksMessages,
  principal: {
    id: USER,
    permissions: {
      objectPermissions: { tasks: { canRead: true, canCreate: true, canEdit: true, canDelete: true } },
    },
  },
};

export function entry(entryId: string, attributes: Record<string, unknown>, relationships = {}) {
  return {
    type: 'record-entries',
    id: entryId,
    attributes: { createdAt: '2026-02-01T10:00:00Z', ...attributes },
    relationships: { createdBy: { data: { type: 'users', id: USER } }, ...relationships },
  };
}

export const NOTES_SOURCE = {
  type: 'activity-sources',
  id: 'record-entries',
  attributes: {
    name: 'record-entries',
    order: 5,
    kind: 'notes',
    path: '/api/record-entries',
    params: { 'filter[recordCollection]': '{collection}', 'filter[record]': '{id}', sort: '-createdAt' },
    actorField: 'createdBy',
  },
};

export const body = (text: string) => ({
  type: 'doc',
  version: 1,
  children: [{ type: 'paragraph', children: [{ type: 'text', text }] }],
});

export function list(data: readonly unknown[], next: string | null = null) {
  return jsonResponse(200, { data, links: next === null ? {} : { next }, meta: { page: { total: data.length } } });
}

export interface PageOptions {
  readonly rows?: () => readonly unknown[];
  readonly composer?: readonly string[];
  readonly tracked?: boolean;
  readonly permissions?: Record<string, unknown>;
  /** Answers before the defaults. */
  readonly answer?: (request: FakeRequest) => Response | undefined;
}

export async function recordPage(options: PageOptions = {}) {
  const definition = {
    nodes: [
      component(
        'detail',
        'kn.record-detail',
        { collection: 'tasks', id: RECORD },
        {
          slots: {
            footer: [
              component('composer', 'kn.record-composer', { collection: 'tasks', record: RECORD }),
              component('timeline', 'kn.timeline', { activity: true }),
            ],
          },
        },
      ),
    ],
  };
  return renderCoreView({
    definition,
    server: {
      collections: [
        {
          schema: {
            ...TASKS,
            trackHistory: options.tracked === true,
            composer: [...(options.composer ?? ['note', 'task'])],
          } as typeof TASKS,
          records: TASK_RECORDS,
        },
        { schema: PEOPLE, records: PEOPLE_RECORDS },
      ],
      fieldTypes: FIELD_TYPES,
      intercept: (request) => {
        const answered = options.answer?.(request);
        if (answered !== undefined) return answered;
        if (request.path === '/api/activity-sources') return list([NOTES_SOURCE]);
        if (request.method === 'GET' && request.path === '/api/record-entries') {
          return list(options.rows?.() ?? []);
        }
        if (request.path === '/api/users') {
          return list([{ type: 'users', id: USER, attributes: { firstName: 'Ada', lastName: 'Lovelace' } }]);
        }
        return undefined;
      },
    },
    manifest: { ...MANIFEST, ...(options.permissions === undefined ? {} : { principal: options.permissions }) },
    wrap: (children) => <FakeBlocks server={sampleServer()}>{children}</FakeBlocks>,
  });
}
