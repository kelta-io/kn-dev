/**
 * The ports every command reaches the machine through, so the logic runs on Node under Vitest
 * with fakes (src/testing/) and on Bun in the binary (src/platform/).
 */

/** The OS keychain (spec p5/19 C13): service `kelta-cli`, account the profile id. */
export interface Keychain {
  /** The stored value, or null. Throws `KeychainUnavailable` when no keychain answers. */
  get(account: string): Promise<string | null>;
  set(account: string, value: string): Promise<void>;
  /** `true` when an item was deleted. */
  delete(account: string): Promise<boolean>;
}

/** No keychain service, no session bus or no library: the only answer that selects the file. */
export class KeychainUnavailable extends Error {
  override readonly name = 'KeychainUnavailable';
}

/** How a child run without a shell ended (`kelta mcp install`'s client command, kn-dev spec p5/22 C12). */
export type ChildOutcome =
  | { kind: 'exited'; code: number; stderr: string }
  | { kind: 'not-found' }
  | { kind: 'timeout' };

export interface ProcessPort {
  /** Starts `command` with `args`, no shell, detached, ignoring its output. */
  spawnDetached(command: string, args: readonly string[], env: Readonly<Record<string, string>>): void;
  hostname(): string;
  pid: number;
  /** The process's start time, epoch ms (a lock's owner is pid and start time). */
  startedAt: number;
  /** `true` when a process with this pid exists on this host. */
  pidAlive(pid: number): boolean;
  uid(): number;
  /** The running binary. */
  execPath: string;
  platform: string;
  arch: string;
  homedir(): string;
  /** The working directory (a project-scope client file, kn-dev spec p5/22 C12). */
  cwd(): string;
  /** Calls `handler` on the next interrupt (`SIGINT`) instead of ending the process; returns the undo. */
  onInterrupt(handler: () => void): () => void;
  /** Calls `handler` on the next `SIGINT` or `SIGTERM` (`kelta mcp serve`); returns the undo. */
  onStop(handler: () => void): () => void;
  /**
   * Runs `command` with `args`, no shell, with exactly `env`, stdin closed, and waits for it at
   * most `timeoutMs` (then kills it). Its stdout is discarded; its stderr is returned, bounded.
   */
  run(
    command: string,
    args: readonly string[],
    options: { env: Readonly<Record<string, string>>; timeoutMs: number },
  ): Promise<ChildOutcome>;
}

export interface Io {
  out(text: string): void;
  err(text: string): void;
  readonly stdinIsTTY: boolean;
  readonly stdoutIsTTY: boolean;
  readonly stderrIsTTY: boolean;
  /** All of standard input. */
  readStdin(): Promise<string>;
  /** Standard input as it arrives, until it ends (`kelta mcp serve`). */
  stdinChunks(): AsyncIterable<Uint8Array>;
  /** One line from standard input; on a terminal, without echo. */
  readSecretLine(prompt: string): Promise<string>;
  /** One line typed on the terminal, echoed, after `prompt` on stderr (`kelta approve <plan-id>`). */
  readLine(prompt: string): Promise<string>;
  /** A yes/no question on the terminal (stdin and stderr are terminals). */
  confirm(question: string): Promise<boolean>;
}

export interface Runtime {
  env: Readonly<Record<string, string | undefined>>;
  io: Io;
  fetch: typeof fetch;
  keychain: Keychain;
  process: ProcessPort;
  now(): number;
  /** The machine's time zone, an IANA name; null when it has none. */
  timeZone(): string | null;
  sleep(ms: number): Promise<void>;
  random(bytes: number): Uint8Array;
}
