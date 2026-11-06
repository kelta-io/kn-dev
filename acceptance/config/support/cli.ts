/** The candidate `kn` binary, run without a shell and with no service environment. */
import { execFile } from 'node:child_process';

export interface Run {
  readonly code: number;
  readonly stdout: string;
  readonly stderr: string;
}

export function kn(args: readonly string[], token: string | null, cwd?: string): Promise<Run> {
  const executable = process.env.KN_CONFIG_BIN;
  if (executable === undefined || executable === '') throw new Error('KN_CONFIG_BIN is required (see ../README.md)');
  const env: NodeJS.ProcessEnv = { PATH: process.env.PATH, TMPDIR: process.env.TMPDIR, LANG: 'C.UTF-8' };
  if (token !== null) env.KN_API_TOKEN = token;
  return new Promise((resolve) => {
    execFile(executable, [...args], { timeout: 120_000, maxBuffer: 8 * 1024 * 1024, env, cwd }, (error, stdout, stderr) => {
      const code = error === null ? 0 : typeof error.code === 'number' ? error.code : 1;
      resolve({ code, stdout, stderr });
    });
  });
}
