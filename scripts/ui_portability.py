#!/usr/bin/env python3
"""The portability checks of the component catalog (kn-dev spec ops/ui-portability R14, R15).

Renderer coverage (R14): for each renderer, the keys the catalog's descriptors claim per placement
(`renderers` holds the renderer) equal the keys of that renderer's manifest
(`renderer-manifest.v1`), and the manifest of a renderer that at least one key claims holds every
action of `ui-menu-items.v1`'s closed `action` enum (a renderer that draws nothing yet, such as
`apple` before kn-ui-core, may implement fewer: spec p8/02 R16). A claimed renderer with no
manifest fails: a claim of `android` or `desktop` fails until that renderer ships, a claim of
`apple` is checked against `kn-apple/catalog/renderer-apple.json` (spec p8/02 R15), and a claim of
`watch` against `kn-apple/catalog/renderer-watch.json`, read only when it exists (spec p8/02 W5).
The watch draws no `ui-menus` (its home is the manifest's `watchViews`), so R14 (c) does not
apply to it.

Required renderers (spec p8/02 W1): the schema of the platform setting
`ui.portability.required-renderers` never admits `watch`, so no app view is refused for a key the
watch lacks.

Descriptor fields (R1–R3): a placed descriptor has `surface` and `renderers`, a code-only one
neither; `renderers` holds `web`; an `authoring` descriptor is drawn by `web` only; a setup-bundle
descriptor is `authoring`. (component.v1 states the same; this keeps the catalog honest before a
claim is counted, and kn-shell's catalog check S2 repeats it.)

Descriptor lint (R15): a `runtime` descriptor's `propsSchema` has no prop named `className`,
`style` or `html` at any depth: a runtime page's look comes from tokens, not CSS. Code-only
descriptors are not checked.

No web font (kn-dev spec ops/ui-ledger R8, Q1; ops/ui-portability R35): no source file of
kn-sdk-web or kn-shell holds `@font-face` or a web font host's URL, so the shell needs no
`font-src` and the native renderers draw the same platform faces.

    python3 scripts/ui_portability.py            # the checkout's catalog and manifests
    python3 scripts/ui_portability.py --catalog C --manifest web=M --menu-schema S

`scripts/test_ui_portability.py` gives each check a failing fixture.
"""
from __future__ import annotations

import argparse
import json
from pathlib import Path
import sys
from typing import Dict, Iterable, List, Optional

ROOT = Path(__file__).resolve().parents[1]
CATALOG = ROOT / 'kn-shell/catalog/components.json'
# Each renderer's manifest. A native renderer adds its generated manifest here when it ships.
MANIFESTS = {
    'web': ROOT / 'kn-shell/catalog/renderer-web.json',
    'apple': ROOT / 'kn-apple/catalog/renderer-apple.json',
    # Read only when present: the watch registry writes it (spec p8/02 W5).
    'watch': ROOT / 'kn-apple/catalog/renderer-watch.json',
}
# The manifests the checkout may not have yet: a claim of one then fails R14 (d).
OPTIONAL_MANIFESTS = frozenset({'watch'})
MENU_SCHEMA = ROOT / 'kn-protocol/schemas/ui/ui-menu-items.v1.schema.json'
SETTING_DEFINITIONS = ROOT / 'kn-core/metadata/system/platform/setting-definitions.json'
REQUIRED_RENDERERS = 'ui.portability.required-renderers'
# The watch companion's renderer: never a required renderer (spec p8/02 W1).
WATCH = 'watch'
# Renderers that draw no `ui-menus`, so R14 (c) does not apply: the watch's home is the
# manifest's `watchViews`, not a menu (spec p8/02 W5).
NO_MENUS = frozenset({WATCH})

# The source trees the web font guard reads (ui-ledger R8), and what it refuses there.
FONT_SOURCES = (ROOT / 'kn-sdk-web/packages', ROOT / 'kn-shell/src', ROOT / 'kn-shell/mfe', ROOT / 'kn-shell/index.html')
FONT_SUFFIXES = frozenset({'.css', '.ts', '.tsx', '.html', '.mjs', '.js'})
FONT_SKIP = ('node_modules', 'dist', 'built', 'wasm', 'coverage')
WEB_FONT_MARKERS = ('@font-face', 'fonts.googleapis.com', 'fonts.gstatic.com', 'use.typekit.net', 'fonts.bunny.net')

PLACEMENTS = ('record-action', 'route', 'slot', 'view')
FORBIDDEN_PROPS = ('className', 'html', 'style')


def menu_actions(schema: dict) -> List[str]:
    """The closed `action` enum of `ui-menu-items.v1`, wherever the schema spells it."""
    found: List[str] = []

    def walk(node: object) -> None:
        if isinstance(node, dict):
            action = node.get('properties', {}).get('action') if isinstance(node.get('properties'), dict) else None
            if isinstance(action, dict) and isinstance(action.get('enum'), list):
                found.extend(a for a in action['enum'] if isinstance(a, str))
            for value in node.values():
                walk(value)
        elif isinstance(node, list):
            for value in node:
                walk(value)

    walk(schema)
    return sorted(set(found))


def claims(records: Iterable[dict]) -> Dict[str, Dict[str, set]]:
    """renderer → placement → the keys whose descriptor claims that renderer there."""
    out: Dict[str, Dict[str, set]] = {}
    for entry in records:
        for renderer in entry.get('renderers') or []:
            for placement in entry.get('placements') or []:
                out.setdefault(renderer, {}).setdefault(placement, set()).add(entry['key'])
    return out


def coverage_problems(records: List[dict], manifests: Dict[str, dict], actions: List[str]) -> List[str]:
    """R14 (a)–(d)."""
    problems: List[str] = []
    claimed = claims(records)
    for renderer in sorted(claimed):
        if renderer not in manifests:
            keys = sorted({key for keys in claimed[renderer].values() for key in keys})
            path = MANIFESTS.get(renderer)
            needs = f' (it needs {path.relative_to(ROOT)})' if path is not None else ''
            problems.append(f'R14d: renderer {renderer} has no manifest{needs}, but {", ".join(keys)} claim it')
    for renderer, manifest in sorted(manifests.items()):
        if manifest.get('renderer') != renderer:
            problems.append(f'R14: the {renderer} manifest names renderer {manifest.get("renderer")}')
        components = manifest.get('components', {})
        for placement in PLACEMENTS:
            want = claimed.get(renderer, {}).get(placement, set())
            have = set(components.get(placement, []))
            for key in sorted(want - have):
                problems.append(f'R14a: {key} claims {renderer} for {placement}, but the {renderer} manifest lacks it there')
            for key in sorted(have - want):
                problems.append(f'R14b: the {renderer} manifest lists {key} for {placement}, but its descriptor does not claim {renderer} there')
        if not claimed.get(renderer) or renderer in NO_MENUS:
            # R14 (c) holds from a renderer's first claim: one that draws nothing yet has no
            # menus to show (spec p8/02 R16; ops/ui-portability R14).
            continue
        missing = sorted(set(actions) - set(manifest.get('menuActions', [])))
        for action in missing:
            problems.append(f'R14c: the {renderer} manifest lacks the ui-menus action {action}')
    return problems


def required_renderer_problems(definitions: dict) -> List[str]:
    """W1: the required-renderers setting's schema does not admit `watch`."""
    for record in definitions.get('records', []):
        if record.get('key') != REQUIRED_RENDERERS:
            continue
        enum = ((record.get('schema') or {}).get('items') or {}).get('enum') or []
        if WATCH in enum:
            return [f'W1: {REQUIRED_RENDERERS} admits {WATCH}, but the watch is never a required renderer']
        return []
    return [f'W1: {REQUIRED_RENDERERS} is not defined']


def prop_names(schema: object, path: str = '') -> Iterable[tuple]:
    """Every (dotted path, name) of a props-dialect schema."""
    if not isinstance(schema, dict):
        return
    for name, prop in (schema.get('properties') or {}).items():
        here = name if path == '' else f'{path}.{name}'
        yield here, name
        yield from prop_names(prop, here)
    for nested in [schema.get('items'), schema.get('additionalProperties'), *(schema.get('anyOf') or [])]:
        yield from prop_names(nested, f'{path}[]')


def descriptor_problems(records: List[dict]) -> List[str]:
    """R1–R3."""
    problems: List[str] = []
    for entry in records:
        key, surface, renderers = entry.get('key'), entry.get('surface'), entry.get('renderers')
        if not entry.get('placements'):
            if surface is not None or renderers is not None:
                problems.append(f'R1: {key} is code only, so it has no surface or renderers')
            continue
        if surface not in ('runtime', 'authoring') or not isinstance(renderers, list) or not renderers:
            problems.append(f'R1: {key} is placed, so it needs surface and renderers')
            continue
        if len(set(renderers)) != len(renderers) or 'web' not in renderers:
            problems.append(f'R2: {key}: renderers must be unique and hold web')
        if surface == 'authoring' and renderers != ['web']:
            problems.append(f'R2: {key} is authoring, so it is drawn by web only')
        if entry.get('bundle') == 'setup' and surface != 'authoring':
            problems.append(f'R3: {key} ships in the setup bundle, so it is authoring')
    return problems


def lint_problems(records: List[dict]) -> List[str]:
    """R15."""
    problems: List[str] = []
    for entry in records:
        if entry.get('surface') != 'runtime':
            continue
        for here, name in prop_names(entry.get('propsSchema')):
            if name in FORBIDDEN_PROPS:
                problems.append(f'R15: {entry["key"]} is runtime, but its prop {here} is named {name}: use tokens, not CSS or HTML')
    return problems


def web_font_problems(files: Iterable[tuple]) -> List[str]:
    """R8: each `(path, text)` holding `@font-face` or a web font host is a problem."""
    problems = []
    for path, text in files:
        for marker in WEB_FONT_MARKERS:
            if marker in text:
                problems.append(f'R8: {path} holds {marker}: Ledger uses platform fonts only, no web font')
    return problems


def source_files(roots: Iterable[Path] = FONT_SOURCES) -> Iterable[tuple]:
    for root in roots:
        paths = [root] if root.is_file() else sorted(root.rglob('*'))
        for path in paths:
            if not path.is_file() or path.suffix not in FONT_SUFFIXES:
                continue
            if any(part in FONT_SKIP for part in path.relative_to(ROOT).parts):
                continue
            # A test may name `@font-face` to assert its absence.
            if '.test.' in path.name or '.spec.' in path.name:
                continue
            yield path.relative_to(ROOT), path.read_text(errors='replace')


def check(catalog: dict, manifests: Dict[str, dict], menu_schema: dict, definitions: Optional[dict] = None) -> List[str]:
    records = catalog.get('records', [])
    return (
        descriptor_problems(records)
        + coverage_problems(records, manifests, menu_actions(menu_schema))
        + lint_problems(records)
        + (required_renderer_problems(definitions) if definitions is not None else [])
    )


def main(argv: List[str]) -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument('--catalog', type=Path, default=CATALOG)
    parser.add_argument('--manifest', action='append', default=[], help='renderer=path (repeatable); default: the checkout')
    parser.add_argument('--menu-schema', type=Path, default=MENU_SCHEMA)
    parser.add_argument('--setting-definitions', type=Path, default=SETTING_DEFINITIONS)
    args = parser.parse_args(argv)
    paths = {r: p for r, p in MANIFESTS.items() if r not in OPTIONAL_MANIFESTS or p.exists()}
    if args.manifest:
        paths = {}
        for item in args.manifest:
            renderer, _, path = item.partition('=')
            paths[renderer] = Path(path)
    manifests = {renderer: json.loads(path.read_text()) for renderer, path in paths.items()}
    problems = check(
        json.loads(args.catalog.read_text()),
        manifests,
        json.loads(args.menu_schema.read_text()),
        json.loads(args.setting_definitions.read_text()),
    ) + web_font_problems(source_files())
    for problem in problems:
        print(f'ui-portability: {problem}', file=sys.stderr)
    if problems:
        return 1
    print(f'ui-portability: R1–R3, R14, R15, W1 and ui-ledger R8 pass ({len(manifests)} manifest(s))')
    return 0


if __name__ == '__main__':
    sys.exit(main(sys.argv[1:]))
