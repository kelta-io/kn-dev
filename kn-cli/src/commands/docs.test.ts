import { readFileSync } from 'node:fs';

import { describe, expect, it } from 'vitest';

import { COMMANDS, GROUPS } from '../cli.ts';
import { parseLine } from '../testing/argv.ts';
import { DEV, fakeRuntime } from '../testing/fakes.ts';
import { cli } from '../testing/seed.ts';
import { TOPICS } from './docs.ts';
import { buildManifest } from './manifest.ts';
import { renderReference } from './reference.ts';

function read(name: string): string {
  return readFileSync(new URL(`../../docs/${name}`, import.meta.url), 'utf-8');
}

describe('kelta docs (kn-dev spec p5/22 C4, C5)', () => {
  it('list and one topic', async () => {
    const rt = fakeRuntime();
    expect(await cli(rt, ['docs'])).toBe(0);
    const listed = rt.captured.out;
    expect(listed).toBe(
      'agent — The kelta CLI for agents\ncommands — Command reference\nmcp — MCP clients and kn-mcp\n',
    );
    rt.captured.out = '';
    expect(await cli(rt, ['docs', 'list'])).toBe(0);
    expect(rt.captured.out).toBe(listed);
    rt.captured.out = '';
    expect(await cli(rt, ['docs', 'agent'])).toBe(0);
    expect(rt.captured.out).toBe(read('agent.md'));
    rt.captured.out = '';
    expect(await cli(rt, ['docs', 'mcp', '--output', 'json'])).toBe(0);
    expect(JSON.parse(rt.captured.out)).toEqual({
      topic: 'mcp',
      title: 'MCP clients and kn-mcp',
      markdown: read('mcp.md'),
    });
    rt.captured.out = '';
    expect(await cli(rt, ['docs', '--output', 'json'])).toBe(0);
    expect(JSON.parse(rt.captured.out).topics.map((t: { topic: string }) => t.topic)).toEqual([
      'agent',
      'commands',
      'mcp',
    ]);
    expect(rt.requests).toEqual([]);
  });

  it('unknown topic', async () => {
    for (const topic of ['nope', 'constructor', '__proto__']) {
      const rt = fakeRuntime();
      expect(await cli(rt, ['docs', topic])).toBe(2);
      const error = (JSON.parse(rt.captured.err) as { errors: Array<{ code: string; detail: string }> }).errors[0];
      expect(error?.code).toBe('INVALID_ARGUMENTS');
      expect(error?.detail).toContain('agent, commands, mcp');
    }
  });

  it('commands.md equals the generation', () => {
    const generated = renderReference(buildManifest(COMMANDS, DEV).commands, GROUPS);
    expect(read('commands.md'), 'stale: run pnpm run gen:docs').toBe(generated);
    expect(TOPICS.commands).toBe(generated);
    for (const command of COMMANDS) {
      const name = ['kelta', command.group, command.name].filter((p) => p !== null).join(' ');
      expect(generated).toContain(`### ${name}\n`);
    }
  });

  it('every kelta line in the docs parses', async () => {
    let checked = 0;
    for (const name of ['agent.md', 'mcp.md']) {
      const blocks = read(name).match(/```bash\n[\s\S]*?```/g) ?? [];
      for (const block of blocks) {
        for (const line of block.split('\n').filter((l) => l.startsWith('kelta '))) {
          checked += 1;
          expect(await parseLine(line), `${name}: ${line}`).not.toBeNull();
        }
      }
    }
    expect(checked).toBeGreaterThan(15);
  });
});
