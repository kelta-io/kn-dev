/**
 * The view app's icon sheet in the browser (kn-dev spec p8/14 R9). The whole set is in the document
 * (`#kn-icon-sheet`, deflated path data, see `icon-sheet-encode.ts`); `installIconSheet` inflates it
 * once and builds one hidden `<svg>` of `<symbol id="kn-icon-<name>">` elements with DOM calls: only
 * Lucide's drawing elements and geometry attributes are copied, so nothing in it can run. An alias is
 * a symbol that `<use>`s its target. Nothing is fetched (the host's sandbox allows no request).
 */

/** One drawing element: its tag and its attributes. */
export type SheetNode = readonly [string, Readonly<Record<string, string | number>>];

export interface SheetData {
  readonly icons: Readonly<Record<string, readonly SheetNode[]>>;
  readonly aliases: Readonly<Record<string, string>>;
}

const SVG = 'http://www.w3.org/2000/svg';
const TAGS = new Set(['path', 'circle', 'rect', 'line', 'ellipse', 'polyline', 'polygon']);
const ATTRIBUTES = new Set([
  'd',
  'cx',
  'cy',
  'r',
  'x',
  'y',
  'width',
  'height',
  'rx',
  'ry',
  'x1',
  'x2',
  'y1',
  'y2',
  'fill',
  'points',
]);
const NAME = /^[a-z0-9]+(?:-[a-z0-9]+)*$/;

/** The id of a name's symbol. */
export function symbolId(name: string): string {
  return `kn-icon-${name}`;
}

let names: ReadonlySet<string> | null = null;
const listeners = new Set<() => void>();

/** The names the sheet holds (icons and aliases); null until it is installed. */
export function sheetNames(): ReadonlySet<string> | null {
  return names;
}

export function subscribeSheet(listener: () => void): () => void {
  listeners.add(listener);
  return () => listeners.delete(listener);
}

async function inflate(base64: string): Promise<SheetData> {
  const text = atob(base64.replace(/\s+/g, ''));
  const bytes = new Uint8Array(text.length);
  for (let index = 0; index < text.length; index++) bytes[index] = text.charCodeAt(index);
  const body = new Response(bytes).body;
  if (body === null) throw new Error('the icon sheet is empty');
  return JSON.parse(await new Response(body.pipeThrough(new DecompressionStream('deflate-raw'))).text()) as SheetData;
}

/** Build the hidden sheet from its data (the copy is allow-listed: tags, attributes, names). */
export function mountSheet(doc: Document, data: SheetData): ReadonlySet<string> {
  const sheet = doc.createElementNS(SVG, 'svg');
  sheet.setAttribute('aria-hidden', 'true');
  sheet.setAttribute('width', '0');
  sheet.setAttribute('height', '0');
  sheet.setAttribute('class', 'absolute');
  sheet.setAttribute('data-kn-icon-sheet', '');
  const held = new Set<string>();
  for (const [name, drawing] of Object.entries(data.icons)) {
    if (!NAME.test(name)) continue;
    const symbol = doc.createElementNS(SVG, 'symbol');
    symbol.setAttribute('id', symbolId(name));
    symbol.setAttribute('viewBox', '0 0 24 24');
    for (const [tag, attributes] of drawing) {
      if (!TAGS.has(tag)) continue;
      const element = doc.createElementNS(SVG, tag);
      for (const [key, value] of Object.entries(attributes)) {
        if (ATTRIBUTES.has(key)) element.setAttribute(key, String(value));
      }
      symbol.append(element);
    }
    sheet.append(symbol);
    held.add(name);
  }
  for (const [alias, target] of Object.entries(data.aliases)) {
    if (!NAME.test(alias) || !held.has(target)) continue;
    const symbol = doc.createElementNS(SVG, 'symbol');
    symbol.setAttribute('id', symbolId(alias));
    symbol.setAttribute('viewBox', '0 0 24 24');
    const use = doc.createElementNS(SVG, 'use');
    use.setAttribute('href', `#${symbolId(target)}`);
    symbol.append(use);
    sheet.append(symbol);
    held.add(alias);
  }
  doc.body.prepend(sheet);
  return held;
}

/** Inflate `#kn-icon-sheet` once and mount it; every `Icon` then draws from it. */
export async function installIconSheet(base64: string, doc: Document = document): Promise<void> {
  if (names !== null || base64 === '') return;
  names = mountSheet(doc, await inflate(base64));
  for (const listener of listeners) listener();
}

/** Tests only: forget the installed sheet. */
export function resetIconSheet(): void {
  names = null;
}
