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
  /** Calls `handler` on the next interrupt (`SIGINT`) instead of ending the process; returns the undo. */
  onInterrupt(handler: () => void): () => void;
}

export interface Io {
  out(text: string): void;
  err(text: string): void;
  readonly stdinIsTTY: boolean;
  readonly stdoutIsTTY: boolean;
  readonly stderrIsTTY: boolean;
  /** All of standard input. */
  readStdin(): Promise<string>;
  /** One line from standard input; on a terminal, without echo. */
  readSecretLine(prompt: string): Promise<string>;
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
  sleep(ms: number): Promise<void>;
  random(bytes: number): Uint8Array;
}
