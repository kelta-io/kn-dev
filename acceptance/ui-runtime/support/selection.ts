/** Kn-dev spec p8/26 fixtures: records to select and a `scope: selection` record action. */
import type { APIRequestContext } from '@playwright/test';
import { api, expect, resource, type Json } from './runtime';
import { Owned, key, write } from './routing';

/** `count` more records in the fixture's collection, `Row 00`, `Row 01`, …; answers their ids in order. */
export async function makeRows(request: APIRequestContext, collection: string, count: number): Promise<string[]> {
  const ids: string[] = [];
  for (let index = 0; index < count; index++) {
    const made = await write(request, collection, { subject: `Row ${String(index).padStart(2, '0')}` });
    expect(made.status, JSON.stringify(made.body)).toBe(201);
    ids.push(String(resource(made.body).id));
  }
  return ids;
}

/** A selection action that sets `subject` to `value`; answers its label. */
export async function makeSelectionAction(request: APIRequestContext, owned: Owned, collection: string, label: string, value: string): Promise<string> {
  const made = await write(request, 'ui-record-actions', {
    name: `tenant.${key().slice('tenant.'.length)}`, collection, label, kind: 'update', scope: 'selection',
    config: { set: { subject: value } }, active: true } as Json);
  expect(made.status, JSON.stringify(made.body)).toBe(201);
  owned.add('ui-record-actions', String(resource(made.body).id));
  return label;
}

export const listUrl = (slug: string, collection: string) => `/${slug}/app/o/${collection}`;

/** The record's `subject` by the API. */
export async function subjectOf(request: APIRequestContext, collection: string, id: string): Promise<unknown> {
  const read = await api(request, 'GET', `/api/${collection}/${id}`);
  expect(read.status).toBe(200);
  return (resource(read.body).attributes as Json).subject;
}
