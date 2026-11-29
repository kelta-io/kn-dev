#!/usr/bin/env python3
"""The hygiene and source guard of kn-apple/ (kn-dev spec p8/02 R3, R7, R55, R63).

- R7, R55: no literal bundle id, team id or signing identity in a project file or xcconfig
  (each is a `$(KN_*)` variable, filled from the operator's `apple-release` environment or a
  developer's untracked `Config/Local.xcconfig`), and no signing material (`.p8`, `.p12`,
  `.mobileprovision`, `.cer`) anywhere under kn-apple/. The XCFramework is never committed (R4).
- R3: every deployment target is 26.0 (iOS, iPadOS, macOS), in Package.swift and the project.
- R63: no Swift file in KeltaKit decides data: no `JSONSerialization`, `JSONDecoder` only in
  `Sources/KeltaKit/Wire/`, no `JavaScriptCore` anywhere, `WebKit` only in the
  `kn.html-document` view. `.swiftlint.yml` states the same rules for editors.

    python3 scripts/apple_hygiene.py [kn-apple directory]

`scripts/test_apple_hygiene.py` gives each check a failing fixture.
"""
from __future__ import annotations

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


def deployment_problems(base: Path) -> List[str]:
    problems: List[str] = []
    package = base / 'Package.swift'
    if package.exists():
        text = package.read_text()
        for platform, version in re.findall(r'\.(iOS|macOS|watchOS|visionOS|tvOS)\("([0-9.]+)"\)', text):
            if platform in ('iOS', 'macOS') and version != MINIMUM_OS:
                problems.append(f'R3: Package.swift sets {platform} {version}; the minimum is {MINIMUM_OS}')
        if '.iOS("' not in text or '.macOS("' not in text:
            problems.append('R3: Package.swift names no iOS or macOS minimum')
    for path in files(base):
        if not (path.suffix == '.xcconfig' or path.name == 'project.pbxproj'):
            continue
        for number, line in enumerate(path.read_text().splitlines(), 1):
            match = re.match(r'^\s*"?(IPHONEOS|MACOSX)_DEPLOYMENT_TARGET(\[[^\]]*\])?"?\s*=\s*"?([0-9.]+)', line)
            if match and match.group(3) != MINIMUM_OS:
                problems.append(f'R3: {path.relative_to(base)}:{number} sets {match.group(1)}_DEPLOYMENT_TARGET {match.group(3)}; the minimum is {MINIMUM_OS}')
    return problems


def source_problems(base: Path) -> List[str]:
    problems: List[str] = []
    kit = base / 'Sources' / 'KeltaKit'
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
            if re.search(r'\bJSONSerialization\b', code):
                problems.append(f'R63: {rel} uses JSONSerialization; the renderer never interprets data')
            if re.search(r'\bJSONDecoder\b', code) and (kit / 'Wire') not in path.parents:
                problems.append(f'R63: {rel} uses JSONDecoder outside Sources/KeltaKit/Wire/')
    return problems


def check(base: Path) -> List[str]:
    return setting_problems(base) + material_problems(base) + deployment_problems(base) + source_problems(base)


def main(argv: List[str]) -> int:
    base = Path(argv[0]) if argv else APPLE
    problems = check(base)
    for problem in problems:
        print(f'apple-hygiene: {problem}', file=sys.stderr)
    if problems:
        return 1
    print('apple-hygiene: R3, R4, R7, R55 and R63 pass')
    return 0


if __name__ == '__main__':
    sys.exit(main(sys.argv[1:]))
