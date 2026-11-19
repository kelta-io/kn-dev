import { mkdtempSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import path from 'node:path';

import { describe, expect, it } from 'vitest';

import { APPROVAL_EXPIRES_AT, configRequests, configWorld } from '../testing/config.ts';
import { cli } from '../testing/seed.ts';
import { MAX_FILE_BYTES } from './config/apply.ts';

const PICKLIST = 'global-picklists';
const REQUEST = { deletes: [{ type: PICKLIST, key: 'p' }] };

function requestFile(content: unknown): string {
  const file = path.join(mkdtempSync(path.join(tmpdir(), 'kn-cli-approve-')), 'plan.json');
  writeFileSync(file, typeof content === 'string' ? content : JSON.stringify(content));
  return file;
}

/** A world with `p` live and the digest its delete plans to. */
async function approveWorld() {
  const world = await configWorld();
  world.config.put(PICKLIST, { name: 'p' });
  const digest = world.config.plan(REQUEST).digest;
  return { ...world, digest };
}

describe('kelta approve (kn-dev spec p5/15 C14)', () => {
  it('plans first and shows the plan', async () => {
    const { rt, config, digest } = await approveWorld();
    rt.tty = { stdin: true, stdout: true, stderr: true };
    const questions: string[] = [];
    rt.io.confirm = async (question) => {
      questions.push(question);
      return false;
    };
    const file = requestFile(REQUEST);
    expect(await cli(rt, ['approve', '--digest', digest, '-f', file])).toBe(2);
    expect(configRequests(rt)).toEqual(['POST /api/admin/config/plans']);
    expect(questions).toHaveLength(1);
    expect(questions[0]).toContain(`delete ${PICKLIST} p  destructive`);
    expect(config.approvals).toEqual([]);
    rt.io.confirm = async () => true;
    expect(await cli(rt, ['approve', '--digest', digest, '-f', file])).toBe(0);
    expect(rt.captured.out).toContain(`delete ${PICKLIST} p  destructive`);
    expect(rt.captured.out).toContain(`approved: ${digest} until ${APPROVAL_EXPIRES_AT}`);
  });

  it('a changed digest is PLAN_CHANGED', async () => {
    const { rt, config, digest } = await approveWorld();
    config.cascades.set(`${PICKLIST}/p`, [{ type: 'list', key: 'l' }]);
    expect(await cli(rt, ['approve', '--digest', digest, '-f', requestFile(REQUEST), '--yes'])).toBe(5);
    expect(rt.captured.err).toContain('PLAN_CHANGED');
    expect(rt.captured.err).toContain('Plan again');
    expect(config.approvals).toEqual([]);
  });

  it('no terminal and no --yes sends nothing', async () => {
    const { rt, digest } = await approveWorld();
    rt.stdin = JSON.stringify(REQUEST);
    expect(await cli(rt, ['approve', '--digest', digest, '-f', requestFile(REQUEST)])).toBe(2);
    expect(rt.captured.err).toContain('CONFIRMATION_REQUIRED');
    expect(await cli(rt, ['approve', '--digest', digest, '-f', '-'])).toBe(2);
    expect(rt.requests).toEqual([]);
  });

  it('sends the request and planDigest', async () => {
    const { rt, config, digest } = await approveWorld();
    const request = { ...REQUEST, environment: 'prod' };
    expect(
      await cli(rt, ['approve', '--digest', digest, '-f', requestFile(request), '--yes', '--output', 'json']),
    ).toBe(0);
    expect(config.plans).toEqual([request]);
    expect(config.approvals).toEqual([{ ...request, planDigest: digest }]);
    expect(configRequests(rt)).toEqual(['POST /api/admin/config/plans', 'POST /api/admin/config/approvals']);
    const printed = JSON.parse(rt.captured.out) as { plan: { digest: string }; approval: { expiresAt: string } };
    expect(printed.plan.digest).toBe(digest);
    expect(printed.approval.expiresAt).toBe(APPROVAL_EXPIRES_AT);
  });

  it('stdin once and the 32 MiB cap', async () => {
    const { rt, config, digest } = await approveWorld();
    let reads = 0;
    rt.io.readStdin = async () => {
      reads += 1;
      return JSON.stringify(REQUEST);
    };
    expect(await cli(rt, ['approve', '--digest', digest, '-f', '-', '--yes'])).toBe(0);
    expect(reads).toBe(1);
    expect(config.approvals).toEqual([{ ...REQUEST, planDigest: digest }]);
    rt.requests.length = 0;
    const big = `{"x":"${'a'.repeat(MAX_FILE_BYTES)}"}`;
    rt.io.readStdin = async () => big;
    expect(await cli(rt, ['approve', '--digest', digest, '-f', '-', '--yes'])).toBe(2);
    expect(rt.captured.err).toContain('standard input is over 32 MiB');
    expect(await cli(rt, ['approve', '--digest', digest, '-f', requestFile(big), '--yes'])).toBe(2);
    expect(rt.captured.err).toContain('is over 32 MiB');
    expect(rt.requests).toEqual([]);
  });
});
