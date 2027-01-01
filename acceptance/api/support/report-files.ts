/**
 * Slice p11/05's helpers (kn-dev spec specs/p11/05-paper-and-files.md): a report as a file, and what
 * is in a workbook. Not a test file.
 */
import { inflateRawSync } from 'node:zlib';

import { expect, type APIRequestContext } from '@playwright/test';

import { eventually } from './collections';
import { call, resourceOf, show, type ApiResult, type Client, type Resource } from './records';
import type { Json } from './reports';

export const FILES = '/api/report-files';

export function postFile(request: APIRequestContext, client: Client, report: string, attributes: Json): Promise<ApiResult> {
  const relationships = { report: { data: { type: 'reports', id: report } } };
  return call(request, client, 'POST', FILES, { body: { data: { type: 'report-files', attributes, relationships } } });
}

export function readFile(request: APIRequestContext, client: Client, id: string): Promise<ApiResult> {
  return call(request, client, 'GET', `${FILES}/${id}`);
}

/** The file once it is made, or could not be. */
export async function ended(request: APIRequestContext, client: Client, id: string): Promise<Resource> {
  let last: Resource | undefined;
  await eventually(`the report file ${id} ends`, async () => {
    const reply = await readFile(request, client, id);
    expect(reply.status, show(reply)).toBe(200);
    last = resourceOf(reply);
    return !['queued', 'running'].includes(String(last.attributes.status));
  });
  return last as Resource;
}

/** A file `client` asked for, as it ended. */
export async function made(request: APIRequestContext, client: Client, report: string, attributes: Json): Promise<Resource> {
  const reply = await postFile(request, client, report, attributes);
  expect(reply.status, show(reply)).toBe(202);
  return ended(request, client, resourceOf(reply).id);
}

export interface Download {
  readonly status: number;
  readonly headers: Record<string, string>;
  readonly bytes: Buffer;
}

export async function download(request: APIRequestContext, client: Client, id: string): Promise<Download> {
  const headers: Record<string, string> = client.token === null ? {} : { Authorization: `Bearer ${client.token}` };
  const response = await request.fetch(`${client.base}${FILES}/${id}/content`, { headers, failOnStatusCode: false });
  return { status: response.status(), headers: response.headers(), bytes: await response.body() };
}

/** The bytes of a file that was made. */
export async function bytesOf(request: APIRequestContext, client: Client, file: Resource): Promise<Buffer> {
  expect(file.attributes.status, JSON.stringify(file.attributes)).toBe('completed');
  const { status, bytes } = await download(request, client, file.id);
  expect(status).toBe(200);
  expect(bytes.length).toBe(file.attributes.bytes);
  return bytes;
}

/** The parts of a ZIP by name, from its central directory. */
function partsOf(zip: Buffer): Map<string, string> {
  const parts = new Map<string, string>();
  const end = zip.lastIndexOf(Buffer.from([0x50, 0x4b, 5, 6]));
  expect(end, 'a ZIP').toBeGreaterThan(0);
  let at = zip.readUInt32LE(end + 16);
  for (let n = zip.readUInt16LE(end + 10); n > 0; n -= 1) {
    const [method, size] = [zip.readUInt16LE(at + 10), zip.readUInt32LE(at + 20)];
    const [name, extra, comment] = [zip.readUInt16LE(at + 28), zip.readUInt16LE(at + 30), zip.readUInt16LE(at + 32)];
    const local = zip.readUInt32LE(at + 42);
    const start = local + 30 + zip.readUInt16LE(local + 26) + zip.readUInt16LE(local + 28);
    const packed = zip.subarray(start, start + size);
    parts.set(zip.toString('utf8', at + 46, at + 46 + name), (method === 8 ? inflateRawSync(packed) : packed).toString('utf8'));
    at += 46 + name + extra + comment;
  }
  return parts;
}

const plain = (xml: string): string =>
  xml.replace(/<[^>]*>/g, '').replace(/&lt;/g, '<').replace(/&gt;/g, '>').replace(/&quot;/g, '"').replace(/&apos;|&#39;/g, "'").replace(/&amp;/g, '&');

/** A workbook as `[sheet name, its rows]`, each row its filled cells as text. */
export function workbook(bytes: Buffer): [string, string[][]][] {
  const parts = partsOf(bytes);
  const shared = [...(parts.get('xl/sharedStrings.xml') ?? '').matchAll(/<si>(.*?)<\/si>/gs)].map(([, text]) => plain(text));
  const names = [...(parts.get('xl/workbook.xml') ?? '').matchAll(/<sheet name="([^"]*)"/g)].map(([, name]) => plain(name));
  return names.map((name, index) => {
    const sheet = parts.get(`xl/worksheets/sheet${index + 1}.xml`) ?? '';
    const rows = [...sheet.matchAll(/<row [^>]*>(.*?)<\/row>/gs)].map(([, row]) =>
      [...row.matchAll(/<c ([^>]*)>(.*?)<\/c>/gs)].map(([, about, cell]) => {
        const value = /<v>(.*?)<\/v>/s.exec(cell)?.[1] ?? plain(cell);
        return about.includes('t="s"') ? shared[Number(value)] : plain(value);
      }));
    return [name, rows];
  });
}

/** A CSV's lines, without the byte order mark it must begin with. */
export function linesOf(bytes: Buffer): string[] {
  expect([...bytes.subarray(0, 3)], 'the byte order mark').toEqual([0xef, 0xbb, 0xbf]);
  return bytes.subarray(3).toString('utf8').trimEnd().split('\r\n');
}
