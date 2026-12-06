#!/usr/bin/env python3
"""Generate kn-apple's Lucide asset catalog (kn-dev spec p8/14 R8).

`Sources/KeltaKit/Resources/LucideIcons.xcassets` holds one template image set per name and alias of
`kn-protocol/ui/icons/icon-set.json`, drawn from the same pinned `lucide-static` that generated the
set (install it with `pnpm install` at the repo root). An alias's image set is its target's drawing,
so `IconView` resolves any name with one asset lookup. Each SVG keeps lucide-static's license line,
which names the version; `scripts/apple_hygiene.py` checks the names and that version against the set.

    python3 kn-apple/scripts/lucide-assets.py          write the catalog
    python3 kn-apple/scripts/lucide-assets.py --check  fail when the catalog is stale
"""
from __future__ import annotations

import json
from pathlib import Path
import shutil
import sys
import tempfile
from typing import Dict

ROOT = Path(__file__).resolve().parents[2]
ICON_SET = ROOT / 'kn-protocol/ui/icons/icon-set.json'
LUCIDE = ROOT / 'kn-protocol/node_modules/lucide-static'
CATALOG = ROOT / 'kn-apple/Sources/KeltaKit/Resources/LucideIcons.xcassets'

CATALOG_CONTENTS = {'info': {'author': 'xcode', 'version': 1}}


def image_set_contents(name: str) -> Dict[str, object]:
    return {
        'images': [{'filename': f'{name}.svg', 'idiom': 'universal'}],
        'info': {'author': 'xcode', 'version': 1},
        # Template rendering takes the text's (or the tone's) color; vector data stays for any size.
        'properties': {'preserves-vector-representation': True, 'template-rendering-intent': 'template'},
    }


def svg(lucide: Path, name: str, version: str) -> str:
    text = (lucide / 'icons' / f'{name}.svg').read_text()
    if f'lucide-static v{version}' not in text.splitlines()[0]:
        raise SystemExit(f'lucide-assets: {name}.svg is not lucide-static v{version}; run pnpm install')
    # CoreSVG has no `currentColor`; template rendering recolors the black stroke.
    return text.replace('stroke="currentColor"', 'stroke="#000000"')


def dump(value: object) -> str:
    return json.dumps(value, indent=2, sort_keys=True) + '\n'


def write(out: Path, icon_set: dict, lucide: Path) -> None:
    version = icon_set['lucide']
    out.mkdir(parents=True)
    (out / 'Contents.json').write_text(dump(CATALOG_CONTENTS))
    drawings = {icon['name']: icon['name'] for icon in icon_set['icons']}
    drawings.update(icon_set['aliases'])
    for name, target in sorted(drawings.items()):
        image_set = out / f'{name}.imageset'
        image_set.mkdir()
        (image_set / 'Contents.json').write_text(dump(image_set_contents(name)))
        (image_set / f'{name}.svg').write_text(svg(lucide, target, version))


def same_tree(a: Path, b: Path) -> bool:
    files_a = sorted(p.relative_to(a) for p in a.rglob('*') if p.is_file())
    files_b = sorted(p.relative_to(b) for p in b.rglob('*') if p.is_file())
    return files_a == files_b and all((a / rel).read_bytes() == (b / rel).read_bytes() for rel in files_a)


def main(argv: list[str]) -> int:
    icon_set = json.loads(ICON_SET.read_text())
    if '--check' in argv:
        with tempfile.TemporaryDirectory() as tmp:
            fresh = Path(tmp) / 'LucideIcons.xcassets'
            write(fresh, icon_set, LUCIDE)
            if not CATALOG.exists() or not same_tree(fresh, CATALOG):
                print('lucide-assets: LucideIcons.xcassets is stale; run python3 kn-apple/scripts/lucide-assets.py', file=sys.stderr)
                return 1
        print('lucide-assets: the catalog matches the icon set')
        return 0
    if CATALOG.exists():
        shutil.rmtree(CATALOG)
    write(CATALOG, icon_set, LUCIDE)
    print(f'lucide-assets: wrote {len(icon_set["icons"]) + len(icon_set["aliases"])} image sets')
    return 0


if __name__ == '__main__':
    sys.exit(main(sys.argv[1:]))
