/**
 * The request builder of `POST /api/operations` (kn-dev spec p10/02 R26): JSON:API 1.1's Atomic
 * Operations extension. A builder makes the document and reads an answer's results and errors by
 * operation; it sends nothing (the transport sets the `ext` media type and `Idempotency-Key`).
 */

import type { RecordWrite } from './jsonapi.ts';

/** The extension's URI, the `ext` of the request and answer media type. */
export const ATOMIC_EXT = 'https://jsonapi.org/ext/atomic';
/** The media type of an atomic request and its answer. */
export const ATOMIC_MEDIA_TYPE = `application/vnd.api+json; ext="${ATOMIC_EXT}"`;

/** A local id: declared by one `add`, used by later operations of the same request. */
export type Lid = string;

/** What an `update` or `remove` names: a record by id, or an earlier `add` by its `lid`. */
export type Target = { readonly type: string; readonly id: string } | { readonly type: string; readonly lid: Lid };

/** A linkage inside a write's relationships: a record by id, or an earlier `add` by `lid`. */
export type Linkage = { readonly type: string; readonly id: string } | { readonly type: string; readonly lid: Lid };

export interface AtomicWrite {
  readonly attributes?: RecordWrite['attributes'];
  /** Reference fields: a linkage (or `null` to clear), or an array for a to-many. */
  readonly relationships?: Readonly<Record<string, Linkage | readonly Linkage[] | null>>;
}

export interface AtomicOperation {
  readonly op: 'add' | 'update' | 'remove';
  readonly ref?: Target;
  readonly data?: Record<string, unknown>;
  readonly meta?: { readonly ifMatch: string };
}

function relationshipsOf(write: AtomicWrite): Record<string, unknown> | undefined {
  if (write.relationships === undefined) {
    return undefined;
  }
  return Object.fromEntries(Object.entries(write.relationships).map(([name, data]) => [name, { data }]));
}

function dataOf(type: string, write: AtomicWrite, extra: Record<string, unknown> = {}): Record<string, unknown> {
  const relationships = relationshipsOf(write);
  return {
    type,
    ...extra,
    ...(write.attributes === undefined ? {} : { attributes: write.attributes }),
    ...(relationships === undefined ? {} : { relationships }),
  };
}

/** `add`: creates a record; `lid` names it for later operations (the server never takes a client `id`). */
export function add(type: string, write: AtomicWrite, lid?: Lid): AtomicOperation {
  return { op: 'add', data: dataOf(type, write, lid === undefined ? {} : { lid }) };
}

/** `update`: changes the record `target` names; `ifMatch` is the record's `ETag` when it must not have changed. */
export function update(target: Target, write: AtomicWrite, ifMatch?: string): AtomicOperation {
  return {
    op: 'update',
    ref: target,
    data: dataOf(target.type, write),
    ...(ifMatch === undefined ? {} : { meta: { ifMatch } }),
  };
}

/** `remove`: deletes the record `target` names. */
export function remove(target: Target, ifMatch?: string): AtomicOperation {
  return { op: 'remove', ref: target, ...(ifMatch === undefined ? {} : { meta: { ifMatch } }) };
}

/** The request document of `operations`, in order. */
export function atomicRequest(operations: readonly AtomicOperation[]): { 'atomic:operations': AtomicOperation[] } {
  return { 'atomic:operations': [...operations] };
}

/** An error of a refused request, mapped to the operation that caused it. */
export interface AtomicError {
  readonly operation: number;
  readonly code: string;
  /** The pointer inside the operation (`/data/attributes/name`); empty for the operation as a whole. */
  readonly pointer: string;
  readonly lid?: string;
}

interface ErrorLike {
  readonly code?: string;
  readonly source?: { readonly pointer?: string };
  readonly meta?: { readonly lid?: string };
}

/** The errors of an answer that name an operation by pointer `/atomic:operations/<i>/…`; others are not listed. */
export function atomicErrors(errors: readonly ErrorLike[]): AtomicError[] {
  const found: AtomicError[] = [];
  for (const error of errors) {
    const match = /^\/atomic:operations\/(\d+)(\/.*)?$/.exec(error.source?.pointer ?? '');
    if (match?.[1] === undefined || error.code === undefined) {
      continue;
    }
    found.push({
      operation: Number(match[1]),
      code: error.code,
      pointer: match[2] ?? '',
      ...(error.meta?.lid === undefined ? {} : { lid: error.meta.lid }),
    });
  }
  return found;
}

/** The results of a `200` answer, one per operation in order; `{}` for a `remove`. */
export function atomicResults(document: { readonly 'atomic:results'?: readonly unknown[] }): readonly unknown[] {
  return document['atomic:results'] ?? [];
}
