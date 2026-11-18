/**
 * `kelta config` (kn-dev spec p5/20): the tenant's config types as commands, one item at a time.
 * Whole trees are `kn config` (spec p2/20, p2/31, p2/36).
 */
import type { CommandDefinition } from '../../command.ts';
import { dispatch } from './dispatch.ts';

export const config: CommandDefinition = {
  group: null,
  name: 'config',
  summary: "Read and change the tenant's configuration, one config type at a time (kelta config --help)",
  arguments: [{ name: 'args', description: '<type> <verb> [arguments]', required: false }],
  options: [],
  dangerous: true,
  requiresSession: true,
  passthrough: true,
  run: (ctx, args) => dispatch(ctx, args),
};
