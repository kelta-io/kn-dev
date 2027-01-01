/**
 * `kelta reports check <file>` (kn-dev spec p11/07 R21): what is wrong with a report definition, a
 * line per problem. Nothing is saved and no record is read. Needs `CREATE_REPORTS`.
 */
import { readFileSync } from 'node:fs';
import path from 'node:path';

import type { CommandDefinition, Context } from '../../command.ts';
import { resolveConnection } from '../../config/resolve.ts';
import { CliError, EXIT } from '../../errors.ts';
import { cell } from '../shared/lists.ts';
import { callOne } from '../shared/request.ts';

interface Problem {
  pointer: string;
  code: string;
  severity: string;
  detail: string;
  hint?: string;
}

function isObject(value: unknown): value is Record<string, unknown> {
  return typeof value === 'object' && value !== null && !Array.isArray(value);
}

/** The definition in `file`: the document itself, or an item's `definition`. */
function definitionIn(ctx: Context, file: string): Record<string, unknown> {
  let document: unknown;
  try {
    document = JSON.parse(readFileSync(path.resolve(ctx.rt.process.cwd(), file), 'utf-8'));
  } catch (error) {
    const code = (error as NodeJS.ErrnoException).code;
    throw new CliError('INVALID_ARGUMENTS', code === undefined ? `${file} is not JSON` : `${file}: ${code}`);
  }
  const definition = isObject(document) && 'definition' in document ? document.definition : document;
  if (!isObject(definition)) throw new CliError('INVALID_ARGUMENTS', `${file} holds no report definition`);
  return definition;
}

/** `<severity>`, the pointer (`-` is the definition itself), the code and the message, tab-separated. */
function line(problem: Problem): string {
  const hint = problem.hint === undefined ? '' : ` ${problem.hint}`;
  const pointer = problem.pointer === '' ? '-' : problem.pointer;
  return [problem.severity, pointer, problem.code, `${problem.detail}${hint}`].map(cell).join('\t');
}

export const check: CommandDefinition = {
  group: 'reports',
  name: 'check',
  summary: 'Check a report definition, and exit 1 when it has an error',
  arguments: [
    { name: 'file', description: 'a JSON file: a report.v1 definition, or an item with a definition', required: true },
  ],
  options: [],
  dangerous: false,
  requiresSession: true,
  examples: [{ command: 'kelta reports check <file>', description: 'the problems of a definition, a line each' }],
  async run(ctx, args) {
    const definition = definitionIn(ctx, args[0] as string);
    const connection = resolveConnection(ctx.rt, ctx.verbose, ctx.profile);
    const doc = await callOne(ctx, connection, {
      method: 'POST',
      path: '/api/report-checks',
      body: { data: { type: 'report-checks', attributes: { definition } } },
    });
    const { problems, valid } = (doc.data.attributes ?? {}) as { problems?: Problem[]; valid?: boolean };
    if (!Array.isArray(problems)) throw new CliError('INVALID_RESPONSE', 'the check holds no problems');
    const failed = valid === false || problems.some((problem) => problem.severity === 'error');
    return {
      data: doc,
      text: problems.length === 0 ? 'no problems' : problems.map(line).join('\n'),
      exitCode: failed ? EXIT.failure : EXIT.ok,
    };
  },
};
