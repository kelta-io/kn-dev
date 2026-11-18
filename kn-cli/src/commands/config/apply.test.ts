import { mkdtempSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import path from 'node:path';

import { describe, expect, it } from 'vitest';

import { configRequests, configWorld } from '../../testing/config.ts';
import { cli } from '../../testing/seed.ts';
import { itemsOfText, MAX_FILE_BYTES } from './apply.ts';

function file(name: string, content: unknown): string {
  const dir = mkdtempSync(path.join(tmpdir(), 'kn-cli-config-'));
  const at = path.join(dir, name);
  writeFileSync(at, typeof content === 'string' ? content : JSON.stringify(content));
  return at;
}

const PICKLIST = 'global-picklists';

describe('kelta config <type> apply (kn-dev spec p5/20 C13, C14)', () => {
  it('one object or an array per file', async () => {
    const { rt, config } = await configWorld();
    const one = file('one.json', { name: 'a', values: [] });
    const many = file('many.json', [
      { name: 'b', values: [] },
      { name: 'c', values: [] },
    ]);
    expect(await cli(rt, ['config', PICKLIST, 'apply', '-f', one, '--file', many, '--yes'])).toBe(0);
    expect([...(config.items.get(PICKLIST)?.keys() ?? [])].sort()).toEqual(['a', 'b', 'c']);
    expect(config.plans).toHaveLength(1);
    expect(config.applies).toHaveLength(1);
    expect(config.plans[0]?.items).toHaveLength(3);
    expect(await cli(rt, ['config', PICKLIST, 'apply', '-f', file('bad.json', [1]), '--yes'])).toBe(2);
    expect(await cli(rt, ['config', PICKLIST, 'apply', '-f', file('bad.json', '{'), '--yes'])).toBe(2);
    expect(await cli(rt, ['config', PICKLIST, 'apply', '-f', '/nonexistent/x.json', '--yes'])).toBe(2);
  });

  it('stdin once', async () => {
    const { rt, config } = await configWorld();
    rt.stdin = JSON.stringify({ name: 'from-stdin', values: [] });
    expect(await cli(rt, ['config', PICKLIST, 'apply', '-f', '-', '--yes'])).toBe(0);
    expect(config.items.get(PICKLIST)?.has('from-stdin')).toBe(true);
    expect(await cli(rt, ['config', PICKLIST, 'apply', '-f', '-', '-f', '-', '--yes'])).toBe(2);
    expect(rt.captured.err).toContain('read once');
  });

  it('32 MiB cap', () => {
    expect(() => itemsOfText(`"${'x'.repeat(MAX_FILE_BYTES)}"`, 'big')).toThrow(
      expect.objectContaining({ code: 'INVALID_ARGUMENTS' }),
    );
  });

  it('flags need at most one item', async () => {
    const many = file('many.json', [{ name: 'b' }, { name: 'c' }]);
    const { rt, config } = await configWorld();
    expect(await cli(rt, ['config', PICKLIST, 'apply', '-f', many, '--restricted', 'true', '--yes'])).toBe(2);
    expect(config.plans).toEqual([]);
  });

  it('the base item is the file, else the live item, else {}', async () => {
    const { rt, config } = await configWorld();
    config.put(PICKLIST, { name: 'p', displayName: 'Live', values: ['x'] });
    // The file.
    const from = file('p.json', { name: 'p', displayName: 'File', values: [] });
    expect(await cli(rt, ['config', PICKLIST, 'apply', 'p', '-f', from, '--restricted', 'true', '--yes'])).toBe(0);
    expect(config.items.get(PICKLIST)?.get('p')).toEqual({
      name: 'p',
      displayName: 'File',
      values: [],
      restricted: true,
    });
    // The live item.
    expect(await cli(rt, ['config', PICKLIST, 'apply', 'p', '--display-name', 'Edited', '--yes'])).toBe(0);
    expect(config.items.get(PICKLIST)?.get('p')).toEqual({
      name: 'p',
      displayName: 'Edited',
      values: [],
      restricted: true,
    });
    // {}.
    expect(await cli(rt, ['config', PICKLIST, 'apply', '--name', 'new', '--sort-order', '3', '--yes'])).toBe(0);
    expect(config.items.get(PICKLIST)?.get('new')).toEqual({ name: 'new', sortOrder: 3 });
    // A missing key is not found; nothing at all is a usage error.
    expect(await cli(rt, ['config', PICKLIST, 'apply', 'absent', '--display-name', 'x', '--yes'])).toBe(4);
    expect(rt.captured.err).toContain('CONFIG_ITEM_NOT_FOUND');
    expect(await cli(rt, ['config', PICKLIST, 'apply', '--yes'])).toBe(2);
  });

  it('another pointer changed is ITEM_CHANGED', async () => {
    const { rt, config } = await configWorld();
    config.put(PICKLIST, { name: 'p', displayName: 'P', values: [] });
    config.afterRead = () => config.put(PICKLIST, { name: 'p', displayName: 'P', values: ['added elsewhere'] });
    expect(await cli(rt, ['config', PICKLIST, 'apply', 'p', '--restricted', 'true', '--yes'])).toBe(5);
    expect(rt.captured.err).toContain('ITEM_CHANGED');
    expect(config.applies).toEqual([]);
    expect(config.items.get(PICKLIST)?.get('p')?.values).toEqual(['added elsewhere']);
  });

  it('another key is KEY_MISMATCH', async () => {
    const { rt, config } = await configWorld();
    config.put(PICKLIST, { name: 'p', values: [] });
    expect(await cli(rt, ['config', PICKLIST, 'apply', 'p', '--name', 'q', '--yes'])).toBe(2);
    expect(rt.captured.err).toContain('KEY_MISMATCH');
    expect(config.applies).toEqual([]);
    expect(configRequests(rt).at(-1)).toBe('POST /api/admin/config/plans');
  });
});
