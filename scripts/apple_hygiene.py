#!/usr/bin/env python3
"""The hygiene and source guard of kn-apple/ (kn-dev spec p8/02 R3, R7, R55, R63; p8/14 R8).

- p8/14 R8: `LucideIcons.xcassets` holds one image set per name and alias of the icon set, drawn
  from the set's Lucide version.

- R7, R55: no literal bundle id, team id or signing identity in a project file or xcconfig
  (each is a `$(KN_*)` variable, filled from the operator's `apple-release` environment or a
  developer's untracked `Config/Local.xcconfig`), and no signing material (`.p8`, `.p12`,
  `.mobileprovision`, `.cer`) anywhere under kn-apple/. The XCFramework is never committed (R4).
  An entitlements file names no host or push environment either: every `applinks:` and
  `webcredentials:` entry is `$(KN_ASSOCIATED_HOST)`, and `aps-environment` is `$(KN_APS_ENVIRONMENT)`.
- R3: every deployment target is 26.0 (iOS, iPadOS, macOS), in Package.swift and the project.
- R63: no Swift file in KeltaKit decides data: `JSONSerialization` and `JSONDecoder` only in
  `Sources/KeltaKit/Wire/` and (p8/03 R39, the OAuth and JOSE wire) `Sources/KeltaKit/Auth/`,
  no `JavaScriptCore` anywhere, `WebKit` only in the `kn.html-document` view. `.swiftlint.yml`
  states the same rules for editors.
- p8/03 R39: no token in logs or URLs. Under `Sources/KeltaKit/Auth/` no `print`, `debugPrint`,
  `dump`, `NSLog`, `os_log`, `Logger` or `import os`; anywhere in kn-apple/ no `URLQueryItem`
  named `access_token`, `refresh_token` or `code_verifier`.
- p8/03 R41: `KN_UI_TEST_AUTH` and `import KeltaKitTesting` only inside an `#if DEBUG` block of
  the app, so a Release build cannot be put in test mode.
- R36: the components' English comes from the generated `catalog-messages.json` only:
  `Renderer.strings` repeats none of its keys.

    python3 scripts/apple_hygiene.py [kn-apple directory]

`scripts/test_apple_hygiene.py` gives each check a failing fixture.
"""
from __future__ import annotations

import json
from pathlib import Path
import re
import subprocess
import sys
from typing import List

ROOT = Path(__file__).resolve().parents[1]
APPLE = ROOT / 'kn-apple'
MINIMUM_OS = '26.0'
SIGNING_SUFFIXES = ('.p8', '.p12', '.mobileprovision', '.provisionprofile', '.cer', '.certSigningRequest')
HTML_DOCUMENT_VIEW = 'Sources/KeltaKit/Views/HtmlDocumentView.swift'
# A setting whose value must be a `$(KN_*)` variable (or a derivation of one), never a literal.
OPERATOR_SETTINGS = ('PRODUCT_BUNDLE_IDENTIFIER', 'DEVELOPMENT_TEAM', 'PROVISIONING_PROFILE_SPECIFIER', 'PROVISIONING_PROFILE')
SKIP_DIRS = {'.build', '.swiftpm', 'DerivedData', 'xcuserdata'}


def files(base: Path) -> List[Path]:
    """The files to check: git's tracked files for the checkout (a local framework build or a
    developer's Local.xcconfig is not committed, so not judged), every file for a fixture."""
    if base.resolve() == APPLE.resolve() and (ROOT / '.git').exists():
        listed = subprocess.run(['git', 'ls-files', '-z', '--', str(base)], cwd=ROOT, capture_output=True, check=True).stdout
        return sorted(ROOT / name for name in listed.decode().split('\0') if name and (ROOT / name).is_file())
    out = []
    for path in sorted(base.rglob('*')):
        rel = path.relative_to(base)
        if path.is_file() and not any(part in SKIP_DIRS for part in rel.parts):
            out.append(path)
    return out


def setting_problems(base: Path) -> List[str]:
    problems: List[str] = []
    pattern = re.compile(r'^\s*"?(' + '|'.join(OPERATOR_SETTINGS) + r')(\[[^\]]*\])?"?\s*=\s*"?([^";]*)"?\s*;?\s*$')
    for path in files(base):
        if path.name == 'Local.xcconfig' or not (path.suffix == '.xcconfig' or path.name == 'project.pbxproj'):
            continue
        for number, line in enumerate(path.read_text().splitlines(), 1):
            if line.lstrip().startswith('//'):
                continue
            match = pattern.match(line)
            if not match:
                continue
            value = match.group(3).strip()
            if value and not value.startswith('$(KN_') and not value.startswith('$(inherited)'):
                rel = path.relative_to(base)
                problems.append(f'R55: {rel}:{number} sets {match.group(1)} to a literal ({value}); use a $(KN_*) variable')
        if path.name == 'project.pbxproj':
            text = path.read_text()
            for match in re.finditer(r'DevelopmentTeam\s*=\s*([A-Z0-9]{10})', text):
                problems.append(f'R55: {path.relative_to(base)} names the team {match.group(1)}')
    return problems


def material_problems(base: Path) -> List[str]:
    problems: List[str] = []
    for path in files(base):
        rel = path.relative_to(base)
        if path.suffix in SIGNING_SUFFIXES:
            problems.append(f'R55: {rel} is signing material; it lives in the apple-release environment')
        if any(part.endswith('.xcframework') for part in rel.parts):
            problems.append(f'R4: {rel} is a framework build output; it is never committed')
    return problems


ENTITLEMENT_HOST = re.compile(r'<string>\s*(applinks|webcredentials):([^<]*)</string>')
APS_ENVIRONMENT = re.compile(r'<key>\s*(?:com\.apple\.developer\.)?aps-environment\s*</key>\s*<string>([^<]*)</string>')


def entitlement_problems(base: Path) -> List[str]:
    """R55: the associated domains and the push environment come from the build's settings."""
    problems: List[str] = []
    for path in files(base):
        if path.suffix != '.entitlements':
            continue
        text = path.read_text()
        rel = path.relative_to(base)
        for service, host in ENTITLEMENT_HOST.findall(text):
            if host.strip() != '$(KN_ASSOCIATED_HOST)':
                problems.append(f'R55: {rel} names the {service} host {host.strip()!r}; use $(KN_ASSOCIATED_HOST)')
        for value in APS_ENVIRONMENT.findall(text):
            if value.strip() != '$(KN_APS_ENVIRONMENT)':
                problems.append(f'R55: {rel} sets aps-environment to {value.strip()!r}; use $(KN_APS_ENVIRONMENT)')
    return problems


def deployment_problems(base: Path) -> List[str]:
    problems: List[str] = []
    package = base / 'Package.swift'
    if package.exists():
        text = package.read_text()
        for platform, version in re.findall(r'\.(iOS|macOS|watchOS|visionOS|tvOS)\("([0-9.]+)"\)', text):
            if platform in ('iOS', 'macOS', 'watchOS') and version != MINIMUM_OS:
                problems.append(f'R3: Package.swift sets {platform} {version}; the minimum is {MINIMUM_OS}')
        if '.iOS("' not in text or '.macOS("' not in text:
            problems.append('R3: Package.swift names no iOS or macOS minimum')
    for path in files(base):
        if not (path.suffix == '.xcconfig' or path.name == 'project.pbxproj'):
            continue
        for number, line in enumerate(path.read_text().splitlines(), 1):
            match = re.match(r'^\s*"?(IPHONEOS|MACOSX|WATCHOS)_DEPLOYMENT_TARGET(\[[^\]]*\])?"?\s*=\s*"?([0-9.]+)', line)
            if match and match.group(3) != MINIMUM_OS:
                problems.append(f'R3: {path.relative_to(base)}:{number} sets {match.group(1)}_DEPLOYMENT_TARGET {match.group(3)}; the minimum is {MINIMUM_OS}')
    return problems


LOGGING = re.compile(r'(?<![\w.])(print|debugPrint|dump|NSLog|os_log)\s*\(|\bLogger\b|^\s*(@\w+\s+)*import\s+os(\.\w+)?\s*$', re.M)
SECRET_QUERY = re.compile(r'URLQueryItem\s*\(\s*name:\s*"(access_token|refresh_token|code_verifier)"')
DEBUG_ONLY = re.compile(r'\bKN_UI_TEST_AUTH\b|^\s*(@\w+\s+)*import\s+KeltaKitTesting\b')


def outside_debug(code: str) -> List[int]:
    """Line numbers of DEBUG_ONLY matches that are not inside an `#if DEBUG` branch."""
    out: List[int] = []
    stack: List[bool] = []  # per open #if: whether the current branch is a DEBUG one
    for number, line in enumerate(code.splitlines(), 1):
        stripped = line.strip()
        if stripped.startswith('#if'):
            condition = stripped[3:]
            stack.append(bool(re.search(r'(?<!!)\bDEBUG\b', condition)))
            continue
        if stripped.startswith('#elseif') and stack:
            stack[-1] = bool(re.search(r'(?<!!)\bDEBUG\b', stripped[7:]))
            continue
        if stripped.startswith('#else') and stack:
            stack[-1] = False
            continue
        if stripped.startswith('#endif') and stack:
            stack.pop()
            continue
        if DEBUG_ONLY.search(line) and not any(stack):
            out.append(number)
    return out


def source_problems(base: Path) -> List[str]:
    problems: List[str] = []
    kit = base / 'Sources' / 'KeltaKit'
    wire_dirs = (kit / 'Wire', kit / 'Auth')
    for path in files(base):
        if path.suffix != '.swift':
            continue
        rel = path.relative_to(base).as_posix()
        text = path.read_text()
        code = '\n'.join(re.sub(r'//.*$', '', line) for line in text.splitlines())
        if re.search(r'^\s*(@\w+\s+)*import\s+JavaScriptCore\b', code, re.M):
            problems.append(f'R63: {rel} imports JavaScriptCore')
        if re.search(r'^\s*(@\w+\s+)*import\s+WebKit\b', code, re.M) and rel != HTML_DOCUMENT_VIEW:
            problems.append(f'R63: {rel} imports WebKit; only {HTML_DOCUMENT_VIEW} may')
        if kit in path.parents:
            wire = any(directory in path.parents for directory in wire_dirs)
            if re.search(r'\bJSONSerialization\b', code) and not wire:
                problems.append(f'R63: {rel} uses JSONSerialization; the renderer never interprets data')
            if re.search(r'\bJSONDecoder\b', code) and not wire:
                problems.append(f'R63: {rel} uses JSONDecoder outside Sources/KeltaKit/Wire/ and Auth/')
        if (kit / 'Auth') in path.parents and LOGGING.search(code):
            problems.append(f'R39: {rel} logs (print, dump, NSLog, os_log, Logger or import os) in Sources/KeltaKit/Auth/')
        for match in SECRET_QUERY.finditer(code):
            problems.append(f'R39: {rel} puts {match.group(1)} in a URL query')
        if rel.startswith('App/'):
            for number in outside_debug(code):
                problems.append(f'R41: {rel}:{number} names KN_UI_TEST_AUTH or KeltaKitTesting outside an #if DEBUG block')
    return problems


RENDERER_STRINGS = 'Sources/KeltaKit/Resources/en.lproj/Renderer.strings'
BUNDLED_MESSAGES = 'Sources/KeltaKit/Resources/catalog-messages.json'
PLURAL_CATEGORIES = ('zero', 'one', 'two', 'few', 'many', 'other')


def copy_problems(base: Path) -> List[str]:
    """R36: the renderer's copy has one source. `@kn/ui`'s and `@kn/blocks`' messages reach the
    app only through the generated `catalog-messages.json`; `Renderer.strings` holds the keys no
    web package has, so it never repeats one of them (a plural as `<key>.<category>` either)."""
    strings = base / RENDERER_STRINGS
    if not strings.is_file():
        return []
    messages = base / BUNDLED_MESSAGES
    if not messages.is_file():
        return [f'R36: {BUNDLED_MESSAGES} is missing; Renderer.strings holds only the app\'s own keys']
    known = json.loads(messages.read_text())
    problems: List[str] = []
    for key in re.findall(r'^\s*"((?:[^"\\]|\\.)+)"\s*=', strings.read_text(), re.M):
        stem, _, category = key.rpartition('.')
        if key in known or (category in PLURAL_CATEGORIES and isinstance(known.get(stem), dict)):
            problems.append(f'R36: {RENDERER_STRINGS} repeats {key}, which {BUNDLED_MESSAGES} holds')
    return problems


LUCIDE_CATALOG = 'Sources/KeltaKit/Resources/LucideIcons.xcassets'
ICON_SET = ROOT / 'kn-protocol/ui/icons/icon-set.json'


def icon_problems(base: Path) -> List[str]:
    """p8/14 R8: the Lucide asset catalog holds one image set per name and alias of the icon set,
    each drawn from the set's Lucide version (`kn-apple/scripts/lucide-assets.py` writes it). The
    checkout reads kn-protocol's set; a fixture brings its own `icon-set.json`."""
    icon_set = ICON_SET if base.resolve() == APPLE.resolve() else base / 'icon-set.json'
    catalog = base / LUCIDE_CATALOG
    if not icon_set.is_file():
        return []
    if not catalog.is_dir():
        return [f'R8: {LUCIDE_CATALOG} is missing; run python3 kn-apple/scripts/lucide-assets.py']
    data = json.loads(icon_set.read_text())
    expected = {icon['name'] for icon in data['icons']} | set(data['aliases'])
    present = {path.name[:-len('.imageset')] for path in catalog.iterdir() if path.name.endswith('.imageset')}
    problems: List[str] = []
    for name in sorted(expected - present):
        problems.append(f'R8: {LUCIDE_CATALOG} lacks {name}; run python3 kn-apple/scripts/lucide-assets.py')
    for name in sorted(present - expected):
        problems.append(f'R8: {LUCIDE_CATALOG} holds {name}, which the icon set does not')
    marker = f'lucide-static v{data["lucide"]} '
    for name in sorted(expected & present):
        svg = catalog / f'{name}.imageset' / f'{name}.svg'
        first = svg.read_text().split('\n', 1)[0] if svg.is_file() else ''
        if marker not in first:
            problems.append(f'R8: {LUCIDE_CATALOG}/{name} is not drawn from lucide-static v{data["lucide"]}')
    return problems


def check(base: Path) -> List[str]:
    return (
        setting_problems(base)
        + material_problems(base)
        + entitlement_problems(base)
        + deployment_problems(base)
        + source_problems(base)
        + copy_problems(base)
        + icon_problems(base)
    )


def main(argv: List[str]) -> int:
    base = Path(argv[0]) if argv else APPLE
    problems = check(base)
    for problem in problems:
        print(f'apple-hygiene: {problem}', file=sys.stderr)
    if problems:
        return 1
    print('apple-hygiene: R3, R4, R7, R36, R55, R63, p8/03 R39, R41 and p8/14 R8 pass')
    return 0


if __name__ == '__main__':
    sys.exit(main(sys.argv[1:]))
