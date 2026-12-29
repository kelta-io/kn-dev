import { spawnSync } from 'node:child_process';
import { expect, it } from 'vitest';

it('runs the real Node24 formula facade and all 474 shipped-WASM vectors', () => {
  const result = spawnSync(process.execPath, ['--test', 'packages/formula/testing/engine.mjs'], {
    cwd: process.cwd(),
    encoding: 'utf8',
  });
  expect(result.status, `${result.stdout}\n${result.stderr}`).toBe(0);
});
