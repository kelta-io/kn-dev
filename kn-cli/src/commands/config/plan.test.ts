import { describe, expect, it } from 'vitest';

import { configRequests, configWorld } from '../../testing/config.ts';
import { cli } from '../../testing/seed.ts';

const PICKLIST = 'global-picklists';
const NEW = ['config', PICKLIST, 'apply', '--name', 'p'];

describe('plan, show, consent, apply (kn-dev spec p5/20 C16, C17)', () => {
  it('empty plan sends no apply', async () => {
    const { rt, config } = await configWorld();
    config.put(PICKLIST, { name: 'p' });
    expect(await cli(rt, [...NEW, '--yes'])).toBe(0);
    expect(rt.captured.out.trim()).toBe('unchanged');
    expect(config.applies).toEqual([]);
  });

  it('blocked is PLAN_BLOCKED', async () => {
    const { rt, config } = await configWorld();
    config.blocked = true;
    expect(await cli(rt, [...NEW, '--yes'])).toBe(5);
    expect(rt.captured.err).toContain('PLAN_BLOCKED');
    expect(config.applies).toEqual([]);
  });

  it('--dry-run stops', async () => {
    const { rt, config } = await configWorld();
    expect(await cli(rt, [...NEW, '--dry-run'])).toBe(0);
    expect(rt.captured.out).toContain(`create ${PICKLIST} p`);
    expect(rt.captured.out).toContain('planned');
    expect(config.applies).toEqual([]);
  });

  it('no terminal and no --yes sends nothing', async () => {
    const { rt } = await configWorld();
    expect(await cli(rt, NEW)).toBe(2);
    expect(rt.captured.err).toContain('CONFIRMATION_REQUIRED');
    expect(rt.requests).toEqual([]);
    expect(await cli(rt, ['config', PICKLIST, 'delete', 'p'])).toBe(2);
    expect(rt.requests).toEqual([]);
  });

  it('the question shows the plan', async () => {
    const { rt, config } = await configWorld();
    rt.tty = { stdin: true, stdout: true, stderr: true };
    const questions: string[] = [];
    rt.io.confirm = async (question) => {
      questions.push(question);
      return false;
    };
    expect(await cli(rt, NEW)).toBe(2);
    expect(questions).toHaveLength(1);
    expect(questions[0]).toContain(`create ${PICKLIST} p`);
    expect(config.applies).toEqual([]);
    rt.io.confirm = async () => true;
    expect(await cli(rt, NEW)).toBe(0);
    expect(config.applies).toHaveLength(1);
  });

  it('PLAN_STALE is not retried', async () => {
    const { rt, config } = await configWorld();
    config.beforeApply = () => {
      config.put(PICKLIST, { name: 'p', displayName: 'elsewhere' });
    };
    expect(await cli(rt, [...NEW, '--yes'])).toBe(5);
    expect(rt.captured.err).toContain('PLAN_STALE');
    expect(configRequests(rt).filter((r) => r.startsWith('POST'))).toEqual([
      'POST /api/admin/config/plans',
      'POST /api/admin/config/applies',
    ]);
  });

  it('the apply repeats the digest and touchesAdministrators', async () => {
    const { rt, config } = await configWorld();
    expect(await cli(rt, [...NEW, '--environment', 'prod', '--yes'])).toBe(0);
    const [plan] = config.plans;
    const [apply] = config.applies;
    expect(plan).toEqual({ items: [{ configType: PICKLIST, content: { name: 'p' } }], environment: 'prod' });
    expect(apply).toEqual({
      ...plan,
      planDigest: config.digests[0],
      touchesAdministrators: false,
    });
  });

  it('destructive needs --allow-destructive', async () => {
    const { rt, config } = await configWorld();
    config.put(PICKLIST, { name: 'p', displayName: 'P' });
    config.destructiveUpdates = true;
    expect(await cli(rt, [...NEW, '--display-name', 'Q', '--yes'])).toBe(5);
    expect(rt.captured.err).toContain('DESTRUCTIVE_NOT_ALLOWED');
    expect(rt.captured.err).toContain(`update ${PICKLIST} p`);
    expect(config.applies).toEqual([]);
    expect(await cli(rt, [...NEW, '--display-name', 'Q', '--allow-destructive', '--yes'])).toBe(0);
    expect(config.applies[0]?.allowDestructive).toBe(true);
  });

  it('delete sends allowDestructive', async () => {
    const { rt, config } = await configWorld();
    config.put(PICKLIST, { name: 'p' });
    expect(await cli(rt, ['config', PICKLIST, 'delete', 'p', '--yes'])).toBe(0);
    expect(config.applies[0]).toMatchObject({ deletes: [{ type: PICKLIST, key: 'p' }], allowDestructive: true });
  });

  it('DESTRUCTIVE_NEEDS_SESSION prints the kelta approve hint', async () => {
    const { rt, config } = await configWorld();
    config.put(PICKLIST, { name: 'p' });
    config.needsSession = true;
    rt.tty.stderr = true;
    expect(await cli(rt, ['config', PICKLIST, 'delete', 'p', '--yes', '--output', 'text'])).toBe(1);
    const [digest] = config.digests;
    expect(rt.captured.err).toContain('error: DESTRUCTIVE_NEEDS_SESSION: a PAT needs an approval');
    expect(rt.captured.err).toContain(`hint: kelta approve --digest ${digest} -f <file>`);
  });
});
