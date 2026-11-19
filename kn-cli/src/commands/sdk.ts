/**
 * `kelta sdk types [--out <file>] [--check] [--schemas <dir>]` (kn-dev spec p5/22 C15): `@kn/sdk`'s
 * generator (spec p2/10) with the CLI's session. The caller's readable collection schemas
 * (`schemasFromApi` through `http/sdk.ts`), or a directory's (`schemasFromDir`, no session), become
 * one TypeScript module, written through a new file and a rename. `--check` writes nothing and is
 * `TYPES_STALE` (exit 1) when the file differs. There is no second generator and no `--token`.
 */
import { randomBytes } from 'node:crypto';
import { readFileSync, renameSync, unlinkSync, writeFileSync } from 'node:fs';
import path from 'node:path';

import { type CollectionSchemaInput, generateTypes, schemasFromApi, schemasFromDir } from '@kn/sdk/codegen';

import { type CommandDefinition, stringOption } from '../command.ts';
import { resolveConnection } from '../config/resolve.ts';
import { ApiFailure, CliError } from '../errors.ts';
import { sdkClient } from '../http/sdk.ts';

export const DEFAULT_OUT = 'kn-types.ts';

function generationFailed(error: unknown): CliError {
  const message = error instanceof Error ? error.message : String(error);
  return new CliError('TYPES_GENERATION_FAILED', message);
}

/** Writes `file` through a new file in its directory and a rename. */
export function writeThroughRename(file: string, content: string): void {
  const temporary = path.join(path.dirname(file), `.${path.basename(file)}.${randomBytes(8).toString('hex')}.tmp`);
  try {
    writeFileSync(temporary, content, { flag: 'wx' });
    renameSync(temporary, file);
  } catch (error) {
    try {
      unlinkSync(temporary);
    } catch {
      // renamed or never created
    }
    throw error;
  }
}

function readOrNull(file: string): string | null {
  try {
    return readFileSync(file, 'utf-8');
  } catch (error) {
    if ((error as NodeJS.ErrnoException).code === 'ENOENT') return null;
    throw error;
  }
}

export const sdkTypes: CommandDefinition = {
  group: 'sdk',
  name: 'types',
  summary: "Generate TypeScript types for the tenant's collections (@kn/sdk codegen)",
  arguments: [],
  options: [
    { flags: '--out <file>', description: `the module to write (default ${DEFAULT_OUT})` },
    { flags: '--check', description: 'write nothing; exit 1 (TYPES_STALE) when the file differs' },
    { flags: '--schemas <dir>', description: 'read *.schema.json files from a directory instead (no session)' },
  ],
  dangerous: false,
  requiresSession: true,
  examples: [
    { command: 'kelta sdk types --out src/kn-types.ts', description: "the tenant's collections as types" },
    { command: 'kelta sdk types --out src/kn-types.ts --check', description: 'fail CI when the types are stale' },
    { command: 'kelta sdk types --schemas <dir> --out <file>', description: 'types from schema files, offline' },
  ],
  async run(ctx, _args, options) {
    const { rt } = ctx;
    const out = path.resolve(rt.process.cwd(), stringOption(options, 'out') ?? DEFAULT_OUT);
    const directory = stringOption(options, 'schemas');
    let inputs: CollectionSchemaInput[];
    if (directory !== undefined) {
      try {
        inputs = await schemasFromDir(path.resolve(rt.process.cwd(), directory));
      } catch (error) {
        throw generationFailed(error);
      }
    } else {
      // AUTH_REQUIRED before any request when there is no connection.
      const connection = resolveConnection(rt, ctx.verbose, ctx.profile);
      try {
        inputs = await schemasFromApi(sdkClient(rt, connection, ctx.verbose));
      } catch (error) {
        if (error instanceof CliError || error instanceof ApiFailure) throw error;
        throw generationFailed(error);
      }
    }
    let generated: string;
    try {
      generated = generateTypes(inputs);
    } catch (error) {
      throw generationFailed(error);
    }
    const collections = [...inputs]
      .sort((a, b) => (a.name < b.name ? -1 : a.name > b.name ? 1 : 0))
      .map((input) => ({ name: input.name, schemaHash: input.schemaHash }));
    const current = readOrNull(out);
    const changed = current !== generated;
    if (options.check === true) {
      if (changed) {
        throw new CliError('TYPES_STALE', `${out} differs from the generation; run kelta sdk types --out ${out}`);
      }
      return { data: { file: out, collections, changed: false }, text: `${out} is up to date` };
    }
    if (changed) writeThroughRename(out, generated);
    return {
      data: { file: out, collections, changed },
      text: changed ? `wrote ${collections.length} collections to ${out}` : `${out} is up to date`,
    };
  },
};
