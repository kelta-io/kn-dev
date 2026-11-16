// Removes the previous build's output before `pnpm run build` (dist/ and the checks' graph).
import { rmSync } from 'node:fs';

for (const dir of ['dist', '.kn-build']) {
  rmSync(dir, { recursive: true, force: true });
}
