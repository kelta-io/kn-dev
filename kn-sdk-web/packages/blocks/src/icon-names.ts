/**
 * The icon set's valid names (kn-dev spec p8/14 R3): every Lucide name and alias of kn-protocol
 * `ui/icons/icon-set.json` and each listed `flag:<code>`, from the generated `icon-names.json`
 * (a symlink). The view check and the icon picker read it; the end-user entry never does, so its
 * 46 kB stay in the setup and view-runtime chunks (kn-shell's budget B5).
 */
import data from './icon-names.json' with { type: 'json' };

const NAMES: ReadonlySet<string> = new Set(data.names);

/** R3: a name of the set, an alias or a listed `flag:<code>`; at most 50 characters. */
export function isIconName(value: string): boolean {
  return value.length <= 50 && NAMES.has(value);
}
