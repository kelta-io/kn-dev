/**
 * Slice p11/01's helpers (kn-dev spec specs/p11/01-report-engine.md): checking and running a report
 * definition, and a served table as lines a case can compare. Not a test file.
 */
import { expect, type APIRequestContext } from '@playwright/test';

import { call, isRecord, show, tenantA, type ApiResult, type Client } from './records';

export type Json = Record<string, unknown>;

/** The first half of 2026, `to` exclusive. */
export const HALF = { from: '2026-01-01', to: '2026-07-01' };

export function definitionOf(datasets: readonly Json[], parameters?: readonly Json[]): Json {
  return { schemaVersion: 1, ...(parameters === undefined ? {} : { parameters }), datasets };
}

export function postCheck(request: APIRequestContext, definition: Json, client: Client = tenantA): Promise<ApiResult> {
  return call(request, client, 'POST', '/api/report-checks', { body: { data: { type: 'report-checks', attributes: { definition } } } });
}

export function postPreview(request: APIRequestContext, definition: Json, client: Client = tenantA, extra: Json = {}): Promise<ApiResult> {
  return call(request, client, 'POST', '/api/report-previews', { body: { data: { type: 'report-previews', attributes: { definition, ...extra } } } });
}

function attributesOf(result: ApiResult): Json {
  expect(result.status, show(result)).toBe(201);
  const data = isRecord(result.body.data) ? result.body.data : {};
  expect(isRecord(data.attributes), show(result)).toBe(true);
  return data.attributes as Json;
}

/** The attributes of a check's answer. */
export async function checked(request: APIRequestContext, definition: Json, client: Client = tenantA): Promise<Json> {
  return attributesOf(await postCheck(request, definition, client));
}

/** The attributes of a run's answer. */
export async function ran(request: APIRequestContext, definition: Json, client: Client = tenantA, extra: Json = {}): Promise<Json> {
  return attributesOf(await postPreview(request, definition, client, extra));
}

export function listOf(value: unknown): Json[] {
  expect(Array.isArray(value), JSON.stringify(value)).toBe(true);
  return (value as unknown[]).filter(isRecord);
}

/** One dataset run alone, or beside others: the served one with `key` (the first by default). */
export async function dataset(request: APIRequestContext, datasets: readonly Json[], client: Client = tenantA, extra: Json = {}, key?: string): Promise<Json> {
  const served = listOf((await ran(request, definitionOf(datasets), client, extra)).datasets);
  const found = key === undefined ? served[0] : served.find((entry) => entry.key === key);
  expect(found, `dataset ${key ?? 'first'} in ${JSON.stringify(served)}`).toBeDefined();
  return found as Json;
}

function printed(value: unknown): string {
  if (value === null || value === undefined) return '-';
  if (isRecord(value)) return `${String(value.amount)} ${String(value.currency)}`;
  return String(value);
}

function named(line: Json): string {
  const keys = listOf(line.keys).map((key) => (key.state === undefined ? String(key.label) : String(key.state)));
  return [...keys, ...(line.kind === 'group' ? [] : [String(line.kind)])].join(' / ');
}

/**
 * An `ok` table of groups: one line per row, `<keys> | <values of column 1> | <values of column 2>`;
 * a value beside its comparison is `now<before`.
 */
export function table(served: Json): string[] {
  expect(served.status, JSON.stringify(served)).toBe('ok');
  const cells = served.cells as unknown[][][];
  return listOf(served.rows).map((row, r) => {
    const columns = cells[r].map((values) => values.map((cell) => {
      if (!isRecord(cell)) return '-';
      return 'previous' in cell ? `${printed(cell.value)}<${printed(cell.previous)}` : printed(cell.value);
    }).join(' '));
    return [named(row), ...columns].join(' | ');
  });
}

export function columnNames(served: Json): string[] {
  return listOf(served.columns).map(named);
}
