/**
 * A passthrough command's verbs, read from the commander commands that parse them (kn-dev spec
 * p5/22 C3), so the command manifest lists the same arguments and options the verbs take.
 */
import { Command } from 'commander';

import type { ArgumentDefinition, Example, OptionDefinition, VerbDefinition } from '../command.ts';

export function describeCommand(command: Command): {
  arguments: ArgumentDefinition[];
  options: OptionDefinition[];
} {
  return {
    arguments: command.registeredArguments.map((arg) => ({
      name: arg.name(),
      description: arg.description,
      required: arg.required,
    })),
    options: command.options.map((option) => ({
      flags: option.flags,
      description: option.description,
      // Every custom parser of a verb collects its values.
      ...(option.parseArg === undefined ? {} : { repeat: true }),
    })),
  };
}

export function verbOf(input: {
  command: string;
  verb: string;
  summary: string;
  parser: Command;
  examples: readonly Example[];
  flagsFrom?: string;
}): VerbDefinition {
  return {
    command: input.command,
    verb: input.verb,
    summary: input.summary,
    ...describeCommand(input.parser),
    examples: input.examples,
    flagsFrom: input.flagsFrom ?? null,
  };
}

/** A parser with nothing but a name, for a verb whose options are added to it. */
export function bare(name: string): Command {
  return new Command(name);
}
