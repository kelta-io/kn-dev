/** The config tree as a client sees it: export, plan, apply, and edits of a file set. */
import { expect, type APIRequestContext } from '@playwright/test';
import { admin, attributesOf, call, isRecord, show, type ApiResult, type Client } from './api';

export interface TreeFile {
  readonly path: string;
  readonly content: string;
}

export const MANIFEST = 'config-tree.json';

export interface Step {
  readonly action: string;
  readonly type: string;
  readonly key: string;
  readonly destructive?: boolean;
  readonly ddl?: readonly { readonly count?: number }[];
}

export interface Plan {
  readonly digest: string;
  readonly empty: boolean;
  readonly steps: readonly Step[];
  readonly attributes: Record<string, unknown>;
}

export async function exportTree(request: APIRequestContext, client: Client = admin): Promise<TreeFile[]> {
  const result = await call(request, 'POST', '/api/admin/config/exports', { data: { type: 'config-exports', attributes: {} } }, client);
  expect(result.status, show(result)).toBe(200);
  const files = attributesOf(result).files;
  if (!Array.isArray(files)) throw new Error('export has no files');
  return files.filter(isRecord).map((file) => ({ path: String(file.path), content: String(file.content) }));
}

/** The authored form of a tree: no manifest (spec p2/37 D1). */
export function authored(files: readonly TreeFile[]): TreeFile[] {
  return files.filter((file) => file.path !== MANIFEST);
}

export function planBody(files: readonly TreeFile[], extra: Record<string, unknown> = {}): unknown {
  return { data: { type: 'config-plans', attributes: { environment: 'default', files, ...extra } } };
}

export async function planRaw(
  request: APIRequestContext,
  files: readonly TreeFile[],
  extra: Record<string, unknown> = {},
  client: Client = admin,
): Promise<ApiResult> {
  return call(request, 'POST', '/api/admin/config/plans', planBody(files, extra), client);
}

export function planOf(result: ApiResult): Plan {
  expect(result.status, show(result)).toBe(200);
  const attributes = attributesOf(result);
  const steps = Array.isArray(attributes.steps) ? (attributes.steps.filter(isRecord) as unknown as Step[]) : [];
  return { digest: String(attributes.digest), empty: attributes.empty === true, steps, attributes };
}

export async function plan(
  request: APIRequestContext,
  files: readonly TreeFile[],
  extra: Record<string, unknown> = { mode: 'full' },
  client: Client = admin,
): Promise<Plan> {
  return planOf(await planRaw(request, files, extra, client));
}

export async function applyRaw(
  request: APIRequestContext,
  files: readonly TreeFile[],
  attributes: Record<string, unknown>,
  client: Client = admin,
): Promise<ApiResult> {
  const body = { data: { type: 'config-applies', attributes: { environment: 'default', mode: 'full', files, ...attributes } } };
  return call(request, 'POST', '/api/admin/config/applies', body, client);
}

/** What an apply repeats of its plan: the digest and the administrator flag it binds. */
export function applying(planned: Plan, allowDestructive = false): Record<string, unknown> {
  return {
    planDigest: planned.digest,
    touchesAdministrators: planned.attributes.touchesAdministrators === true,
    allowDestructive,
  };
}

/** Plans and applies `files`, destructive steps allowed only when asked. */
export async function applyTree(
  request: APIRequestContext,
  files: readonly TreeFile[],
  options: { allowDestructive?: boolean; client?: Client } = {},
): Promise<ApiResult> {
  const client = options.client ?? admin;
  const planned = await plan(request, files, { mode: 'full' }, client);
  return applyRaw(request, files, applying(planned, options.allowDestructive ?? false), client);
}

export function step(found: Plan, action: string, type: string, key: string): Step | undefined {
  return found.steps.find((entry) => entry.action === action && entry.type === type && entry.key === key);
}

/** The file of an item, found by the path prefix of its type and the key's safe spelling. */
export function fileOf(files: readonly TreeFile[], type: string, key: string): TreeFile {
  const path = `${type}/k~${encodeKey(key)}.json`;
  const found = files.find((file) => file.path === path);
  if (found === undefined) throw new Error(`no file for ${type} ${key}`);
  return found;
}

/** p2/20's key spelling, for the short ASCII keys these cases make. */
export function encodeKey(key: string): string {
  let caseMask = 0n;
  let letter = 0n;
  const name = Array.from(Buffer.from(key, 'utf8'))
    .map((byte) => {
      const c = String.fromCharCode(byte);
      if (/[A-Za-z]/.test(c)) {
        if (/[A-Z]/.test(c)) caseMask |= 1n << letter;
        letter += 1n;
      }
      return /[A-Za-z0-9_.-]/.test(c) ? c : `%${byte.toString(16).toUpperCase().padStart(2, '0')}`;
    })
    .join('');
  return caseMask === 0n ? name : `${name}~${caseMask.toString(16)}`;
}

/** `files` with one item's JSON changed by `edit`, in the tree's canonical pretty layout. */
export function withItem(
  files: readonly TreeFile[],
  type: string,
  key: string,
  edit: (item: Record<string, unknown>) => void,
): TreeFile[] {
  const target = fileOf(files, type, key);
  const item = JSON.parse(target.content) as Record<string, unknown>;
  edit(item);
  const content = `${JSON.stringify(item, null, 2)}\n`;
  return files.map((file) => (file.path === target.path ? { path: file.path, content } : file));
}

export function without(files: readonly TreeFile[], type: string, key: string): TreeFile[] {
  const target = fileOf(files, type, key);
  return files.filter((file) => file.path !== target.path);
}

export function added(files: readonly TreeFile[], type: string, key: string, item: unknown): TreeFile[] {
  return [...files, { path: `${type}/k~${encodeKey(key)}.json`, content: `${JSON.stringify(item, null, 2)}\n` }];
}
