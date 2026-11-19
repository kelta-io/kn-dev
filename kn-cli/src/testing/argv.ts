/**
 * Example lines as argv (kn-dev spec p5/22 C2): a shell-like split (single and double quotes, no
 * expansion) and the placeholders `<like-this>` replaced by a fixed token. Not shipped.
 */
import { buildProgram, type ParsedLine } from '../cli.ts';
import { DEV, fakeRuntime } from './fakes.ts';

export const PLACEHOLDER_VALUE = 'x1';

export function splitLine(line: string): string[] {
  const out: string[] = [];
  let current = '';
  let quote: '"' | "'" | null = null;
  let started = false;
  for (const char of line) {
    if (quote !== null) {
      if (char === quote) quote = null;
      else current += char;
    } else if (char === '"' || char === "'") {
      quote = char;
      started = true;
    } else if (char === ' ') {
      if (started || current !== '') out.push(current);
      current = '';
      started = false;
    } else current += char;
  }
  if (quote !== null) throw new Error(`unterminated quote in ${line}`);
  if (started || current !== '') out.push(current);
  return out;
}

export function fill(line: string): string {
  return line.replace(/<[a-z][a-z0-9-]*>/g, PLACEHOLDER_VALUE);
}

/** Parses one `kelta …` line with the real program, running nothing; null when refused. */
export async function parseLine(line: string): Promise<ParsedLine | null> {
  const argv = splitLine(fill(line));
  if (argv[0] !== 'kelta') throw new Error(`${line} does not start with kelta`);
  const rt = fakeRuntime();
  let parsed: ParsedLine | null = null;
  const program = buildProgram(rt, DEV, async (seen) => {
    parsed = seen;
  });
  try {
    await program.parseAsync(argv.slice(1), { from: 'user' });
  } catch {
    return null;
  }
  return parsed;
}
