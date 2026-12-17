/**
 * `kelta config` (kn-dev spec p5/20): the tenant's config types as commands, one item at a time.
 * Whole trees are `kn config` (spec p2/20, p2/31, p2/36).
 */
import type { CommandDefinition, Example } from '../../command.ts';
import { bare, verbOf } from '../describe.ts';
import {
  dispatch,
  READ_VERBS,
  seedPullOptions,
  staticOptions,
  VERB_SUMMARIES,
  type Verb,
  WRITE_VERBS,
} from './dispatch.ts';

const VERB_EXAMPLES: Record<Verb, readonly Example[]> = {
  list: [
    { command: 'kelta config <type> list --prefix <prefix>', description: 'the items whose key starts with a prefix' },
  ],
  get: [{ command: 'kelta config <type> get <key>', description: 'one item form, ready to edit and apply' }],
  schema: [{ command: 'kelta config <type> schema', description: "the type's schema: the flags apply takes" }],
  apply: [
    { command: 'kelta config <type> apply -f <file> --yes', description: 'plan and apply the item forms of a file' },
    { command: 'kelta config <type> apply -f <file> --dry-run', description: 'print the plan only' },
  ],
  delete: [
    { command: 'kelta config <type> delete <key> --yes', description: 'plan and apply the deletion of an item' },
  ],
};

export const config: CommandDefinition = {
  group: null,
  name: 'config',
  summary: "Read and change the tenant's configuration, one config type at a time (kelta config --help)",
  arguments: [{ name: 'args', description: '<type> <verb> [arguments]', required: false }],
  options: [],
  dangerous: true,
  requiresSession: true,
  examples: [
    { command: 'kelta config', description: "the tenant's config types" },
    { command: 'kelta config <type> list', description: 'the items of a config type' },
  ],
  asks: (args) => (args[1] === 'apply' || args[1] === 'delete') && !args.includes('--dry-run'),
  passthrough: true,
  verbs: [...READ_VERBS, ...WRITE_VERBS]
    .map((verb) =>
      verbOf({
        command: `kelta config <type> ${verb}`,
        verb,
        summary: VERB_SUMMARIES[verb],
        parser: staticOptions(bare(`kelta config <type> ${verb}`), verb),
        examples: VERB_EXAMPLES[verb],
        ...(verb === 'apply' ? { flagsFrom: 'kelta config <type> schema' } : {}),
      }),
    )
    .concat(
      verbOf({
        command: 'kelta config seed',
        verb: 'seed',
        summary: 'write the published rows of a collection as seed files (bundle seed/)',
        parser: seedPullOptions(bare('kelta config seed').argument('<verb>', 'pull')),
        examples: [
          {
            command: 'kelta config seed pull field-definition-sets --out <dir>',
            description: 'the published definition sets as seed files',
          },
        ],
      }),
    ),
  run: (ctx, args) => dispatch(ctx, args),
};
