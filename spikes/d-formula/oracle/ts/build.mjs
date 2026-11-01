// Usage: KELTA_REF=/path/to/kelta-snapshot node build.mjs
import { build } from 'esbuild';
const ref = process.env.KELTA_REF;
if (!ref) throw new Error('set KELTA_REF to the Kelta snapshot root');
await build({
  entryPoints: [`${ref}/kelta-web/packages/formula/src/index.ts`],
  bundle: true,
  format: 'esm',
  platform: 'node',
  outfile: 'out/ref-formula.mjs',
  logLevel: 'info',
});
