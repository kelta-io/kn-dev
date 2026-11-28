// `packModule` (kn-dev spec p4/08 C22; the bin `kn-module-pack`): a publishable module directory
// from a source directory holding `kn-module.src.json` (the manifest without digests) and
// `package/`. The output holds
//
// - `kn-package.json`: spec p4/01 C21's package document, every file below `package/` as
//   `{path, content}` sorted by path (byte order), serialized as RFC 8785 canonical JSON with no
//   final newline;
// - `kn-module.json`: the source manifest with `package` `{path: "kn-package.json", sha256}`
//   filled, two-space JSON and a final newline.
//
// A module's UI is catalog views (kn-dev spec p4/16 C2 (f)): a source with a `ui/` directory or a
// manifest `ui` member is refused with `UI_CODE_RETIRED`, the words core answers at its doors.
//
// Its output equals kn-protocol's builder (`scripts/module-packages.mjs`) byte for byte on
// kn-protocol's modules (`test/pack.test.ts`). Any static host serves the result (spec p4/01 C14).
import { createHash } from 'node:crypto';
import { existsSync, lstatSync, mkdirSync, readdirSync, readFileSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';

export const SOURCE_MANIFEST = 'kn-module.src.json';
export const MANIFEST = 'kn-module.json';
export const DOCUMENT = 'kn-package.json';

/** Why a source with UI code is refused (kn-dev spec p4/16 C1): core's `uiCodeRetired` detail. */
export const UI_CODE_RETIRED =
  "A module's UI is catalog views: ship ui-views, ui-routes, ui-slot-assignments and ui-messages in its package, with no UI code.";

/** RFC 8785 (JCS) for JSON values: member names sorted by UTF-16 code units, ES number form. */
export function jcs(value: unknown): string {
  if (Array.isArray(value)) {
    return `[${value.map(jcs).join(',')}]`;
  }
  if (value !== null && typeof value === 'object') {
    const record = value as Readonly<Record<string, unknown>>;
    return `{${Object.keys(record)
      .filter((key) => record[key] !== undefined)
      .sort()
      .map((key) => `${JSON.stringify(key)}:${jcs(record[key])}`)
      .join(',')}}`;
  }
  if (typeof value === 'number' && !Number.isFinite(value)) {
    throw new Error(`jcs: ${value} is not a JSON number`);
  }
  if (value === undefined || typeof value === 'function' || typeof value === 'symbol' || typeof value === 'bigint') {
    throw new Error(`jcs: a ${typeof value} is not JSON`);
  }
  return JSON.stringify(value);
}

export const sha256 = (bytes: string | Uint8Array): string => createHash('sha256').update(bytes).digest('hex');

const byteOrder = (a: string, b: string): number => Buffer.compare(Buffer.from(a, 'utf8'), Buffer.from(b, 'utf8'));

const UTF8 = new TextDecoder('utf-8', { fatal: true });

/** Every regular file below `dir`, relative with `/`; a symbolic link or other entry is refused. */
function filesBelow(dir: string, prefix = '', out: string[] = []): string[] {
  for (const name of readdirSync(dir)) {
    const path = join(dir, name);
    const stat = lstatSync(path);
    if (stat.isDirectory()) {
      filesBelow(path, `${prefix}${name}/`, out);
    } else if (stat.isFile()) {
      out.push(`${prefix}${name}`);
    } else {
      throw new Error(`packModule: ${prefix}${name} is not a regular file`);
    }
  }
  return out;
}

/** The package document of `packageDir`, as canonical text. */
export function packageDocument(packageDir: string): string {
  const files = filesBelow(packageDir)
    .sort(byteOrder)
    .map((path) => {
      let content: string;
      try {
        content = UTF8.decode(readFileSync(join(packageDir, path)));
      } catch {
        throw new Error(`packModule: package/${path} is not UTF-8 text`);
      }
      return { path, content };
    });
  if (files.length === 0) {
    throw new Error('packModule: package/ holds no file');
  }
  return jcs({ formatVersion: 1, files });
}

type Manifest = Readonly<Record<string, unknown>>;

export interface PackedModule {
  /** `kn-module.json`'s text. */
  readonly manifest: string;
  /** `kn-package.json`'s text. */
  readonly document: string;
}

/** The two files `packModule` writes for the source directory `source`, without writing them. */
export function packedModule(source: string): PackedModule {
  const manifestFile = join(source, SOURCE_MANIFEST);
  if (!existsSync(manifestFile)) {
    throw new Error(`packModule: no ${SOURCE_MANIFEST} in ${source}`);
  }
  const parsed: unknown = JSON.parse(readFileSync(manifestFile, 'utf8'));
  if (parsed === null || typeof parsed !== 'object' || Array.isArray(parsed)) {
    throw new Error(`packModule: ${SOURCE_MANIFEST} is not an object`);
  }
  const current = parsed as Manifest;
  if (Object.hasOwn(current, 'ui') || existsSync(join(source, 'ui'))) {
    throw new Error(`packModule: ${UI_CODE_RETIRED}`);
  }
  const document = packageDocument(join(source, 'package'));
  const manifest: Manifest = { ...current, package: { path: DOCUMENT, sha256: sha256(document) } };
  return { manifest: `${JSON.stringify(manifest, null, 2)}\n`, document };
}

/**
 * Writes the publishable module directory `out` (`kn-module.json`, `kn-package.json`) from
 * the source directory `source`. `out` must not exist or be empty.
 */
export function packModule(source: string, out: string): PackedModule {
  const packed = packedModule(source);
  if (existsSync(out) && readdirSync(out).length > 0) {
    throw new Error(`packModule: ${out} is not empty`);
  }
  mkdirSync(out, { recursive: true });
  writeFileSync(join(out, DOCUMENT), packed.document);
  writeFileSync(join(out, MANIFEST), packed.manifest);
  return packed;
}
