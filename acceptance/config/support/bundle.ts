/** A bundle as a client sends it: `files` plus `bundle` (spec p2/36 R3). */
import type { APIRequestContext } from '@playwright/test';
import { admin, call, type ApiResult, type Client } from './api';
import type { TreeFile } from './tree';

export interface SeedRecord {
  readonly collection: string;
  readonly key: string;
  readonly attributes: Record<string, unknown>;
  readonly relationships?: Record<string, { collection: string; key: string }>;
}

export function manifest(name: string, version: string, requires: Record<string, unknown> = {}): Record<string, unknown> {
  return { formatVersion: 1, name, version, title: name, requires };
}

export function bundleOf(bundle: Record<string, unknown>, seed: readonly SeedRecord[] = []): Record<string, unknown> {
  return { manifest: bundle, seed };
}

export async function planBundle(
  request: APIRequestContext,
  files: readonly TreeFile[],
  bundle: Record<string, unknown>,
  client: Client = admin,
): Promise<ApiResult> {
  const body = { data: { type: 'config-plans', attributes: { environment: 'default', files, bundle } } };
  return call(request, 'POST', '/api/admin/config/plans', body, client);
}
