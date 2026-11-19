/**
 * The command shape slices 20–22 extend (spec p5/19 §3 → The repo): one module per command exports
 * its definition (group, name, summary, arguments, options, `dangerous`, `requiresSession`) and a
 * handler that returns data; one renderer prints `text` or `json`. Slice 22's manifest is generated
 * from the same definitions.
 */
import type { BuildInfo } from './build.ts';
import { CliError, type ExitCode } from './errors.ts';
import type { Verbose } from './http/verbose.ts';
import type { Runtime } from './runtime.ts';

export type OutputMode = 'text' | 'json';

export interface Context {
  rt: Runtime;
  build: BuildInfo;
  output: OutputMode;
  /** `--output` was given (an explicit `text` prints errors as text even off a terminal). */
  outputExplicit: boolean;
  verbose: Verbose;
  /** The global `--profile`. */
  profile: string | undefined;
  /** Every command of the program, in order (`kelta manifest`, kn-dev spec p5/22 C1). */
  commands: readonly CommandDefinition[];
}

export interface ArgumentDefinition {
  name: string;
  description: string;
  required: boolean;
}

export interface OptionDefinition {
  /** Commander flags, e.g. `--base-url <url>`. */
  flags: string;
  description: string;
  /** `true`: the option repeats and collects its values. */
  repeat?: boolean;
}

export interface Result {
  /** What `--output json` prints. */
  data: unknown;
  /** What `--output text` prints; null prints nothing. */
  text: string | null;
  exitCode?: ExitCode;
}

/**
 * A runnable example (kn-dev spec p5/22 C2): one line starting with `kelta `, values a reader
 * supplies written `<like-this>`. `manifest.test.ts` parses each with the real program.
 */
export interface Example {
  command: string;
  description: string;
}

/** One verb of a passthrough command (C3): its static arguments, options and examples. */
export interface VerbDefinition {
  /** `kelta config <type> list`. */
  command: string;
  verb: string;
  summary: string;
  arguments: readonly ArgumentDefinition[];
  options: readonly OptionDefinition[];
  examples: readonly Example[];
  /** Where the tenant-specific flags are listed (`kelta config <type> schema`), or null. */
  flagsFrom: string | null;
}

/** A handler printed its output itself (`api` prints the answer verbatim). */
export const PRINTED: Result = { data: undefined, text: null };

export interface CommandDefinition {
  /** `auth`, `profile`, or null for a top-level command. */
  group: string | null;
  name: string;
  summary: string;
  arguments: readonly ArgumentDefinition[];
  options: readonly OptionDefinition[];
  /** Asks before it acts, or needs `--yes` off a terminal (C19). */
  dangerous: boolean;
  /** Needs a session: `AUTH_REQUIRED` before any request when there is none (R11). */
  requiresSession: boolean;
  /**
   * Every argument after the command's name reaches `run` as given, options included (the global
   * ones excepted): `config`, whose verbs and flags come from the tenant (kn-dev spec p5/20 C11).
   */
  passthrough?: boolean;
  /** Required and non-empty (C2): the manifest prints them and a test parses each. */
  examples: readonly Example[];
  /** A passthrough command's verbs (C3). */
  verbs?: readonly VerbDefinition[];
  /**
   * Whether a parsed line would ask for consent (C19), without `--yes`; default `dangerous`. A
   * passthrough command sees its raw arguments in `args`. `manifest.test.ts` runs it on every
   * example, so an example that would ask carries `--yes`.
   */
  asks?(args: readonly string[], options: Readonly<Record<string, unknown>>): boolean;
  run(ctx: Context, args: readonly string[], options: Readonly<Record<string, unknown>>): Promise<Result>;
}

export function render(ctx: Context, result: Result): void {
  if (result === PRINTED) return;
  if (ctx.output === 'json') {
    if (result.data !== undefined) ctx.rt.io.out(`${JSON.stringify(result.data, null, 2)}\n`);
    return;
  }
  if (result.text !== null) ctx.rt.io.out(result.text.endsWith('\n') ? result.text : `${result.text}\n`);
}

/**
 * C19: a dangerous action asks on a terminal; `--yes` skips the question; with no terminal and no
 * `--yes` it is refused (`CONFIRMATION_REQUIRED`) before any request.
 */
export async function confirm(ctx: Context, yes: boolean, question: string): Promise<void> {
  if (yes) return;
  const { io } = ctx.rt;
  if (!io.stdinIsTTY || !io.stderrIsTTY) {
    throw new CliError('CONFIRMATION_REQUIRED', `${question} Pass --yes to confirm without a terminal`);
  }
  if (!(await io.confirm(question))) throw new CliError('CONFIRMATION_REQUIRED', 'not confirmed');
}

/** Whether a failure printed by the command itself is a JSON error document (spec p5/19 C20). */
export function describeOutput(ctx: Context): boolean {
  if (ctx.output === 'json') return true;
  return !ctx.outputExplicit && !ctx.rt.io.stderrIsTTY;
}

/** A string option's value, or undefined. */
export function stringOption(options: Readonly<Record<string, unknown>>, name: string): string | undefined {
  const value = options[name];
  return typeof value === 'string' ? value : undefined;
}

/** An integer option within bounds, or its default. */
export function intOption(
  options: Readonly<Record<string, unknown>>,
  name: string,
  flag: string,
  min: number,
  max: number,
  fallback: number,
): number {
  const raw = stringOption(options, name);
  if (raw === undefined) return fallback;
  const value = Number(raw);
  if (!/^\d+$/.test(raw) || value < min || value > max) {
    throw new CliError('INVALID_ARGUMENTS', `${flag} is a whole number from ${min} to ${max}`);
  }
  return value;
}

/** The program's global options, as the manifest lists them (C1). */
export const GLOBAL_OPTIONS = [
  { flags: '--profile <name>', description: 'the profile to use (default: KN_PROFILE, else the default profile)' },
  { flags: '--output <mode>', description: 'text or json' },
  { flags: '--verbose', description: 'print request lines and headers on stderr (no token, cookie or issuer body)' },
  { flags: '--version', description: 'print the version' },
] as const;

/** `kelta <group> <name>`. */
export function commandName(definition: CommandDefinition): string {
  return ['kelta', definition.group, definition.name].filter((part) => part !== null).join(' ');
}
