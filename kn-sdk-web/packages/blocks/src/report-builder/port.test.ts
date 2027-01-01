// What the builder sends (kn-dev spec p11/04): each body has the members its route takes and no other.
import type { ApiClient } from '@kn/sdk';
import { expect, it } from 'vitest';
import { builderPort } from './port.ts';
import type { Report } from './types.ts';

const REPORT: Report = {
  schemaVersion: 1,
  datasets: [{ key: 'a', title: 'A', collection: 'deals', values: [{ key: 'n', fn: 'count' }] }],
};

it('a check has no time zone: it is made in the one of its caller', async () => {
  const sent: Record<string, object> = {};
  const post = async (path: string, body: { data: { attributes: object } }) => {
    sent[path] = body.data.attributes;
    return { data: { data: { id: '1', attributes: {} } } };
  };
  const port = builderPort({ post } as unknown as ApiClient, 'Europe/Paris');
  const { signal } = new AbortController();
  await port.check(REPORT, signal);
  await port.preview(REPORT, 'a', signal);
  await port.ask('By stage', { definition: REPORT });
  expect(sent).toEqual({
    '/api/report-checks': { definition: REPORT, forBuilder: true },
    '/api/report-previews': { definition: REPORT, datasets: ['a'], timeZone: 'Europe/Paris' },
    '/api/report-drafts': { question: 'By stage', definition: REPORT, timeZone: 'Europe/Paris' },
  });
});

it('a metric is a row of `metrics`', async () => {
  const sent: unknown[] = [];
  const post = async (...call: unknown[]) => {
    sent.push(call);
    return { data: { data: { id: '1', attributes: {} } } };
  };
  const metric = {
    name: 'orders',
    displayName: 'Orders',
    collection: 'orders',
    measure: { kind: 'count' },
    dimensions: [],
    goodDirection: 'up',
    defaultRange: 'this-month',
    active: true,
  } as const;
  await builderPort({ post } as unknown as ApiClient, 'UTC').createMetric(metric);
  expect(sent).toEqual([['/api/metrics', { data: { type: 'metrics', attributes: metric } }]]);
});
