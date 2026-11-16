// Writes a .gz next to every compressible file under the given directory when it is smaller
// (nginx `gzip_static on`, spec p1/11 → Serving). No .br: the stock nginx-unprivileged image
// loads no Brotli module.
import { readdirSync, readFileSync, statSync, writeFileSync } from 'node:fs';
import { extname, join } from 'node:path';
import { constants, gzipSync } from 'node:zlib';

const COMPRESSIBLE = new Set(['.js', '.css', '.html', '.svg', '.json', '.txt']);
const root = process.argv[2];
if (root === undefined) {
  console.error('usage: node scripts/compress.mjs <dir>');
  process.exit(2);
}

let written = 0;
function walk(dir) {
  for (const name of readdirSync(dir)) {
    const path = join(dir, name);
    if (statSync(path).isDirectory()) {
      walk(path);
    } else if (COMPRESSIBLE.has(extname(name))) {
      const raw = readFileSync(path);
      const gz = gzipSync(raw, { level: constants.Z_BEST_COMPRESSION });
      if (gz.length < raw.length) {
        writeFileSync(`${path}.gz`, gz);
        written += 1;
      }
    }
  }
}
walk(root);
console.log(`compress: ${written} .gz file(s) under ${root}`);
