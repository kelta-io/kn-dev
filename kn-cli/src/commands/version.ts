/**
 * `kelta version` (spec p5/19 R14, C28): the version, commit and target. `--version` prints the
 * version alone (`cli.ts`).
 */
import type { CommandDefinition } from '../command.ts';

export const version: CommandDefinition = {
  group: null,
  name: 'version',
  summary: 'Print the version, commit and target of this build',
  arguments: [],
  options: [],
  dangerous: false,
  requiresSession: false,
  examples: [{ command: 'kelta version --output json', description: 'the version, commit and target' }],
  async run(ctx) {
    const { version: v, commit, target } = ctx.build;
    return { data: { version: v, commit, target }, text: `kelta ${v} (${commit}) ${target}` };
  },
};
