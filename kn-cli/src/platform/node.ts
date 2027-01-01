/**
 * The machine as Node's APIs show it (Bun implements them too). The keychain is Bun's
 * (`platform/bun.ts`); `main.ts` joins the two.
 */
import { spawn } from 'node:child_process';
import { randomBytes } from 'node:crypto';
import { homedir, hostname } from 'node:os';

import type { ChildOutcome, Io, Keychain, ProcessPort, Runtime } from '../runtime.ts';

function processPort(): ProcessPort {
  return {
    spawnDetached(command, args, env) {
      const child = spawn(command, [...args], { env: { ...env }, shell: false, detached: true, stdio: 'ignore' });
      child.on('error', () => {});
      child.unref();
    },
    hostname: () => hostname(),
    pid: process.pid,
    startedAt: Math.round(Date.now() - process.uptime() * 1000),
    pidAlive(pid) {
      try {
        process.kill(pid, 0);
        return true;
      } catch (error) {
        return (error as NodeJS.ErrnoException).code === 'EPERM';
      }
    },
    uid: () => (typeof process.getuid === 'function' ? process.getuid() : -1),
    execPath: process.execPath,
    platform: process.platform,
    arch: process.arch,
    homedir: () => homedir(),
    cwd: () => process.cwd(),
    onInterrupt(handler) {
      process.once('SIGINT', handler);
      return () => {
        process.off('SIGINT', handler);
      };
    },
    onStop(handler) {
      process.once('SIGINT', handler);
      process.once('SIGTERM', handler);
      return () => {
        process.off('SIGINT', handler);
        process.off('SIGTERM', handler);
      };
    },
    run(command, args, options) {
      return new Promise<ChildOutcome>((resolve) => {
        const child = spawn(command, [...args], {
          env: { ...options.env },
          shell: false,
          stdio: ['ignore', 'ignore', 'pipe'],
        });
        let stderr = '';
        let settled = false;
        const settle = (outcome: ChildOutcome): void => {
          if (settled) return;
          settled = true;
          clearTimeout(timer);
          resolve(outcome);
        };
        const timer = setTimeout(() => {
          child.kill('SIGKILL');
          settle({ kind: 'timeout' });
        }, options.timeoutMs);
        child.stderr?.on('data', (chunk: Buffer) => {
          if (stderr.length < 8192) stderr += chunk.toString('utf-8');
        });
        child.on('error', (error: NodeJS.ErrnoException) => {
          settle(
            error.code === 'ENOENT' ? { kind: 'not-found' } : { kind: 'exited', code: 127, stderr: error.message },
          );
        });
        child.on('close', (code) => settle({ kind: 'exited', code: code ?? 1, stderr: stderr.slice(0, 8192) }));
      });
    },
  };
}

async function readAll(): Promise<string> {
  const chunks: Buffer[] = [];
  for await (const chunk of process.stdin) chunks.push(Buffer.from(chunk as Uint8Array));
  return Buffer.concat(chunks).toString('utf-8');
}

/** Reads one line from a terminal in raw mode, echoing nothing. */
function readHiddenLine(): Promise<string> {
  return new Promise((resolve, reject) => {
    const stdin = process.stdin;
    let line = '';
    stdin.setRawMode(true);
    stdin.resume();
    const done = (value: string | Error): void => {
      stdin.setRawMode(false);
      stdin.pause();
      stdin.off('data', onData);
      if (value instanceof Error) reject(value);
      else resolve(value);
    };
    const onData = (chunk: Buffer): void => {
      for (const char of chunk.toString('utf-8')) {
        if (char === '\r' || char === '\n') {
          done(line);
          return;
        }
        if (char === '\u0003') {
          done(new Error('interrupted'));
          return;
        }
        if (char === '\u007f' || char === '\b') line = line.slice(0, -1);
        else line += char;
      }
    };
    stdin.on('data', onData);
  });
}

function io(): Io {
  return {
    out: (text) => process.stdout.write(text),
    err: (text) => process.stderr.write(text),
    stdinIsTTY: process.stdin.isTTY === true,
    stdoutIsTTY: process.stdout.isTTY === true,
    stderrIsTTY: process.stderr.isTTY === true,
    readStdin: readAll,
    async *stdinChunks() {
      for await (const chunk of process.stdin) yield new Uint8Array(chunk as Uint8Array);
    },
    async readSecretLine(prompt) {
      if (process.stdin.isTTY === true) {
        process.stderr.write(prompt);
        const line = await readHiddenLine();
        process.stderr.write('\n');
        return line;
      }
      const text = await readAll();
      return text.split(/\r?\n/)[0] ?? '';
    },
    async readLine(prompt) {
      process.stderr.write(prompt);
      const answer = await new Promise<string>((resolve) => {
        process.stdin.resume();
        process.stdin.once('data', (chunk: Buffer) => {
          process.stdin.pause();
          resolve(chunk.toString('utf-8'));
        });
      });
      return answer.split(/\r?\n/)[0] ?? '';
    },
    async confirm(question) {
      process.stderr.write(`${question} [y/N] `);
      const answer = await new Promise<string>((resolve) => {
        process.stdin.resume();
        process.stdin.once('data', (chunk: Buffer) => {
          process.stdin.pause();
          resolve(chunk.toString('utf-8'));
        });
      });
      return /^y(es)?$/i.test(answer.trim());
    },
  };
}

export function nodeRuntime(keychain: Keychain): Runtime {
  return {
    env: process.env,
    io: io(),
    fetch: globalThis.fetch.bind(globalThis),
    keychain,
    process: processPort(),
    now: () => Date.now(),
    timeZone: () => Intl.DateTimeFormat().resolvedOptions().timeZone || null,
    sleep: (ms) => new Promise((resolve) => setTimeout(resolve, ms)),
    random: (bytes) => new Uint8Array(randomBytes(bytes)),
  };
}
