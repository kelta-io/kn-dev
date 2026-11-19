/**
 * The command reference, `docs/commands.md` (kn-dev spec p5/22 C5): rendered from the command
 * manifest, one section per group. `scripts/gen-docs.ts` writes it; `docs.test.ts` fails when the
 * checked-in copy differs.
 */
import type { ManifestCommand, ManifestOption } from './manifest.ts';

function usage(
  command: ManifestCommand | { command: string; arguments: ManifestCommand['arguments'] },
  options: readonly ManifestOption[],
): string {
  const args = command.arguments.map((a) => (a.required ? `<${a.name}>` : `[${a.name}]`));
  return [command.command, ...args, ...(options.length > 0 ? ['[options]'] : [])].join(' ');
}

function cell(text: string): string {
  return text.replaceAll('|', '\\|');
}

function optionTable(options: readonly ManifestOption[]): string[] {
  if (options.length === 0) return [];
  return [
    '| Option | Description |',
    '|---|---|',
    ...options.map((o) => `| \`${cell(o.flags)}\` | ${cell(o.description)}${o.repeat ? ' (repeats)' : ''} |`),
    '',
  ];
}

function examples(list: ReadonlyArray<{ command: string; description: string }>): string[] {
  return [...list.flatMap((e) => [`- ${e.description}:`, '', '  ```bash', `  ${e.command}`, '  ```', ''])];
}

export function renderReference(
  commands: readonly ManifestCommand[],
  groups: Readonly<Record<string, string>>,
): string {
  const out: string[] = [
    '# Command reference',
    '',
    'Generated from the command definitions by `pnpm run gen:docs` (`scripts/gen-docs.ts`): do not',
    'edit it by hand. `kelta manifest` prints the same as JSON; `kelta docs agent` is the guide.',
    '',
  ];
  const order: string[] = [];
  for (const c of commands) if (!order.includes(c.group ?? '')) order.push(c.group ?? '');
  for (const group of order) {
    out.push(group === '' ? '## Top-level commands' : `## kelta ${group}`, '');
    if (group !== '' && groups[group] !== undefined) out.push(`${groups[group]}.`, '');
    for (const c of commands.filter((x) => (x.group ?? '') === group)) {
      out.push(`### ${c.command}`, '', `${c.summary}.`, '', '```text', usage(c, c.options), '```', '');
      const marks = [
        c.requiresSession ? 'needs a session' : 'needs no session',
        ...(c.dangerous ? ['may ask for consent (`--yes`)'] : []),
      ];
      out.push(`It ${marks.join('; ')}.`, '');
      out.push(...optionTable(c.options), ...examples(c.examples));
      for (const verb of c.verbs ?? []) {
        out.push(`#### ${verb.command}`, '', `${verb.summary.charAt(0).toUpperCase()}${verb.summary.slice(1)}.`, '');
        out.push('```text', usage(verb, verb.options), '```', '');
        if (verb.flagsFrom !== null) out.push(`The tenant's own flags: \`${verb.flagsFrom}\`.`, '');
        out.push(...optionTable(verb.options), ...examples(verb.examples));
      }
    }
  }
  return `${out.join('\n').trimEnd()}\n`;
}
