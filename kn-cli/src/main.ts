/**
 * The `kelta` binary's entry: Bun's keychain, Node's machine APIs, the program.
 */
import { buildInfo } from './build.ts';
import { runCli } from './cli.ts';
import { bunKeychain } from './platform/bun.ts';
import { nodeRuntime } from './platform/node.ts';

const code = await runCli(process.argv.slice(2), nodeRuntime(bunKeychain()), buildInfo(process));
process.exitCode = code;
// Nothing should keep the process alive; if a socket does, end anyway once output is flushed.
setTimeout(() => process.exit(code), 2000).unref();
