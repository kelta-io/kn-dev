/**
 * The program: the command definitions on commander, one renderer, the error contract (spec p5/19
 * R12, C20) and the passive update check (C27).
 */
import { Command, CommanderError } from 'commander';

import type { BuildInfo } from './build.ts';
import {
  type CommandDefinition,
  type Context,
  commandName,
  GLOBAL_OPTIONS,
  type OutputMode,
  type Result,
  render,
} from './command.ts';
import { api } from './commands/api.ts';
import { approve } from './commands/approve.ts';
import { AUDIT_COMMANDS } from './commands/audit.ts';
import { login, logout, status, switchCommand } from './commands/auth.ts';
import { config } from './commands/config/index.ts';
import { docs } from './commands/docs.ts';
import { FLOW_RUN_COMMANDS } from './commands/flowRuns/index.ts';
import { manifest } from './commands/manifest.ts';
import { mcpInstall } from './commands/mcp/install.ts';
import { mcpServe } from './commands/mcp/serve.ts';
import { list, remove, rename, show, use } from './commands/profile.ts';
import { QUOTA_COMMANDS } from './commands/quotas.ts';
import { records } from './commands/records/index.ts';
import { REPORT_COMMANDS } from './commands/reports/index.ts';
import { SANDBOX_COMMANDS } from './commands/sandbox.ts';
import { sdkTypes } from './commands/sdk.ts';
import { TENANT_COMMANDS } from './commands/tenants.ts';
import { TOKEN_COMMANDS } from './commands/tokens.ts';
import { update } from './commands/update.ts';
import { USER_COMMANDS } from './commands/users/index.ts';
import { version } from './commands/version.ts';
import { readBaseUrl } from './config/baseUrl.ts';
import { select } from './config/resolve.ts';
import { loadConfig } from './config/store.ts';
import { CliError, describeFailure, EXIT, type ExitCode, renderFailure } from './errors.ts';
import { verbose } from './http/verbose.ts';
import type { Runtime } from './runtime.ts';
import { passiveCheck } from './update/passive.ts';

export const COMMANDS: readonly CommandDefinition[] = [
  login,
  logout,
  status,
  switchCommand,
  list,
  show,
  use,
  rename,
  remove,
  api,
  config,
  approve,
  records,
  ...FLOW_RUN_COMMANDS,
  ...REPORT_COMMANDS,
  ...USER_COMMANDS,
  ...TOKEN_COMMANDS,
  ...QUOTA_COMMANDS,
  ...TENANT_COMMANDS,
  ...AUDIT_COMMANDS,
  ...SANDBOX_COMMANDS,
  manifest,
  docs,
  mcpServe,
  mcpInstall,
  sdkTypes,
  version,
  update,
];

/** The commands after which the passive update check does not run (spec p5/19 C27, p5/22 C1). */
const NO_PASSIVE_CHECK = new Set(['kelta update', 'kelta version', 'kelta manifest', 'kelta docs', 'kelta mcp serve']);

export const GROUPS: Record<string, string> = {
  auth: 'Sign in and out, and show the session',
  profile: 'Manage profiles (one tenant each)',
  'flow-runs': 'Start, read, cancel and retry flow runs',
  reports: 'List, run, export and check reports',
  users: 'Invitations, password resets, claim links and sign-in history (list and edit users with kelta records)',
  tokens: "Personal access tokens: your own, or with --user a user's",
  quotas: "The tenant's quotas; a platform admin sets them per tenant",
  tenants: 'Tenants (platform admin)',
  audit: 'The audit logs: events, configuration changes, the platform',
  sandbox: "Sandboxes: child tenants holding a copy of the tenant's configuration",
  mcp: "Connect an MCP client to the tenant's kn-mcp",
  sdk: 'Generate TypeScript types for the tenant',
};

export interface ParsedLine {
  definition: CommandDefinition;
  args: string[];
  options: Record<string, unknown>;
  globals: { profile?: string; output?: string; verbose?: boolean };
}

/**
 * The commander program: one command per definition. `onAction` receives each parsed line;
 * `runCli` runs the definition there, and `manifest.test.ts` only records it (C2's dry mode).
 */
export function buildProgram(
  rt: Pick<Runtime, 'io'>,
  build: BuildInfo,
  onAction: (line: ParsedLine) => Promise<void>,
): Command {
  const program = new Command('kelta')
    .description('Kelta Next from the terminal')
    .option(GLOBAL_OPTIONS[0].flags, GLOBAL_OPTIONS[0].description)
    .option(GLOBAL_OPTIONS[1].flags, GLOBAL_OPTIONS[1].description)
    .option(GLOBAL_OPTIONS[2].flags, GLOBAL_OPTIONS[2].description)
    .version(build.version, GLOBAL_OPTIONS[3].flags, GLOBAL_OPTIONS[3].description)
    .exitOverride()
    .configureOutput({
      writeOut: (text) => rt.io.out(text),
      writeErr: (text) => rt.io.err(text),
      outputError: () => {},
    })
    .showSuggestionAfterError(false);

  const groups = new Map<string, Command>();
  for (const definition of COMMANDS) {
    let parent = program;
    if (definition.group !== null) {
      let group = groups.get(definition.group);
      if (group === undefined) {
        group = program
          .command(definition.group)
          .description(GROUPS[definition.group] ?? '')
          .exitOverride();
        groups.set(definition.group, group);
      }
      parent = group;
    }
    const command = parent.command(definition.name).description(definition.summary).exitOverride();
    if (definition.passthrough === true) {
      command.argument('[args...]', 'passed to the command as given').allowUnknownOption().helpOption(false);
    }
    for (const arg of definition.passthrough === true ? [] : definition.arguments)
      command.argument(arg.required ? `<${arg.name}>` : `[${arg.name}]`, arg.description);
    for (const option of definition.options) {
      if (option.repeat === true) command.option(option.flags, option.description, collect);
      else command.option(option.flags, option.description);
    }
    command.action(async (...values: unknown[]) => {
      const self = values[values.length - 1] as Command;
      const globals = self.optsWithGlobals() as { profile?: string; output?: string; verbose?: boolean };
      const args = (self.processedArgs as unknown[]).flat().filter((v): v is string => typeof v === 'string');
      await onAction({ definition, args, options: self.opts(), globals });
    });
  }
  return program;
}

/** The `--output` the arguments ask for, read before parsing so a parse failure renders right. */
export function requestedOutput(argv: readonly string[]): string | undefined {
  for (let i = 0; i < argv.length; i += 1) {
    const arg = argv[i] as string;
    if (arg === '--') break;
    if (arg === '--output') return argv[i + 1];
    if (arg.startsWith('--output=')) return arg.slice('--output='.length);
  }
  return undefined;
}

function collect(value: string, previous: string[] | undefined): string[] {
  return [...(previous ?? []), value];
}

/** Runs one command line; resolves to its exit code. */
export async function runCli(argv: readonly string[], rt: Runtime, build: BuildInfo): Promise<ExitCode> {
  const requested = requestedOutput(argv);
  const explicitText = requested === 'text';
  const jsonErrors = requested === 'json' || (!explicitText && !rt.io.stderrIsTTY);
  const fail = (error: unknown): ExitCode => {
    const { errors, exitCode } = describeFailure(error);
    rt.io.err(renderFailure(errors, jsonErrors));
    return exitCode;
  };

  let outcome: { definition: CommandDefinition; context: Context; result: Result } | null = null;
  const program = buildProgram(rt, build, async ({ definition, args, options, globals }) => {
    if (globals.output !== undefined && globals.output !== 'text' && globals.output !== 'json') {
      throw new CliError('INVALID_ARGUMENTS', '--output is text or json');
    }
    const context: Context = {
      rt,
      build,
      output: (globals.output ?? 'text') as OutputMode,
      outputExplicit: globals.output !== undefined,
      verbose: verbose(rt, globals.verbose === true),
      profile: globals.profile,
      commands: COMMANDS,
    };
    const result = await definition.run(context, args, options);
    outcome = { definition, context, result };
  });

  try {
    await program.parseAsync([...argv], { from: 'user' });
  } catch (error) {
    if (error instanceof CommanderError) {
      if (
        error.code === 'commander.version' ||
        error.code === 'commander.helpDisplayed' ||
        error.code === 'commander.help'
      ) {
        return EXIT.ok;
      }
      return fail(new CliError('INVALID_ARGUMENTS', error.message.replace(/^error: /, '')));
    }
    return fail(error);
  }
  if (outcome === null) return EXIT.ok;
  const { definition, context, result } = outcome as {
    definition: CommandDefinition;
    context: Context;
    result: Result;
  };
  render(context, result);
  if (!NO_PASSIVE_CHECK.has(commandName(definition))) await passive(rt, build, context.profile);
  return result.exitCode ?? EXIT.ok;
}

async function passive(rt: Runtime, build: BuildInfo, profile: string | undefined): Promise<void> {
  if (!rt.io.stderrIsTTY) return;
  try {
    const config = loadConfig(rt);
    const selection = select(rt.env, config, profile);
    if (selection.kind !== 'profile') return;
    const raw = config.profiles[selection.name]?.baseUrl;
    if (raw === undefined) return;
    await passiveCheck(rt, { origin: readBaseUrl(raw).origin, build, updateCheck: config.updateCheck });
  } catch {
    // never fails a command
  }
}
