/**
 * The view app's icon sheet, encoded at build time (kn-dev spec p8/14 R9): every icon of the set as
 * its Lucide path data (`lucide-static`'s `icon-nodes.json`, the version `icon-set.json` names) and
 * every alias, as JSON, deflated (raw) and base64-encoded. The document carries it as the data
 * element `#kn-icon-sheet`, as it carries the UI core's WASM. Node only: `scripts/build.ts` and the
 * tests import it. fflate's DEFLATE, not `node:zlib`'s, whose bytes depend on the host.
 */
import { readFileSync } from 'node:fs';
import { createRequire } from 'node:module';
import { dirname, join } from 'node:path';
import { deflateSync } from 'fflate';
import type { SheetData } from './icon-sheet.ts';

const here = dirname(import.meta.filename);
const ICON_SET = join(here, '../../../../kn-protocol/ui/icons/icon-set.json');

interface IconSet {
  readonly lucide: string;
  readonly icons: readonly { readonly name: string }[];
  readonly aliases: Readonly<Record<string, string>>;
}

/** The sheet's data: the set's icons from the pinned lucide-static, and its aliases. */
export function sheetData(): SheetData {
  const set = JSON.parse(readFileSync(ICON_SET, 'utf8')) as IconSet;
  const lucide = dirname(createRequire(import.meta.url).resolve('lucide-static/package.json'));
  const version = (JSON.parse(readFileSync(join(lucide, 'package.json'), 'utf8')) as { version: string }).version;
  if (version !== set.lucide) throw new Error(`lucide-static ${version} is not the icon set's ${set.lucide}`);
  const nodes = JSON.parse(readFileSync(join(lucide, 'icon-nodes.json'), 'utf8')) as SheetData['icons'];
  const icons: Record<string, SheetData['icons'][string]> = {};
  for (const { name } of set.icons) {
    const drawing = nodes[name];
    if (drawing === undefined) throw new Error(`lucide-static has no ${name}`);
    icons[name] = drawing;
  }
  return { icons, aliases: { ...set.aliases } };
}

/** The base64 text of `#kn-icon-sheet`. */
export function encodeSheet(data: SheetData = sheetData()): string {
  const json = Buffer.from(JSON.stringify(data));
  return Buffer.from(deflateSync(json, { level: 9 })).toString('base64');
}
