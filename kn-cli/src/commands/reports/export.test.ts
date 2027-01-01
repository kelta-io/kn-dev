import { mkdirSync, mkdtempSync, readdirSync, readFileSync, statSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { describe, expect, it } from 'vitest';

import { jsonApi } from '../../testing/fakes.ts';
import { FILE, REPORT, reportsWorld } from '../../testing/reports.ts';
import { cli } from '../../testing/seed.ts';
import { bodyOf, errorOf, sent } from '../../testing/world.ts';

function folder(): string {
  return mkdtempSync(path.join(tmpdir(), 'kn-cli-export-'));
}

function line(out: string, ...extra: string[]): string[] {
  return ['reports', 'export', 'pipeline', '--format', 'pdf', '--out', out, ...extra];
}

/** A body that hands over `chunks`, then ends as `end` says. */
function body(chunks: string[], end: (controller: ReadableStreamDefaultController<Uint8Array>) => void): Response {
  const left = [...chunks];
  return new Response(
    new ReadableStream<Uint8Array>({
      pull(controller) {
        const next = left.shift();
        if (next === undefined) end(controller);
        else controller.enqueue(new TextEncoder().encode(next));
      },
    }),
    { headers: { 'Content-Type': 'application/pdf' } },
  );
}

function refusal(status: number, code: string): Response {
  return jsonApi({ errors: [{ status: String(status), code, detail: code }] }, status);
}

describe('reports export (kn-dev spec p11/07 R21)', () => {
  it('asks, waits and writes', async () => {
    const dir = folder();
    const out = path.join(dir, 'report.pdf');
    const { rt } = await reportsWorld({
      file: [{ status: 'queued' }, { status: 'running' }, { status: 'completed', bytes: 17 }],
    });
    const start = rt.now();
    expect(await cli(rt, line(out))).toBe(0);
    expect(rt.now() - start).toBe(1000 + 2000 + 4000);
    expect(readFileSync(out, 'utf-8')).toBe('%PDF-1.7 the file');
    expect(statSync(out).mode & 0o777).toBe(0o600);
    expect(readdirSync(dir)).toEqual(['report.pdf']);
    expect(rt.captured.out).toBe(`wrote 17 bytes to ${out}\n`);
    expect(bodyOf(rt, 'POST', '/api/report-files')).toEqual({
      data: {
        type: 'report-files',
        attributes: { format: 'pdf', parameters: {}, timeZone: 'Europe/Berlin' },
        relationships: { report: { data: { type: 'reports', id: REPORT } } },
      },
    });
    const download = rt.requests.at(-1);
    expect(download?.url.endsWith(`/api/report-files/${FILE}/content`)).toBe(true);
    expect(download?.headers.accept).toBe('application/pdf');
    expect(download?.redirect).toBe('manual');
  });

  it('--output json, a path from the working directory', async () => {
    const { rt } = await reportsWorld();
    expect(await cli(rt, line('report.pdf', '--output', 'json'))).toBe(0);
    expect(JSON.parse(rt.captured.out)).toEqual({
      file: path.join(rt.process.cwd(), 'report.pdf'),
      bytes: 17,
      format: 'pdf',
      fileId: FILE,
      reportId: REPORT,
    });
    expect(rt.captured.err).toBe('');
  });

  it('arguments are checked before anything is asked for', async () => {
    const dir = folder();
    const out = path.join(dir, 'report.pdf');
    const taken = path.join(dir, 'taken.pdf');
    writeFileSync(taken, 'mine');
    const { rt } = await reportsWorld();
    for (const [argv, exit] of [
      [['reports', 'export', 'pipeline', '--out', out], 2],
      [['reports', 'export', 'pipeline', '--format', 'docx', '--out', out], 2],
      [['reports', 'export', 'pipeline', '--format', 'pdf'], 2],
      [line(out, '--dataset', 'won'), 2],
      [line(out, '--timeout', '0'), 2],
      [line(out, '--param', 'x'), 2],
      [line(path.join(dir, 'nowhere', 'report.pdf')), 2],
      [line(taken), 5],
    ] as const) {
      expect(await cli(rt, [...argv]), argv.join(' ')).toBe(exit);
    }
    expect(errorOf(rt).code).toBe('FILE_EXISTS');
    expect(rt.requests).toEqual([]);
    expect(readFileSync(taken, 'utf-8')).toBe('mine');
  });

  it('a CSV of several data sets needs --dataset', async () => {
    const page = {
      title: 'Pipeline',
      parameters: [],
      datasets: [
        { key: 'won', title: 'Won' },
        { key: 'open', title: 'Open' },
      ],
    };
    const out = path.join(folder(), 'report.csv');
    const { rt } = await reportsWorld({ page });
    const csv = ['reports', 'export', 'pipeline', '--format', 'csv', '--out', out];
    expect(await cli(rt, csv)).toBe(2);
    expect(errorOf(rt).detail).toContain('won, open');
    expect(await cli(rt, [...csv, '--dataset', 'lost'])).toBe(2);
    expect(sent(rt).some((r) => r.startsWith('POST'))).toBe(false);
    expect(await cli(rt, [...csv, '--dataset', 'open'])).toBe(0);
    expect(bodyOf(rt, 'POST', '/api/report-files')).toMatchObject({
      data: { attributes: { format: 'csv', dataset: 'open' } },
    });
  });

  it('a file that failed says why', async () => {
    for (const [problem, words] of [
      [{ code: 'REPORT_FILE_TOO_LARGE', of: 'pages', limit: 100 }, 'more than 100 pages'],
      [{ code: 'REPORT_FILE_TOO_LARGE', of: 'content' }, 'too large for one file'],
      [{ code: 'REPORT_FILE_NOT_ALLOWED' }, 'changed since you asked'],
      [{ code: 'REPORT_INVALID' }, 'no longer works'],
      [{ code: 'QUERY_TIMEOUT' }, 'took too long'],
      [{ code: 'REPORT_FILE_FAILED' }, 'try again'],
    ] as const) {
      const dir = folder();
      const { rt } = await reportsWorld({ file: [{ status: 'failed', problem }] });
      expect(await cli(rt, line(path.join(dir, 'report.pdf')))).toBe(1);
      expect(errorOf(rt)).toMatchObject({ code: 'REPORT_FILE_FAILED', meta: { fileId: FILE, problem } });
      expect(errorOf(rt).detail).toContain(words);
      expect(readdirSync(dir)).toEqual([]);
    }
  });

  it('the wait ends with --timeout, or with an interrupt', async () => {
    const dir = folder();
    const { rt, fake } = await reportsWorld({ file: [{ status: 'running' }] });
    const start = rt.now();
    expect(await cli(rt, line(path.join(dir, 'report.pdf'), '--timeout', '9'))).toBe(1);
    expect(errorOf(rt)).toMatchObject({ code: 'WAIT_TIMEOUT', meta: { fileId: FILE } });
    expect(rt.now() - start).toBe(9000);
    fake.answers.set(`GET /api/report-files/${FILE}`, () => {
      rt.interrupt();
      return jsonApi({ data: { type: 'report-files', id: FILE, attributes: { status: 'running' } } });
    });
    expect(await cli(rt, line(path.join(dir, 'report.pdf')))).toBe(1);
    expect(errorOf(rt)).toMatchObject({ code: 'WAIT_INTERRUPTED', meta: { fileId: FILE } });
    expect(rt.interrupts).toEqual([]);
    expect(readdirSync(dir)).toEqual([]);
  });

  it("the server's refusals keep their exit codes, at each step", async () => {
    for (const [route, status, code, exit] of [
      ['POST /api/report-files', 403, 'REPORT_RECORDS_NOT_EXPORTABLE', 1],
      ['POST /api/report-files', 429, 'REPORT_FILE_LIMIT', 5],
      [`GET /api/report-files/${FILE}`, 409, 'REPORT_RESULT_OUTDATED', 5],
      [`GET /api/report-files/${FILE}/content`, 404, 'NOT_FOUND', 4],
    ] as const) {
      const dir = folder();
      const { rt, fake } = await reportsWorld();
      fake.answers.set(route, () => refusal(status, code));
      expect(await cli(rt, line(path.join(dir, 'report.pdf'))), code).toBe(exit);
      expect(errorOf(rt).code).toBe(code);
      expect(readdirSync(dir)).toEqual([]);
    }
  });
});

describe('the download (kn-dev spec p11/07 R21, K5)', () => {
  it('writes each piece as it comes', async () => {
    const dir = folder();
    const seen: number[] = [];
    const { rt } = await reportsWorld({
      file: [{ status: 'completed', bytes: 6 }],
      content: () => {
        const sizes = () => readdirSync(dir).map((name) => statSync(path.join(dir, name)).size);
        let n = 0;
        return new Response(
          new ReadableStream<Uint8Array>(
            {
              pull(controller) {
                seen.push(...sizes());
                n += 1;
                if (n > 3) controller.close();
                else controller.enqueue(new TextEncoder().encode('ab'));
              },
            },
            { highWaterMark: 0 },
          ),
        );
      },
    });
    expect(await cli(rt, line(path.join(dir, 'report.pdf')))).toBe(0);
    expect(seen).toEqual([0, 2, 4, 6]);
  });

  it('one that breaks off leaves nothing', async () => {
    const dir = folder();
    const { rt } = await reportsWorld({
      content: () => body(['%PDF'], (controller) => controller.error(new Error('connection reset'))),
    });
    expect(await cli(rt, line(path.join(dir, 'report.pdf')))).toBe(1);
    expect(errorOf(rt).code).toBe('NETWORK_ERROR');
    expect(readdirSync(dir)).toEqual([]);
  });

  it('one that ends early leaves nothing', async () => {
    const dir = folder();
    const { rt } = await reportsWorld({ content: () => body(['%PDF'], (controller) => controller.close()) });
    expect(await cli(rt, line(path.join(dir, 'report.pdf')))).toBe(1);
    expect(errorOf(rt)).toMatchObject({ code: 'INVALID_RESPONSE' });
    expect(errorOf(rt).detail).toContain("4 of the file's 17 bytes");
    expect(readdirSync(dir)).toEqual([]);
  });

  it('an interrupt midway leaves nothing', async () => {
    const dir = folder();
    const world = await reportsWorld({ content: () => body(['%PDF'], () => world.rt.interrupt()) });
    expect(await cli(world.rt, line(path.join(dir, 'report.pdf')))).toBe(1);
    expect(errorOf(world.rt).code).toBe('WAIT_INTERRUPTED');
    expect(readdirSync(dir)).toEqual([]);
  });

  it('a file made meanwhile is kept', async () => {
    const dir = folder();
    const out = path.join(dir, 'report.pdf');
    const { rt } = await reportsWorld({
      file: [{ status: 'completed' }],
      content: () =>
        body(['%PDF'], (controller) => {
          mkdirSync(out);
          controller.close();
        }),
    });
    expect(await cli(rt, line(out))).toBe(5);
    expect(errorOf(rt).code).toBe('FILE_EXISTS');
    expect(readdirSync(dir)).toEqual(['report.pdf']);
  });

  it('a redirect is refused, and the token is in no output', async () => {
    const dir = folder();
    const { rt } = await reportsWorld({
      content: () => new Response(null, { status: 302, headers: { Location: 'https://elsewhere.example/' } }),
    });
    expect(await cli(rt, line(path.join(dir, 'report.pdf'), '--verbose', '--output', 'json'))).toBe(1);
    expect(rt.captured.err).toContain('REDIRECT_REFUSED');
    expect(rt.requests.some((r) => r.url.includes('elsewhere'))).toBe(false);
    const token = rt.requests.at(-1)?.headers.authorization?.replace('Bearer ', '') ?? '';
    expect(token).not.toBe('');
    expect(rt.captured.err).toContain('[redacted]');
    expect(rt.captured.err + rt.captured.out).not.toContain(token);
  });

  it('a 401 refreshes once and sends again', async () => {
    const dir = folder();
    let asks = 0;
    const { rt, platform } = await reportsWorld({
      content: () => {
        asks += 1;
        return asks === 1 ? refusal(401, 'UNAUTHENTICATED') : new Response('%PDF-1.7 the file');
      },
    });
    expect(await cli(rt, line(path.join(dir, 'report.pdf')))).toBe(0);
    expect(platform.refreshCount).toBe(1);
    expect(readFileSync(path.join(dir, 'report.pdf'), 'utf-8')).toBe('%PDF-1.7 the file');
  });
});
