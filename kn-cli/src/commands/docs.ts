/**
 * `kelta docs [list | <topic>]` (kn-dev spec p5/22 C4): the topics are kn-cli's `docs/*.md`,
 * compiled into the binary. `list` (the default) prints `<topic> — <its first heading>`, sorted;
 * a topic prints its markdown. No session.
 */
import agent from '../../docs/agent.md' with { type: 'text' };
import commands from '../../docs/commands.md' with { type: 'text' };
import mcp from '../../docs/mcp.md' with { type: 'text' };
import { type CommandDefinition, PRINTED } from '../command.ts';
import { CliError } from '../errors.ts';

export const TOPICS: Readonly<Record<string, string>> = { agent, commands, mcp };

export function titleOf(markdown: string): string {
  return /^#\s+(.+)$/m.exec(markdown)?.[1]?.trim() ?? '';
}

export function topicList(): Array<{ topic: string; title: string }> {
  return Object.keys(TOPICS)
    .sort()
    .map((topic) => ({ topic, title: titleOf(TOPICS[topic] as string) }));
}

export const docs: CommandDefinition = {
  group: null,
  name: 'docs',
  summary: 'Print the agent guide and the other topics (kelta docs lists them)',
  arguments: [{ name: 'topic', description: 'list (the default), or a topic', required: false }],
  options: [],
  dangerous: false,
  requiresSession: false,
  examples: [
    { command: 'kelta docs', description: 'the topics' },
    { command: 'kelta docs agent', description: 'the guide for an agent that drives the CLI' },
  ],
  async run(ctx, args) {
    const topic = args[0] ?? 'list';
    if (topic === 'list') {
      const topics = topicList();
      return { data: { topics }, text: topics.map((t) => `${t.topic} — ${t.title}`).join('\n') };
    }
    const markdown = TOPICS[topic];
    if (markdown === undefined || !Object.hasOwn(TOPICS, topic)) {
      throw new CliError(
        'INVALID_ARGUMENTS',
        `no topic '${topic}'; the topics are ${Object.keys(TOPICS).sort().join(', ')}`,
      );
    }
    if (ctx.output === 'json') return { data: { topic, title: titleOf(markdown), markdown }, text: null };
    ctx.rt.io.out(markdown.endsWith('\n') ? markdown : `${markdown}\n`);
    return PRINTED;
  },
};
